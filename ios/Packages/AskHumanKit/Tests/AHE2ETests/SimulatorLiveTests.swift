import XCTest

/// The real app (the real `PhoneEngine`, the keychain, the notification extension) on an iOS
/// simulator, against a throwaway Mac over the real broker and relay. The Mac side runs here; the
/// phone side is `AskHumanLiveUITests`, started through `xcodebuild`. The two meet at named
/// rendezvous points through files in a temporary folder.
///
/// Build the app and the UI tests once:
///
///   xcodebuild build-for-testing -project ios/AskHuman.xcodeproj -scheme AskHuman \
///     -destination 'platform=iOS Simulator,id=<udid>' -derivedDataPath ios/build/DerivedDataLive
///
/// then, from `ios/Packages/AskHumanKit`:
///
///   AH_E2E_BIN=<installed AskHuman> AH_E2E_REAL_FROM=<system, or the directory of a configured sandbox> \
///   AH_E2E_BUNDLE_ID=<the app's bundle id> AH_E2E_SIM_UDID=<udid> swift test --filter SimulatorLiveTests
///
/// That runs the scenario of the real services (pairing, questions, push). The picture scenario sends a few megabytes, so it
/// never runs on them: it runs on the local broker (the app is a Debug build, which may reach a loopback broker over plain
/// TCP), with no relay and so no notifications:
///
///   AH_E2E_BIN=<installed AskHuman> AH_E2E_BROKER_DIR=ios/Tools/local-broker AH_E2E_SIM_UDID=<udid> \
///   swift test --filter SimulatorLiveTests/testAPictureOpensAsAPreviewOnTheRealApp
///
/// The simulator gets a clean start (the app is uninstalled, which also drops its notification
/// permission, and the device keychain is **reset**), so give it a device of its own. Erasing it
/// instead (`AH_E2E_SIM_ERASE=1`) works too but sets off the first-boot work of iOS, minutes of CPU
/// that starve the run; either way the run waits until the device is quiet before it starts.
/// `AH_E2E_SHOTS=<folder>` keeps the screenshots (default `/tmp/ah-live-shots`).
///
/// The pairing code holds the broker password: it goes to the UI test through a named pipe only (no
/// file ever holds it, and the Mac's five-minute pairing window starts when the UI test is ready for
/// the code, however long `xcodebuild` took to get there), the result bundle (whose automatic
/// screenshots may show it being typed) is deleted, and the run ends by scanning what it left behind
/// for the code.
final class SimulatorLiveTests: E2ECase {
    override func setUp() async throws {
        // Skips without the Mac binary and a broker (local, or the real services) too.
        _ = try E2EEnvironment.current()
        guard ProcessInfo.processInfo.environment["AH_E2E_SIM_UDID"]?.isEmpty == false else {
            throw XCTSkip("AH_E2E_SIM_UDID is needed: this drives the real app on a simulator")
        }
        try await super.setUp()
    }

    /// The simulator, the app build and the places a run keeps its files.
    private struct Run {
        let udid: String
        let ios: URL
        let derived: URL
        let meeting: Meeting
        let shots: String
        let result: URL
    }

    /// Resets the simulator and makes ready the folders of a run; skips when the app has not been built.
    private func prepareRun() async throws -> Run {
        let udid = try XCTUnwrap(ProcessInfo.processInfo.environment["AH_E2E_SIM_UDID"])
        let ios = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let derived = ios.appendingPathComponent("build/DerivedDataLive")
        try XCTSkipUnless(FileManager.default.fileExists(atPath: derived.path), "build the app first (see the doc comment)")
        try await resetSimulator(udid)

        let meeting = try Meeting()
        let shots = ProcessInfo.processInfo.environment["AH_E2E_SHOTS"] ?? "/tmp/ah-live-shots"
        try? FileManager.default.removeItem(atPath: shots)
        let result = FileManager.default.temporaryDirectory.appendingPathComponent("ah-live-\(UUID().uuidString.prefix(8)).xcresult")
        return Run(udid: udid, ios: ios, derived: derived, meeting: meeting, shots: shots, result: result)
    }

    /// Starts the phone's half: the UI test `test` of `AskHumanLiveUITests`, through `xcodebuild`.
    private func startPhone(_ test: String, _ run: Run) throws -> Cmd {
        var env = ProcessInfo.processInfo.environment
        env["TEST_RUNNER_AH_LIVE_DIR"] = run.meeting.dir.path
        env["TEST_RUNNER_AH_UI_SHOTS"] = run.shots
        let runner = Cmd(
            "/usr/bin/xcrun",
            [
                "xcodebuild", "test-without-building", "-project", "AskHuman.xcodeproj", "-scheme", "AskHuman",
                "-destination", "platform=iOS Simulator,id=\(run.udid)", "-derivedDataPath", run.derived.path,
                "-only-testing:AskHumanUITests/AskHumanLiveUITests/\(test)", "-parallel-testing-enabled", "NO",
                "-collect-test-diagnostics", "never", "-resultBundlePath", run.result.path,
            ],
            env: env, cwd: run.ios
        )
        try runner.start()
        return runner
    }

    /// The first wait covers xcodebuild starting up and installing the app: minutes on a busy Mac. Only then does the Mac open
    /// its pairing window, and the code goes through the pipe. Both sides must show the same check number before the Mac
    /// allows. `code` is set as soon as there is one, so that a run that fails from here on still looks for it in what it
    /// left behind.
    private func pairThePhone(_ live: Live, _ meeting: Meeting, code: inout String) async throws {
        _ = try await live.arrive("pair-ready", timeout: 900)
        code = try await mac.startPairing()
        try await meeting.hand(code: code)

        let phoneSas = try await live.arrive("sas", timeout: 300)
        // The phone shows its check number as soon as it has worked it out, before its request has reached the Mac (it first
        // has to reach the broker): the Mac has its number, and something to allow, only once the request is there.
        let pending = await poll(timeout: 60) { await self.pairingStage() == "pending" }
        let pairing = (try await mac.status())["pairing"] as? [String: Any]
        XCTAssertTrue(pending, "the Mac never got the pairing request (stage: \(pairing?["stage"] as? String ?? "no pairing"))")
        XCTAssertEqual(phoneSas, pairing?["sas"] as? String, "both sides must show the same check number")
        let allow = try await mac.cli(["channel", "ios", "allow"])
        print("[e2e] allow: status \(allow.status) stdout \(allow.stdout.prefix(200)) stderr \(allow.stderr.prefix(200))")
        XCTAssertEqual(allow.status, 0, allow.stderr)
        try live.release("sas")
    }

    func testPairingQuestionsAndPushOnTheRealApp() async throws {
        try XCTSkipUnless(environment.usesRealServices, "AH_E2E_REAL_FROM is needed: this scenario runs on the real broker and relay")
        let run = try await prepareRun()
        let (udid, derived, meeting, result) = (run.udid, run.derived, run.meeting, run.result)
        defer { meeting.remove() }
        let runner = try startPhone("testPairingQuestionsAndPushOnTheRealApp", run)
        let live = Live(meeting: meeting, runner: runner)
        var numbers: [String: Any] = [:]
        var code = ""

        do {
            try await pairThePhone(live, meeting, code: &code)

            // Notifications allowed: the phone registers the simulator's token with the relay, the Mac gets the handle.
            // The phone first waits for its own side ("On" in the Macs tab), then the handle must reach the Mac.
            let phoneSide = try await live.arrive("push-registered", timeout: 400)
            let registered = await poll(timeout: 90) { await self.pushState() == "ok" }
            numbers["pushRegistration"] = phoneSide
            XCTAssertTrue(registered, "the Mac holds no push handle for this phone (\(phoneSide))")
            try live.release("push-registered", registered ? "ok" : "missing")

            // A question in the foreground, answered in the UI.
            _ = try await live.arrive("ask-single")
            let asked = Date()
            let single = try mac.ask(["-q", "Which build?", "-o", "Debug", "-o", "Release"])
            try live.release("ask-single", String(Int(asked.timeIntervalSince1970 * 1000)))
            numbers["foregroundAnswer"] = try await live.arrive("ask-single-answered", timeout: 300)
            let singleStatus = await single.wait(timeout: 30)
            XCTAssertEqual(singleStatus, 0, single.stderr)
            XCTAssertTrue(single.stdout.contains("Release") && !single.stdout.contains("Debug"), "answer: \(single.stdout)")
            try live.release("ask-single-answered")

            // Two questions, a free text, a shared context.
            _ = try await live.arrive("ask-multi")
            let multi = try mac.ask([
                "Shared context for both", "--single",
                "-q", "First?", "-o", "Yes", "-o", "No",
                "-q", "Second?", "-o", "Red", "-o", "Blue",
            ])
            try live.release("ask-multi")
            _ = try await live.arrive("ask-multi-answered", timeout: 300)
            let multiStatus = await multi.wait(timeout: 30)
            XCTAssertEqual(multiStatus, 0, multi.stderr)
            for expected in ["Yes", "because", "Blue"] { XCTAssertTrue(multi.stdout.contains(expected), "missing \(expected): \(multi.stdout)") }
            try live.release("ask-multi-answered")

            // The permission hook that Agents call asks on the phone: one prompt is allowed, one refused with a reason.
            _ = try await live.arrive("permission-allow")
            let allowed = try mac.ask(["__permission-hook", "claude"], stdin: Self.permissionPayload)
            try live.release("permission-allow")
            _ = try await live.arrive("permission-allow-done", timeout: 300)
            let allowedStatus = await allowed.wait(timeout: 30)
            XCTAssertEqual(allowedStatus, 0, allowed.stderr)
            XCTAssertTrue(allowed.stdout.contains("\"allow\""), "hook output: \(allowed.stdout)")
            try live.release("permission-allow-done")
            _ = try await live.arrive("permission-deny")
            let refused = try mac.ask(["__permission-hook", "claude"], stdin: Self.permissionPayload)
            try live.release("permission-deny")
            _ = try await live.arrive("permission-deny-done", timeout: 300)
            let refusedStatus = await refused.wait(timeout: 30)
            XCTAssertEqual(refusedStatus, 0, refused.stderr)
            XCTAssertTrue(refused.stdout.contains("deny"), "hook output: \(refused.stdout)")
            XCTAssertTrue(refused.stdout.contains("Run the tests first."), "the reason did not reach the Agent: \(refused.stdout)")
            try live.release("permission-deny-done")

            // An Agent session on the Mac, as the Agent's own hooks report it: the phone lists it, follows it
            // (the app asks for that itself), watches it live and queues a message that the Agent's next step
            // has to carry.
            _ = try await live.arrive("agent-start")
            try await hook("session-start")
            try await hook("turn-start")
            try live.release("agent-start")
            _ = try await live.arrive("agent-message", timeout: 300)
            // The phone shows the message as queued once the Mac took it, but allow for a slow link anyway:
            // every step asks the Mac for what is waiting, and only the first one gets the message.
            var carried = ""
            for _ in 0..<40 {
                carried = try await hook("activity", extra: toolCall("cargo test")).stdout
                if carried.contains(Self.message) { break }
                try await Task.sleep(nanoseconds: 500_000_000)
            }
            XCTAssertTrue(carried.contains(Self.message), "the Agent's step did not carry the message: \(carried)")
            try live.release("agent-message")

            // The app is away: the question reaches the phone as a push (real relay, real APNs sandbox).
            // First, how long the Mac takes to notice that the phone left (Home pressed → "foreground: false").
            _ = try await live.arrive("leaving", timeout: 300)
            let homePressed = Date()
            let left = await poll(timeout: 30) { (await self.devices().first?["foreground"] as? Bool) == false }
            XCTAssertTrue(left, "the Mac never saw the phone leave the foreground")
            numbers["macNoticesLeavingMs"] = Int(Date().timeIntervalSince(homePressed) * 1000)
            _ = try await live.arrive("away", timeout: 240)
            let pushedAt = Date()
            let pushed = try mac.ask(["-q", "Pushed question?", "-o", "Yes", "-o", "No"])
            try live.release("away", String(Int(pushedAt.timeIntervalSince1970 * 1000)))
            let banner = try await live.arrive("pushed", timeout: 300)
            numbers["pushBanner"] = banner
            XCTAssertTrue(banner.contains("Pushed question"), "the notification extension did not show the decrypted question: \(banner)")
            try live.release("pushed")
            _ = try await live.arrive("pushed-answered", timeout: 300)
            let pushedStatus = await pushed.wait(timeout: 30)
            XCTAssertEqual(pushedStatus, 0, pushed.stderr)
            XCTAssertTrue(pushed.stdout.contains("Yes"), "answer: \(pushed.stdout)")
            try live.release("pushed-answered")

            // A followed Agent whose first turn ends while the phone is away comes as a push, too: a different
            // kind of notification (it opens the Agent, not a request). The Mac pushes at once (the throwaway
            // Mac is set to), whatever its owner is doing.
            _ = try await live.arrive("leaving-again", timeout: 300)
            let leftAgain = await poll(timeout: 30) { (await self.devices().first?["foreground"] as? Bool) == false }
            XCTAssertTrue(leftAgain, "the Mac never saw the phone leave the foreground the second time")
            _ = try await live.arrive("away-again", timeout: 240)
            let finishedAt = Date()
            try await hook("turn-start")
            try await hook("turn-end")
            try live.release("away-again", String(Int(finishedAt.timeIntervalSince1970 * 1000)))
            let followBanner = try await live.arrive("follow-pushed", timeout: 300)
            numbers["followPushBanner"] = followBanner
            XCTAssertTrue(followBanner.contains("Finished"), "the notification extension did not show what happened to the Agent: \(followBanner)")
            try live.release("follow-pushed")

            // Unpairing on the phone reaches the Mac.
            _ = try await live.arrive("unpaired", timeout: 300)
            let forgotten = await poll(timeout: 30) { await self.devices().isEmpty }
            XCTAssertTrue(forgotten, "the Mac still lists the phone")
            try live.release("unpaired")
        } catch {
            runner.terminate()
            await cleanUp(result: result, derived: derived, udid: udid, code: code)
            throw error
        }

        let status = await runner.wait(timeout: 300)
        let tail = runner.stdout.split(separator: "\n").suffix(40).joined(separator: "\n")
        XCTAssertEqual(status, 0, "xcodebuild:\n\(tail)")
        report(numbers)
        await cleanUp(result: result, derived: derived, udid: udid, code: code)
    }

    /// docs/specs/ios-attachment-traffic.md on the real app (acceptance 2, 3, 7, 13): a screenshot of about 3 MB opens as its
    /// preview and the Mac has sent that and nothing more; the button for the original brings the file, which the Mac then
    /// counts; the same screenshot in a later request is already on the phone, so the phone does not ask for it. The Mac's own
    /// account of what it sent is read after each step, so these are the bytes of the real app's real engine, not a model.
    func testAPictureOpensAsAPreviewOnTheRealApp() async throws {
        try XCTSkipIf(environment.usesRealServices, "this sends a few megabytes: it runs on the local broker, never on the real services")
        let run = try await prepareRun()
        let (udid, derived, meeting, result) = (run.udid, run.derived, run.meeting, run.result)
        defer { meeting.remove() }
        let picture = try Pictures.png(width: 2880, height: 1800, noise: Pictures.screenshotNoise)
        let file = mac.home.appendingPathComponent("screenshot.png")
        try picture.write(to: file)
        let runner = try startPhone("testAPictureOpensAsAPreviewOnTheRealApp", run)
        let live = Live(meeting: meeting, runner: runner)
        var numbers: [String: Any] = ["screenshotBytes": picture.count]
        var code = ""

        do {
            try await pairThePhone(live, meeting, code: &code)

            // 1. Looking at the picture brings its preview and nothing else.
            _ = try await live.arrive("ask-picture", timeout: 300)
            let start = try await ledger()
            let first = try mac.ask(["See the picture", "-f", file.path, "-q", "Fine?", "-o", "Yes"])
            try live.release("ask-picture")
            let button = try await live.arrive("preview-shown", timeout: 300)
            let afterPreview = try await ledger()
            let seen = afterPreview.since(start)
            numbers["originalButton"] = button
            numbers["previewMsgs"] = seen.part("chunk.preview").msgs
            numbers["previewBytes"] = seen.part("chunk.preview").bytes
            XCTAssertTrue(button.contains("Original"), "the button for the original says: \(button)")
            if try await directConnected() {
                XCTAssertEqual(seen.kind("in:asset.get").msgs, 0)
                XCTAssertEqual(seen.chunks.msgs, 0)
            } else {
                XCTAssertGreaterThan(seen.kind("in:asset.get").msgs, 0, "the preview was requested")
                XCTAssertGreaterThan(seen.part("chunk.preview").msgs, 0, "the preview came from the Mac")
            }
            XCTAssertLessThan(seen.part("chunk.preview").bytes * 8, picture.count, "a preview is a small part of the picture")
            XCTAssertEqual(seen.part("chunk.original").msgs, 0, "the phone looked at the preview: no file was sent")
            XCTAssertEqual(seen.chunks.msgs, seen.part("chunk.preview").msgs, "nothing but the preview was sent")
            try live.release("preview-shown")

            // 2. The button brings the file.
            _ = try await live.arrive("original-shown", timeout: 300)
            let withFile = try await ledger().since(afterPreview)
            numbers["originalMsgs"] = withFile.part("chunk.original").msgs
            numbers["originalBytes"] = withFile.part("chunk.original").bytes
            if try await directConnected() {
                XCTAssertEqual(withFile.kind("in:asset.get").msgs, 0)
                XCTAssertEqual(withFile.chunks.msgs, 0, "the original used the direct connection")
            } else {
                XCTAssertGreaterThan(withFile.kind("in:asset.get").msgs, 0, "the original was requested")
                XCTAssertGreaterThanOrEqual(withFile.part("chunk.original").bytes, picture.count, "the whole file was sent")
            }
            XCTAssertLessThan(withFile.part("chunk.original").bytes, picture.count + 20_000, "and not much more than the file")
            XCTAssertEqual(withFile.part("chunk.preview").msgs, 0, "the preview was not sent again")
            XCTAssertEqual(withFile.part("chunk.original.repeat").msgs, 0, "this phone had not been sent the file before")
            try live.release("original-shown")
            let firstStatus = await first.wait(timeout: 60)
            XCTAssertEqual(firstStatus, 0, first.stderr)
            XCTAssertTrue(first.stdout.contains("Yes"), "answer: \(first.stdout)")

            // 3. The same screenshot in a later request is on the phone: nothing is asked for, nothing is sent.
            _ = try await live.arrive("ask-same-picture", timeout: 300)
            let before = try await ledger()
            let second = try mac.ask(["See the picture again", "-f", file.path, "-q", "Fine?", "-o", "Yes"])
            try live.release("ask-same-picture")
            _ = try await live.arrive("same-picture-shown", timeout: 300)
            let again = try await ledger().since(before)
            numbers["getsForTheSamePicture"] = again.kind("in:asset.get").msgs
            numbers["chunksForTheSamePicture"] = again.chunks.msgs
            XCTAssertEqual(again.kind("in:asset.get").msgs, 0, "the phone asked for a picture it already has")
            XCTAssertEqual(again.chunks.msgs, 0, "nothing was sent for it")
            try live.release("same-picture-shown")
            let secondStatus = await second.wait(timeout: 60)
            XCTAssertEqual(secondStatus, 0, second.stderr)
            XCTAssertTrue(second.stdout.contains("Yes"), "answer: \(second.stdout)")
        } catch {
            runner.terminate()
            await cleanUp(result: result, derived: derived, udid: udid, code: code)
            throw error
        }

        let status = await runner.wait(timeout: 300)
        let tail = runner.stdout.split(separator: "\n").suffix(40).joined(separator: "\n")
        XCTAssertEqual(status, 0, "xcodebuild:\n\(tail)")
        report(numbers)
        await cleanUp(result: result, derived: derived, udid: udid, code: code)
    }

    func testAttachmentLinksOnlyFetchOnTap() async throws {
        try await checkDocumentLinks(.attachment)
    }

    func testTemporaryReportLinksOnlyFetchOnTap() async throws {
        try await checkDocumentLinks(.temporaryReport)
    }

    func testMessageDocumentLinksOnlyFetchOnTap() async throws {
        try await checkDocumentLinks(.message)
    }

    func testDocumentImagesLoadWhenVisible() async throws {
        try await checkDocumentLinks(.images)
    }

    private enum DocumentEntry { case attachment, temporaryReport, message, images }

    private func checkDocumentLinks(_ entry: DocumentEntry) async throws {
        try XCTSkipIf(environment.usesRealServices, "uses the local broker")
        let run = try await prepareRun()
        defer { run.meeting.remove() }
        let root = mac.home.appendingPathComponent("project")
        let docs = root.appendingPathComponent("docs/release-notes")
        try FileManager.default.createDirectory(at: root.appendingPathComponent(".git"), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: docs, withIntermediateDirectories: true)
        let file = (entry == .temporaryReport ? mac.home : docs).appendingPathComponent("README.md")
        let version = docs.appendingPathComponent("v0.21.0.md")
        let link: String
        switch entry {
        case .attachment: link = "[Release notes](v0.21.0.md)"
        case .temporaryReport: link = "[Release notes](<\(version.path)>)"
        case .message: link = "<p><a href=\"./v0.21.0.md\">Release notes</a></p>\n\n[Absolute path](<\(version.path)>)"
        case .images:
            let picture = try Pictures.png(width: 300, height: 200, noise: Pictures.screenshotNoise)
            try picture.write(to: docs.appendingPathComponent("plot.png"))
            let spacer = (0..<45).map { "Paragraph \($0)" }.joined(separator: "\n\n")
            link = spacer + "\n\n<picture><img src=\"plot.png\" alt=\"Document plot\"></picture>"
        }
        let others = entry == .images ? "" : (0..<100).map { "[Other \($0)](other-\($0).md)" }.joined(separator: "\n\n")
        try ("# Desktop release notes\n\n\(link)\n\n" + others).write(to: file, atomically: true, encoding: .utf8)
        try "# Project todos\n\n[Project guide](../../Guide.md)".write(
            to: version, atomically: true, encoding: .utf8
        )
        try "# Nested document".write(to: root.appendingPathComponent("Guide.md"), atomically: true, encoding: .utf8)
        let message = entry == .message ? ["[`README.md`](<\(file.path)>)"] : ["Read the guide", "-f", file.path]
        let test: String
        switch entry {
        case .message: test = "testMessageDocumentLinksOnlyFetchOnTap"
        case .images: test = "testDocumentImagesLoadWhenVisible"
        default: test = "testAttachmentLinksOnlyFetchOnTap"
        }
        let runner = try startPhone(test, run)
        let live = Live(meeting: run.meeting, runner: runner)
        var code = ""
        do {
            try await pairThePhone(live, run.meeting, code: &code)
            _ = try await live.arrive("ask-document", timeout: 120)
            var previous = try await ledger()
            let ask = try mac.ask(message + ["-q", "Fine?", "-o", "Yes"], cwd: root)
            try live.release("ask-document")
            let steps = entry == .images
                ? [("reading", 0, 1), ("visible", 1, 0), ("opened", 0, 1)]
                : [("reading", 0, 1), ("version", 1, 1), ("nested", 1, 1), ("reopened", 0, 0)]
            for (step, links, downloads) in steps {
                _ = try await live.arrive(step, timeout: 100)
                let total = try await ledger()
                let direct = try await directConnected()
                let traffic = total.since(previous)
                previous = total
                let queries = traffic.kind("in:asset.link.get").msgs
                let files = traffic.kind("in:asset.get").msgs
                print("Document step \(step): \(queries) queries, \(files) downloads")
                XCTAssertEqual(queries, direct ? 0 : links)
                XCTAssertEqual(files, direct ? 0 : downloads)
                try live.release(step)
            }
            let exit = await ask.wait(timeout: 60)
            XCTAssertEqual(exit, 0, ask.stderr)
        } catch {
            runner.terminate()
            await cleanUp(result: run.result, derived: run.derived, udid: run.udid, code: code)
            throw error
        }
        let status = await runner.wait(timeout: 120)
        XCTAssertEqual(status, 0, String(runner.stdout.suffix(1500)))
        await cleanUp(result: run.result, derived: run.derived, udid: run.udid, code: code)
    }

    func testLocalPreviewFromMessage() async throws {
        try XCTSkipIf(environment.usesRealServices, "local development servers")
        let run = try await prepareRun()
        let meeting = run.meeting
        defer { meeting.remove() }
        let api = try await PreviewSite(body: Data("API connected".utf8))
        let page = try await PreviewSite(body: Data("""
        <!doctype html><meta name="viewport" content="width=device-width">
        <style>body{font:17px system-ui;margin:24px;color:#173c46}button{background:#07665f;color:white;padding:12px;border-radius:10px;border:0;font:inherit}</style>
        <h2>Local preview</h2><p id="route"></p><button onclick="load()">Connect to API</button>
        <p id="result"></p>
        <script>
        document.querySelector('#route').textContent = location.pathname + location.search + location.hash;
        async function load() {
          const read = () => fetch('http://' + location.hostname + ':\(api.port)/api').then(r=>r.text());
          const replies = await Promise.all([read(),read()]);
          document.querySelector('#result').textContent = replies.join(' · ');
        }
        </script>
        """.utf8))
        defer { withExtendedLifetime((page, api)) {} }
        let runner = try startPhone("testLocalPreviewFromMessage", run)
        let live = Live(meeting: meeting, runner: runner)
        var code = ""
        do {
            try await pairThePhone(live, meeting, code: &code)
            _ = try await live.arrive("ask-page")
            let ask = try mac.ask(["[Open local site](http://127.0.0.1:\(page.port)/app?mode=test#anchor)", "-q", "Ready?", "-o", "Yes"])
            try live.release("ask-page")
            _ = try await live.arrive("page-closed")
            let counts = try await ledger()
            let direct = try await directConnected()
            for kind in ["in:preview.start", "in:preview.end"] {
                if direct {
                    XCTAssertEqual(counts.kind(kind).msgs, 0)
                } else {
                    XCTAssertGreaterThan(counts.kind(kind).msgs, 0)
                }
            }
            XCTAssertEqual(counts.kind("out:preview.data").msgs, 0)
            try live.release("page-closed")
            await assertFinishes(ask)
        } catch {
            runner.terminate()
            await cleanUp(result: run.result, derived: run.derived, udid: run.udid, code: code)
            throw error
        }
        let status = await runner.wait(timeout: 120)
        XCTAssertEqual(status, 0, String(runner.stdout.suffix(1000)))
        await cleanUp(result: run.result, derived: run.derived, udid: run.udid, code: code)
    }

    // MARK: Mac side helpers

    private func directConnected() async throws -> Bool {
        let phones = try await mac.status()["phones"] as? [[String: Any]] ?? []
        return phones.contains { $0["direct"] as? Bool == true }
    }

    /// What the Mac counted so far (`channel ios status --json`).
    private func ledger() async throws -> AttachmentTrafficE2ETests.Ledger {
        AttachmentTrafficE2ETests.Ledger(status: try await mac.status())
    }

    /// What the UI test types to the Agent (see `AskHumanLiveUITests`).
    private static let message = "Also run the lint."

    /// What Claude Code's permission hook is given.
    private static let permissionPayload = """
    {"hook_event_name":"PermissionRequest","session_id":"live-permission","cwd":"/tmp/live-project","permission_mode":"default","tool_name":"Bash","tool_input":{"command":"rm -rf build","description":"Remove the build folder"}}
    """

    /// Reports an event of an Agent session to the Mac the way the Agent's own hooks do (the hidden
    /// `__agent-hook` command). The session is `claude:live-agent`; no terminal is ever launched.
    @discardableResult
    private func hook(_ event: String, extra: [String: Any] = [:]) async throws -> CmdResult {
        let project = mac.home.appendingPathComponent("project")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        var payload: [String: Any] = ["session_id": "live-agent", "cwd": project.path]
        payload.merge(extra) { _, new in new }
        let data = try JSONSerialization.data(withJSONObject: payload)
        let result = try await mac.cli(["__agent-hook", "claude", event], stdin: String(decoding: data, as: UTF8.self), timeout: 30)
        XCTAssertEqual(result.status, 0, result.stderr)
        return result
    }

    private func toolCall(_ command: String) -> [String: Any] {
        ["hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": ["command": command]]
    }

    private func devices() async -> [[String: Any]] {
        (try? await mac.jsonArray(["channel", "ios", "devices", "--json"])) ?? []
    }

    private func pushState() async -> String? { await devices().first?["push"] as? String }

    /// Where the Mac's pairing stands: `waiting` for a request, `pending` for the decision, `accepted`; nil without one.
    private func pairingStage() async -> String? {
        ((try? await mac.status())?["pairing"] as? [String: Any])?["stage"] as? String
    }

    private func poll(timeout: TimeInterval, _ check: () async -> Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if await check() { return true }
            try? await Task.sleep(nanoseconds: 200_000_000)
        }
        return false
    }

    // MARK: simulator and leftovers

    /// A clean device: no keychain items, no notification permission, no app. Uninstalling the app drops
    /// its notification settings; the keychain survives an uninstall, so it is reset. Only on request is
    /// the whole device erased.
    private func resetSimulator(_ udid: String) async throws {
        let env = ProcessInfo.processInfo.environment
        let home = FileManager.default.temporaryDirectory
        let simctl = "/usr/bin/xcrun"
        if env["AH_E2E_SIM_ERASE"] == "1" {
            _ = try? await AHE2ETests.run(simctl, ["simctl", "shutdown", udid], env: env, cwd: home, timeout: 120)
            let erase = try await AHE2ETests.run(simctl, ["simctl", "erase", udid], env: env, cwd: home, timeout: 180)
            guard erase.status == 0 else { throw E2EError("simctl erase failed: \(erase.stderr)") }
        }
        // Booting a booted device fails, which is fine; what matters is that it is up.
        _ = try? await AHE2ETests.run(simctl, ["simctl", "boot", udid], env: env, cwd: home, timeout: 120)
        let boot = try await AHE2ETests.run(simctl, ["simctl", "bootstatus", udid, "-b"], env: env, cwd: home, timeout: 300)
        guard boot.status == 0 else { throw E2EError("the simulator did not boot: \(boot.stderr)") }
        // Not installed (a first run): fine too.
        let bundle = env["AH_E2E_BUNDLE_ID"] ?? "com.naituw.humaninloop.ios"
        _ = try? await AHE2ETests.run(simctl, ["simctl", "uninstall", udid, bundle], env: env, cwd: home, timeout: 120)
        let keychain = try await AHE2ETests.run(simctl, ["simctl", "keychain", udid, "reset"], env: env, cwd: home, timeout: 120)
        guard keychain.status == 0 else { throw E2EError("simctl keychain reset failed: \(keychain.stderr)") }
        await waitUntilQuiet(udid)
    }

    /// Waits until the simulator stops doing work of its own (first boot, indexing, widgets): a UI test
    /// that starts on top of it sees every wait stretch by minutes. Gives up quietly after `timeout`.
    private func waitUntilQuiet(_ udid: String, timeout: TimeInterval = 900) async {
        let env = ProcessInfo.processInfo.environment
        let home = FileManager.default.temporaryDirectory
        let deadline = Date().addingTimeInterval(timeout)
        var quietChecks = 0
        while Date() < deadline, quietChecks < 3 {
            // The simulator's processes are the children of its `launchd_sim`.
            guard let listing = try? await AHE2ETests.run("/bin/ps", ["-Ao", "pid,command"], env: env, cwd: home, timeout: 30),
                  let line = listing.stdout.split(separator: "\n").first(where: { $0.contains("launchd_sim") && $0.contains(udid) }),
                  let pid = line.split(separator: " ").first.map(String.init),
                  let top = try? await AHE2ETests.run(
                      "/usr/bin/top", ["-l", "2", "-s", "3", "-n", "2000", "-stats", "pid,ppid,cpu"], env: env, cwd: home, timeout: 90)
            else { return }
            // The first sample of `top` holds averages since the start of each process; the second is current.
            var sample = 0
            var busy = 0.0
            for row in top.stdout.split(separator: "\n") {
                let columns = row.split(separator: " ")
                if columns.first == "PID" {
                    sample += 1
                } else if sample == 2, columns.count == 3, columns[1] == pid {
                    busy += Double(columns[2]) ?? 0
                }
            }
            // Under half a core, three times in a row.
            quietChecks = busy < 50 ? quietChecks + 1 : 0
        }
    }

    /// Deletes the result bundle and checks that the pairing code is nowhere in what the run left behind.
    private func cleanUp(result: URL, derived: URL, udid: String, code: String) async {
        // Before the pairing code exists nothing secret can be in the result bundle, so a run that failed
        // that early keeps it for diagnosis.
        if code.isEmpty, let keep = ProcessInfo.processInfo.environment["AH_E2E_KEEP_LOGS"], !keep.isEmpty,
           FileManager.default.fileExists(atPath: result.path)
        {
            try? FileManager.default.createDirectory(atPath: keep, withIntermediateDirectories: true)
            let target = URL(fileURLWithPath: keep).appendingPathComponent("ui-run.xcresult")
            try? FileManager.default.removeItem(at: target)
            if (try? FileManager.default.moveItem(at: result, to: target)) != nil { return }
        }
        try? FileManager.default.removeItem(at: result)
        // No code yet (the run failed before pairing started): nothing to look for, and an empty pattern
        // would match every line.
        guard !code.isEmpty else { return }
        let library = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Developer/CoreSimulator/Devices/\(udid)/data/Library")
        for place in [derived.appendingPathComponent("Logs"), library.appendingPathComponent("Keyboard"), library.appendingPathComponent("Logs")]
        where FileManager.default.fileExists(atPath: place.path) {
            // The pattern goes through stdin so that it never shows up in a process listing.
            let found = try? await AHE2ETests.run(
                "/usr/bin/grep", ["-rlaF", "-f", "/dev/stdin", place.path], env: [:], cwd: FileManager.default.temporaryDirectory,
                stdin: code + "\n", timeout: 120
            )
            if found?.status == 0 {
                let files = found?.stdout.split(separator: "\n").map(String.init) ?? []
                XCTFail("the pairing code was left in \(files.count) file(s) under \(place.lastPathComponent); they were deleted")
                for file in files { try? FileManager.default.removeItem(atPath: file) }
            }
        }
    }
}

/// The two halves of the scenario meet through files: `ui/<name>` is written by the UI test when it
/// reaches a point, `host/<name>` by the Mac side when it did its part. The content is a payload.
private final class Meeting: @unchecked Sendable {
    let dir: URL
    /// A named pipe: the pairing code passes through the kernel and never lands in a file.
    private var codePipe: URL { dir.appendingPathComponent("code") }

    init() throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("ah-live-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: dir.appendingPathComponent("ui"), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: dir.appendingPathComponent("host"), withIntermediateDirectories: true)
        guard mkfifo(codePipe.path, 0o600) == 0 else { throw E2EError("mkfifo failed (errno \(errno))") }
    }

    func remove() { try? FileManager.default.removeItem(at: dir) }

    /// Writes the code (and a newline) into the pipe once the UI test has it open for reading.
    func hand(code: String, timeout: TimeInterval = 60) async throws {
        let deadline = Date().addingTimeInterval(timeout)
        var fd: Int32 = -1
        while Date() < deadline {
            // Fails with ENXIO until a reader is there; the non-blocking open keeps us from hanging.
            fd = open(codePipe.path, O_WRONLY | O_NONBLOCK)
            if fd >= 0 { break }
            try await Task.sleep(nanoseconds: 100_000_000)
        }
        guard fd >= 0 else { throw E2EError("the UI test never opened the pipe for the pairing code") }
        defer { close(fd) }
        let bytes = Array((code + "\n").utf8)
        var written = 0
        while written < bytes.count {
            let n = bytes[written...].withUnsafeBytes { write(fd, $0.baseAddress, $0.count) }
            if n > 0 {
                written += n
            } else if n < 0, errno == EAGAIN || errno == EINTR {
                try await Task.sleep(nanoseconds: 10_000_000)
            } else {
                throw E2EError("writing the pairing code failed (errno \(errno))")
            }
        }
    }
}

private struct Live {
    let meeting: Meeting
    let runner: Cmd

    /// Waits until the UI test reaches `name` and returns its payload. Fails early when the UI test
    /// is gone.
    func arrive(_ name: String, timeout: TimeInterval = 240) async throws -> String {
        let file = meeting.dir.appendingPathComponent("ui/\(name)")
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if let payload = try? String(contentsOf: file, encoding: .utf8) { return payload }
            if !runner.isRunning {
                // One last look: it may have written the file just before it ended.
                if let payload = try? String(contentsOf: file, encoding: .utf8) { return payload }
                // Let the output handlers drain: why the run ended is in its last lines.
                await runner.wait(timeout: 5)
                throw E2EError("the UI test ended before reaching \(name) (reached: \(reached())):\n\(output(lines: 40))")
            }
            try await Task.sleep(nanoseconds: 100_000_000)
        }
        throw E2EError("the UI test did not reach \(name) within \(Int(timeout)) s (reached: \(reached())); xcodebuild so far:\n\(output(lines: 30))")
    }

    /// The points the UI test announced so far.
    private func reached() -> String {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: meeting.dir.appendingPathComponent("ui").path)) ?? []
        return names.isEmpty ? "nothing" : names.sorted().joined(separator: ", ")
    }

    private func output(lines: Int) -> String {
        let out = runner.stdout.split(separator: "\n").suffix(lines).joined(separator: "\n")
        let err = runner.stderr.split(separator: "\n").suffix(10).joined(separator: "\n")
        return err.isEmpty ? out : out + "\n-- stderr --\n" + err
    }

    func release(_ name: String, _ payload: String = "") throws {
        try payload.write(to: meeting.dir.appendingPathComponent("host/\(name)"), atomically: true, encoding: .utf8)
    }
}
