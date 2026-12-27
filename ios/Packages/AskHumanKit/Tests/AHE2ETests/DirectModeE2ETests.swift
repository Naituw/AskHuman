import XCTest
@testable import AHCore
import AHProtocol

/// Direct Mode has no MQTT broker; the Mac listens directly over dual-stack TCP and Bonjour.
private final class NoBroker: E2EBroker, @unchecked Sendable {
    let password = ""
    let directPort: Int

    init(directPort: Int = 0) {
        self.directPort = directPort
    }

    func settings() -> BrokerSettings {
        BrokerSettings(
            arguments: ["--relay-url", "http://127.0.0.1:9"],
            stdin: "",
            seed: [
                "mode": "direct",
                "directPort": directPort,
                "alertAfterSecs": 0,
            ]
        )
    }

    func stop() {}
}

final class DirectModeE2ETests: XCTestCase {
    private func directEnvironment() throws -> E2EEnvironment {
        let env = ProcessInfo.processInfo.environment
        guard let bin = env["AH_E2E_BIN"], !bin.isEmpty else {
            throw XCTSkip("AH_E2E_BIN is not set (path of the installed AskHuman binary)")
        }
        return E2EEnvironment(
            askHumanBinary: bin,
            brokerDirectory: env["AH_E2E_BROKER_DIR"].flatMap { $0.isEmpty ? nil : URL(fileURLWithPath: $0) },
            node: env["AH_E2E_NODE"] ?? "/opt/homebrew/bin/node",
            realServices: nil,
            phoneBundleId: env["AH_E2E_BUNDLE_ID"].flatMap { $0.isEmpty ? nil : $0 } ?? "com.example.e2e"
        )
    }

    func testStandaloneDirectModePairAskPreviewReconnectAndRevoke() async throws {
        let environment = try directEnvironment()
        let mac = try await MacInstance(environment: environment, broker: NoBroker(), macName: "Direct Mac")
        let phone = E2EPhone(bundleId: environment.phoneBundleId)
        defer {
            // Cleaned up explicitly below; kept for early throws.
        }

        do {
            // 1. Verify daemon status reflects standalone Direct Mode without any broker.
            let status = try await mac.status()
            XCTAssertEqual(status["connected"] as? Bool, true)
            XCTAssertEqual(status["via"] as? String, "direct")
            let directPort = try unwrap(status["directPort"] as? Int)
            XCTAssertGreaterThan(directPort, 0)
            XCTAssertNil(status["brokerHost"])

            // 2. Pair over direct TCP without any broker running.
            let code = try await mac.startPairing()
            let parsed = try unwrap(PairCode.decode(code))
            XCTAssertTrue(parsed.isDirect)
            XCTAssertEqual(parsed.u, Wire.directUser)
            XCTAssertEqual(parsed.dp, UInt16(directPort))

            try await phone.pair(with: mac, code: code)
            let pairedState = await phone.state()
            XCTAssertEqual(pairedState.phase, .idle, "Direct-only phone must never open an MQTT broker connection")
            let macItem = try unwrap(pairedState.macs.first)
            XCTAssertEqual(macItem.link, .online)
            XCTAssertTrue(macItem.isDirectMode)
            XCTAssertTrue(macItem.directConnected)

            // 3. Deliver and answer a real AskHuman question over standalone direct TCP.
            let ask = try mac.ask(["-q", "Direct mode check?", "-o", "Yes", "-o", "No"])
            let item = try await phone.request()
            XCTAssertEqual(item.view?.ask?.questions.first?.text, "Direct mode check?")
            _ = try await phone.engine.submitAnswer(
                macId: item.macId, requestId: item.requestId, action: "send", answers: [AnswerItem(q: 0, sel: [0])]
            )
            let exitCode = await ask.wait(timeout: 20)
            XCTAssertEqual(exitCode, 0, ask.stderr)
            XCTAssertTrue(ask.stdout.contains("Yes"), "stdout was: \(ask.stdout)")

            // 4. Stream a 1 MB localhost preview over standalone direct TCP with zero broker usage.
            let site = try await PreviewSite(body: Data(repeating: 0x33, count: 1_050_001))
            let page = try await phone.engine.openLocalPreview(macId: macItem.id, broker: false)
            let deadline = Task {
                try await Task.sleep(for: .seconds(15))
                await page.close()
            }
            defer { deadline.cancel() }
            var response = Data()
            var usage = 0
            var closed = false
            for await event in page.events {
                switch event {
                case .ready:
                    let get = Data("GET /direct HTTP/1.1\r\nHost: localhost:\(site.port)\r\n\r\n".utf8)
                    let sent = await page.send(PreviewRecord(stream: 1, port: site.port, data: get).encoded)
                    XCTAssertTrue(sent)
                case .data(let bytes):
                    for record in try PreviewRecord.decode(bytes) {
                        XCTAssertEqual(record.stream, 1)
                        if record.data.isEmpty { closed = true }
                        response.append(record.data)
                    }
                case .usage(let bytes):
                    usage = bytes
                }
                if closed { break }
            }
            XCTAssertTrue(closed)
            XCTAssertEqual(response, site.response)
            XCTAssertEqual(usage, 0)
            await page.close()

            // 5. Background and foreground reconnects cleanly over direct TCP.
            await phone.engine.setForeground(false)
            await eventually("direct mac disconnects in background") {
                await phone.state().macs.first?.link != .online
            }
            await phone.engine.setForeground(true)
            await eventually("direct mac reconnects in foreground") {
                await phone.state().macs.first?.link == .online
            }
            let reconnectedPhase = await phone.state().phase
            XCTAssertEqual(reconnectedPhase, .idle)

            // 6. Revoking on the Mac delivers Unpaired over direct TCP and removes the Mac on the phone.
            let phoneId = phone.vault.phoneId()
            let revoke = try await mac.cli(["channel", "ios", "revoke", phoneId])
            XCTAssertEqual(revoke.status, 0, revoke.stderr)
            await eventually("phone forgets revoked direct mac") {
                await phone.state().macs.isEmpty
            }
            XCTAssertTrue(phone.vault.pairings().isEmpty)

            await phone.close()
            await mac.stop()
        } catch {
            await phone.close()
            await mac.stop()
            throw error
        }
    }

    func testMixedBrokerAndDirectMacsCoexist() async throws {
        let environment = try E2EEnvironment.current()
        try XCTSkipIf(environment.usesRealServices, "local broker fixture")
        let broker = try await LocalBroker(environment: environment)
        let brokerMac = try await MacInstance(environment: environment, broker: broker, macName: "Broker Mac")
        let directMac = try await MacInstance(environment: environment, broker: NoBroker(), macName: "Direct Mac")
        let phone = E2EPhone(bundleId: environment.phoneBundleId)

        do {
            // Pair Broker Mac first.
            let brokerCode = try await brokerMac.startPairing()
            try await phone.pair(with: brokerMac, code: brokerCode)
            let brokerId = try unwrap(await phone.state().macs.first?.id)

            // Pair Direct Mac second into the same PhoneEngine without disrupting the Broker Mac.
            let directCode = try await directMac.startPairing()
            let parsedDirect = try unwrap(PairCode.decode(directCode))
            await phone.engine.startPairing(code: directCode)
            await eventually("direct mac asks for confirmation") {
                await phone.state().pairing?.stage == .macConfirming
            }
            let phoneSas = try unwrap(await phone.state().pairing?.sas)
            var macSas: String?
            await eventually("direct mac shows SAS") {
                let pairing = (try? await directMac.status())?["pairing"] as? [String: Any]
                macSas = pairing?["sas"] as? String
                return macSas != nil
            }
            XCTAssertEqual(phoneSas, macSas)
            let allow = try await directMac.cli(["channel", "ios", "allow"])
            XCTAssertEqual(allow.status, 0, allow.stderr)
            await eventually("direct pairing finishes") {
                if case .done = await phone.state().pairing?.stage { return true }
                return false
            }
            await phone.engine.finishPairing()
            await eventually("both broker and direct Macs online simultaneously") {
                let macs = await phone.state().macs
                return macs.count == 2 && macs.allSatisfy { $0.link == .online }
            }

            let state = await phone.state()
            let brokerEntry = try unwrap(state.macs.first { $0.id == brokerId })
            let directEntry = try unwrap(state.macs.first { $0.id == parsedDirect.m })
            XCTAssertFalse(brokerEntry.isDirectMode)
            XCTAssertTrue(directEntry.isDirectMode)
            XCTAssertTrue(directEntry.directConnected)

            // Both Macs independently ask and receive answers concurrently.
            let brokerAsk = try brokerMac.ask(["-q", "Question from broker Mac?", "-o", "BrokerYes"])
            let directAsk = try directMac.ask(["-q", "Question from direct Mac?", "-o", "DirectYes"])
            let items = await phone.requests(2)
            let brokerItem = try unwrap(items.first { $0.macId == brokerId })
            let directItem = try unwrap(items.first { $0.macId == parsedDirect.m })

            _ = try await phone.engine.submitAnswer(
                macId: brokerItem.macId, requestId: brokerItem.requestId, action: "send", answers: [AnswerItem(q: 0, sel: [0])]
            )
            _ = try await phone.engine.submitAnswer(
                macId: directItem.macId, requestId: directItem.requestId, action: "send", answers: [AnswerItem(q: 0, sel: [0])]
            )

            let brokerExit = await brokerAsk.wait(timeout: 20)
            let directExit = await directAsk.wait(timeout: 20)
            XCTAssertEqual(brokerExit, 0, brokerAsk.stderr)
            XCTAssertEqual(directExit, 0, directAsk.stderr)
            XCTAssertTrue(brokerAsk.stdout.contains("BrokerYes"), brokerAsk.stdout)
            XCTAssertTrue(directAsk.stdout.contains("DirectYes"), directAsk.stdout)

            await phone.close()
            await directMac.stop()
            await brokerMac.stop()
            broker.stop()
        } catch {
            await phone.close()
            await directMac.stop()
            await brokerMac.stop()
            broker.stop()
            throw error
        }
    }
}
