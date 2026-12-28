import Foundation
import XCTest

/// Where the real Mac binary and the broker live; the tests skip themselves without them.
///
/// Two modes: the local broker (`AH_E2E_BROKER_DIR`), or the real services (`AH_E2E_REAL_FROM`: `system`, or the
/// config directory of an already configured sandbox, whose broker and relay the throwaway Macs take over).
struct E2EEnvironment {
    var askHumanBinary: String
    /// The local broker's directory; `nil` when the run uses the real services.
    var brokerDirectory: URL?
    var node: String
    /// The configured Mac to borrow the broker and relay settings from.
    var realServices: ConfiguredMac?
    /// The bundle id the phone registers its push token under. The real relay only accepts the app's own.
    var phoneBundleId: String

    var usesRealServices: Bool { realServices != nil }

    static func current() throws -> E2EEnvironment {
        let env = ProcessInfo.processInfo.environment
        guard let bin = env["AH_E2E_BIN"], !bin.isEmpty else {
            throw XCTSkip("AH_E2E_BIN is not set (path of the installed AskHuman binary)")
        }
        let real = env["AH_E2E_REAL_FROM"].flatMap { value -> ConfiguredMac? in
            if value.isEmpty { return nil }
            return value == "system" ? .system : .sandbox(URL(fileURLWithPath: value))
        }
        let local = env["AH_E2E_BROKER_DIR"].flatMap { $0.isEmpty ? nil : URL(fileURLWithPath: $0) }
        guard real != nil || local != nil else {
            throw XCTSkip("AH_E2E_BROKER_DIR (ios/Tools/local-broker, after npm install) or AH_E2E_REAL_FROM is not set")
        }
        return E2EEnvironment(
            askHumanBinary: bin,
            brokerDirectory: real == nil ? local : nil,
            node: env["AH_E2E_NODE"] ?? "/opt/homebrew/bin/node",
            realServices: real,
            phoneBundleId: env["AH_E2E_BUNDLE_ID"].flatMap { $0.isEmpty ? nil : $0 } ?? "com.example.e2e"
        )
    }
}

/// The configured Mac whose broker and relay settings a run borrows: the account's own (System) instance, or the
/// directory of a sandbox.
enum ConfiguredMac {
    case system
    case sandbox(URL)

    /// The command-line prefix that names it. An instance is never chosen by an environment variable.
    var selector: [String] {
        switch self {
        case .system: return ["--instance", "system"]
        case .sandbox(let home): return ["--instance", "isolated", "--home", home.path]
        }
    }
}

/// How a throwaway Mac is pointed at a broker (what `MacInstance` hands to `channel set ios`).
struct BrokerSettings {
    /// Extra `channel set ios` arguments.
    var arguments: [String]
    /// The command's standard input: the broker password or a connection string.
    var stdin: String
    /// Entries merged into the iOS channel's seed config.
    var seed: [String: Any] = [:]
}

/// The broker a test case runs against.
protocol E2EBroker: AnyObject, Sendable {
    /// For the checks that no secret leaks.
    var password: String { get }
    func settings() -> BrokerSettings
    func stop()
}

/// The real services (the configured MQTT broker and the push relay). The throwaway Macs take over the settings of a
/// configured Mac through its connection string, exactly as a user's second Mac would. The string
/// carries the broker password: it lives in this process only, and is never printed or written.
final class RealBroker: E2EBroker, @unchecked Sendable {
    let password: String
    private let connection: String

    init(environment: E2EEnvironment) async throws {
        guard let configured = environment.realServices else { throw E2EError("no configured Mac to take the services from") }
        let scratch = FileManager.default.temporaryDirectory.appendingPathComponent("ah-e2e-export-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: scratch) }
        let exported = try await run(
            environment.askHumanBinary, configured.selector + ["channel", "ios", "export"],
            env: [
                "HOME": scratch.path, "LANG": "en_US.UTF-8",
                "PATH": ProcessInfo.processInfo.environment["PATH"] ?? "/usr/bin:/bin",
            ],
            cwd: scratch
        )
        let text = exported.stdout.trimmingCharacters(in: .whitespacesAndNewlines)
        // Only stderr may be quoted below: stdout is the secret.
        guard exported.status == 0, text.hasPrefix("ahconn1.") else {
            throw E2EError("the configured Mac has no connection string to share: \(exported.stderr)")
        }
        connection = text
        password = try Self.password(inConnection: text)
    }

    /// A push waits for the Mac to be idle unless told otherwise, and whether this machine is idle is up to its
    /// owner: the throwaway Macs push at once, so that a run does not depend on it.
    func settings() -> BrokerSettings {
        BrokerSettings(arguments: ["--connection-stdin"], stdin: connection, seed: ["alertAfterSecs": 0])
    }

    func stop() {}

    /// `ahconn1.` + base64url of a JSON object whose `pw` is the broker password.
    private static func password(inConnection text: String) throws -> String {
        var body = String(text.dropFirst("ahconn1.".count)).replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        while body.count % 4 != 0 { body += "=" }
        guard let data = Data(base64Encoded: body),
              let json = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let password = json["pw"] as? String, !password.isEmpty
        else { throw E2EError("the connection string has no broker password") }
        return password
    }
}

/// The local MQTT broker (Node, aedes) on a free loopback port.
final class LocalBroker: E2EBroker, @unchecked Sendable {
    let username = "e2e"
    let password = "pw-" + UUID().uuidString.prefix(8).lowercased()
    private(set) var port = 0
    private let cmd: Cmd

    init(environment: E2EEnvironment) async throws {
        guard let directory = environment.brokerDirectory else { throw E2EError("no local broker directory") }
        cmd = Cmd(
            environment.node, ["broker.js", "--port", "0", "--user", "e2e:\(password)"],
            env: ["PATH": ProcessInfo.processInfo.environment["PATH"] ?? ""], cwd: directory
        )
        try cmd.start()
        guard let line = await cmd.waitForLine(timeout: 15, { $0.hasPrefix("READY ") }),
              let data = line.dropFirst(6).data(using: .utf8),
              let json = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let port = json["port"] as? Int
        else {
            cmd.terminate()
            throw E2EError("the local broker did not start: \(cmd.stderr)")
        }
        self.port = port
    }

    func settings() -> BrokerSettings {
        BrokerSettings(
            arguments: [
                "--host", "127.0.0.1", "--port", "\(port)", "--username", username,
                "--relay-url", "http://127.0.0.1:9", "--password-stdin",
            ],
            stdin: password,
            // Plain TCP is allowed for the loopback broker.
            seed: ["insecureLocal": true]
        )
    }

    func stop() { cmd.terminate() }
}

/// A throwaway Mac: its own config directory (so its own daemon, socket and config), no keychain,
/// popup off.
///
/// The instance MUST be an isolated sandbox (`--instance isolated --home`), not a `HOME` alone. On macOS the
/// daemon is started through a launchd job whose label is global unless the instance has a home of its own (a
/// Dev Instance gets its own label); a HOME-only sandbox therefore boots out the user's real daemon
/// and any in-flight request with it. Every command line carries the selector: the environment never selects an
/// instance. A process tree that is not started by this class (a real Agent whose hooks and MCP servers run on
/// their own) inherits `targetEnvironment()` instead.
final class MacInstance: @unchecked Sendable {
    let home: URL
    let configDir: URL
    let environment: E2EEnvironment
    let env: [String: String]
    /// The command-line prefix that selects this sandbox.
    let selector: [String]
    private var children: [Cmd] = []

    init(environment: E2EEnvironment, broker: E2EBroker, macName: String = "E2E Mac") async throws {
        self.environment = environment
        home = FileManager.default.temporaryDirectory.appendingPathComponent("ah-e2e-\(UUID().uuidString.prefix(8))")
        configDir = home.appendingPathComponent("home")
        try FileManager.default.createDirectory(at: configDir, withIntermediateDirectories: true)
        selector = ["--instance", "isolated", "--home", configDir.path]
        env = [
            "HOME": home.path,
            "PATH": ProcessInfo.processInfo.environment["PATH"] ?? "/usr/bin:/bin",
            "LANG": "en_US.UTF-8",
        ]
        precondition(configDir.path.hasPrefix(FileManager.default.temporaryDirectory.path))
        // The popup stays closed so that requests go to the phone only.
        //
        // The language is pinned in the config because `LANG` above does not do it: on macOS the CLI and
        // the daemon follow the system's preferred languages, so on a Mac set to another language they
        // would print in that language, and the tests that look for English text (the canceled status,
        // the away status, the Stop confirmation) would fail there.
        let settings = broker.settings()
        let seed: [String: Any] = [
            "general": ["language": "en"],
            "channels": [
                "popup": ["enabled": false],
                "ios": settings.seed,
            ],
        ]
        try JSONSerialization.data(withJSONObject: seed).write(to: configDir.appendingPathComponent("config.json"))
        do {
            let set = try await cli(["channel", "set", "ios", "--enable"] + settings.arguments + ["--mac-name", macName],
                                    stdin: settings.stdin)
            guard set.status == 0 else { throw E2EError("channel set ios failed: \(set.stderr) \(set.stdout)") }
            // Configuration writes and status reads both leave a stopped daemon alone.
            let start = try await cli(["daemon", "start"])
            guard start.status == 0 else { throw E2EError("daemon start failed: \(start.stderr)") }
            try await waitForBroker()
        } catch {
            // The test case cannot tear down an instance whose initializer never returned.
            await stop()
            throw error
        }
    }

    /// Runs `AskHuman` with `args` in `cwd` (the instance's home by default).
    @discardableResult
    func cli(_ args: [String], stdin: String? = nil, cwd: URL? = nil, timeout: TimeInterval = 60) async throws -> CmdResult {
        try await run(environment.askHumanBinary, selector + args, env: env, cwd: cwd ?? home, stdin: stdin, timeout: timeout)
    }

    func json(_ args: [String]) async throws -> [String: Any] {
        let result = try await cli(args)
        guard result.status == 0, let data = result.stdout.data(using: .utf8),
              let object = try JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { throw E2EError("bad JSON from \(args.joined(separator: " ")): \(result.stderr) \(result.stdout.prefix(200))") }
        return object
    }

    func jsonArray(_ args: [String]) async throws -> [[String: Any]] {
        let result = try await cli(args)
        guard result.status == 0, let data = result.stdout.data(using: .utf8),
              let array = try JSONSerialization.jsonObject(with: data) as? [[String: Any]]
        else { throw E2EError("bad JSON array from \(args.joined(separator: " ")): \(result.stderr) \(result.stdout.prefix(200))") }
        return array
    }

    func status() async throws -> [String: Any] { try await json(["channel", "ios", "status", "--json"]) }

    /// What the environment of every process of this instance contains: the pinned target names the sandbox's home.
    /// (`ps eww` prints it, so a process the instance started can be told from anyone else's.)
    var processMarker: String { "\"home\":\"\(configDir.path)\"" }

    /// What keeps a process tree this class does not start in this sandbox: a real Agent spawns its own hooks and MCP
    /// servers, which cannot carry the selector on a command line. The resolved target (one line, so it also fits a TOML
    /// string) is what the selector resolves to, and every `AskHuman` below the Agent inherits it.
    func targetEnvironment() async throws -> [String: String] {
        let target = try await json(["dev", "target"])
        let line = try JSONSerialization.data(withJSONObject: target, options: [.sortedKeys])
        return ["ASKHUMAN_RESOLVED_TARGET_V1": String(decoding: line, as: UTF8.self)]
    }

    func waitForBroker() async throws {
        let deadline = Date().addingTimeInterval(30)
        while Date() < deadline {
            if let status = try? await status(), status["connected"] as? Bool == true { return }
            try await Task.sleep(nanoseconds: 300_000_000)
        }
        throw E2EError("the Mac never connected to the broker")
    }

    /// Starts a pairing and returns the pairing code the phone takes in.
    func startPairing() async throws -> String {
        let cmd = Cmd(environment.askHumanBinary, selector + ["channel", "ios", "pair"], env: env, cwd: home)
        try cmd.start()
        children.append(cmd)
        guard let line = await cmd.waitForLine(timeout: 30, { $0.hasPrefix("ahpair1.") }) else {
            throw E2EError("no pairing code: \(cmd.stderr.suffix(300))")
        }
        return line.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Starts `AskHuman` with the given arguments and returns the running process. It runs in `cwd` (the
    /// instance's home by default), and a request names the git root of that directory as its project.
    func ask(_ args: [String], stdin: String? = nil, cwd: URL? = nil) throws -> Cmd {
        let cmd = Cmd(environment.askHumanBinary, selector + args, env: env, cwd: cwd ?? home, stdin: stdin)
        try cmd.start()
        children.append(cmd)
        return cmd
    }

    /// What the processes started through this instance did, for the evidence of a failed test. The
    /// output of `channel` commands is left out: `ios pair` prints the pairing code (and a QR code of it).
    func report() -> String {
        children.map { child in
            // The sandbox selector is the same for every child: leave it out.
            let own = Array((child.process.arguments ?? []).dropFirst(selector.count))
            let args = own.prefix(3).joined(separator: " ")
            let state = child.isRunning ? "running" : "exit \(child.process.terminationStatus)"
            if own.first == "channel" { return "child [\(args)] \(state)" }
            return "child [\(args)] \(state) stdout=\(child.stdout.prefix(400)) stderr=\(child.stderr.suffix(400))"
        }.joined(separator: "\n")
    }

    func stop() async {
        for child in children { child.terminate() }
        _ = try? await cli(["daemon", "stop"], timeout: 20)
        await releaseSystemResources()
        try? FileManager.default.removeItem(at: home)
    }

    /// `daemon stop` leaves things behind: the launchd job (loaded, not running) and the GUI host.
    private func releaseSystemResources() async {
        // Only ever an instance job: the production daemon's plist has no ".instance." in its label.
        let plist = configDir.appendingPathComponent("daemon-launchd.plist")
        if let text = try? String(contentsOf: plist, encoding: .utf8), text.contains(".daemon.instance.") {
            _ = try? await run("/bin/launchctl", ["bootout", "gui/\(getuid())", plist.path], env: [:], cwd: home, timeout: 20)
        }
        // Helper processes (the GUI host above all) can start late; sweep a few times. A process is
        // ours only if its pinned target names this instance's throwaway home.
        for round in 0..<4 {
            let pids = await processes(carrying: processMarker)
            if pids.isEmpty { return }
            for pid in pids { kill(pid, round < 2 ? SIGTERM : SIGKILL) }
            try? await Task.sleep(nanoseconds: 300_000_000)
        }
    }

    /// Processes of the AskHuman binary under test whose environment contains `marker`. (`ps e` only
    /// shows an environment when it is asked about one process at a time.)
    private func processes(carrying marker: String) async -> [Int32] {
        guard let list = try? await run("/bin/ps", ["-axo", "pid=,command="], env: [:], cwd: home, timeout: 20) else { return [] }
        var found: [Int32] = []
        for line in list.stdout.split(whereSeparator: \.isNewline) where line.contains(environment.askHumanBinary) {
            guard let pid = line.split(separator: " ").first.flatMap({ Int32($0) }) else { continue }
            if let detail = try? await run("/bin/ps", ["eww", "-p", "\(pid)"], env: [:], cwd: home, timeout: 20),
               detail.stdout.contains(marker) {
                found.append(pid)
            }
        }
        return found
    }
}
