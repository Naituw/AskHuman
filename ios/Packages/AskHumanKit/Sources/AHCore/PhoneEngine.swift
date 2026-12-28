import Foundation
import CryptoKit
import Network
import AHProtocol
import AHStore
import AHTransport

/// Static configuration of the engine.
public struct EngineConfig: Sendable {
    public var deviceName: String
    public var deviceIcon: String?
    public var appVersion: String
    public var bundleId: String
    /// APNs environment of this build: `dev` (Xcode installs) or `prod` (TestFlight, App Store).
    public var pushEnv: String
    /// Debug builds may reach a loopback test broker over plain TCP.
    public var allowPlainLoopback: Bool
    /// Where downloaded attachments are kept.
    public var assetDirectory: URL
    /// The least time between two ledger sends to the same Mac that nothing asked for (docs/specs/ios-traffic.md). The
    /// ledger is a running total whose only readers are a monthly reminder and a usage page, so it does not follow the
    /// traffic; the usage page asks the Macs for a fresh one when it opens (`refreshTraffic`). Tests shorten it.
    public var trafficInterval: TimeInterval
    /// Shorter connect timeout on the first endpoint when an alternate transport (e.g. WSS) is available.
    public var fastFallbackTimeout: TimeInterval
    /// Production conflates snapshots. Tests can retain a publication sequence for inspection.
    var stateBufferSize = 1

    public static let defaultTrafficInterval: TimeInterval = 30 * 60
    public static let defaultFastFallbackTimeout: TimeInterval = 2

    public init(
        deviceName: String, deviceIcon: String? = nil, appVersion: String, bundleId: String, pushEnv: String, allowPlainLoopback: Bool,
        assetDirectory: URL, trafficInterval: TimeInterval = EngineConfig.defaultTrafficInterval,
        fastFallbackTimeout: TimeInterval = EngineConfig.defaultFastFallbackTimeout
    ) {
        self.deviceName = deviceName
        self.deviceIcon = deviceIcon
        self.appVersion = appVersion
        self.bundleId = bundleId
        self.pushEnv = pushEnv
        self.allowPlainLoopback = allowPlainLoopback
        self.assetDirectory = assetDirectory
        self.trafficInterval = trafficInterval
        self.fastFallbackTimeout = fastFallbackTimeout
    }
}

/// The session engine: owns the broker connection and one session per paired Mac, applies what the
/// Macs send, and carries what the user does back to them. It is an actor, so all of its state is
/// touched one event at a time; the UI sees immutable `EngineState` snapshots.
public actor PhoneEngine: RemoteBackend {
    // MARK: dependencies

    let vault: Vault
    let store: LocalStore
    let broker: BrokerClient
    let clock: EngineClock
    let relay: RelayRegistering
    var config: EngineConfig

    // MARK: outputs

    public nonisolated let states: AsyncStream<EngineState>
    public nonisolated let events: AsyncStream<EngineEvent>
    let stateOut: AsyncStream<EngineState>.Continuation
    let eventOut: AsyncStream<EngineEvent>.Continuation

    var directBrowser: any DirectEndpointBrowsing = DirectBrowser()
    var browserTask: Task<Void, Never>?
    var discovered: [String: NWEndpoint] = [:]
    var remainingTargets: [String: [DirectDialTarget]] = [:]
    var dialDirect: @Sendable ([DirectDialTarget]) async -> DirectDialResult? = { await DirectSocket.connectDirectMode(endpoints: $0) }
    var directPeerState: [String: DirectPeerPhase] = [:]
    var directBackoff: [String: ReconnectBackoff] = [:]
    var directConnectTasks: [String: Task<Void, Never>] = [:]
    var pairingTask: Task<Void, Never>?
    var autoDirect = true
    var directSockets: [String: DirectSocket] = [:]
    var directLinkIds: [String: String] = [:]
    var pendingDirectClose: [String: Task<Void, Never>] = [:]
    var directAttempts: [String: DirectAttempt] = [:]
    var unreachable: Set<String> = []
    var pages: [String: PageSession] = [:]

    // MARK: connection state

    var started = false
    var foreground = false
    /// Only exports actively requested by another app may keep the transport alive in the background.
    var assetExports: [UUID: String] = [:]
    var exportingMacIds: Set<String> { Set(assetExports.values) }
    var phase: ConnectionPhase = .idle
    var settings: BrokerSettings?
    var endpoints: [BrokerEndpoint] = []
    var endpointIndex = 0
    var connectAttempt: UInt64 = 0
    var fastFallbackUsed = false
    var attemptUsedFastFallback = false
    var lastNetworkPath: (satisfied: Bool, fingerprint: String)?
    var backoff = ReconnectBackoff()
    var everConnected = false
    /// Subscriptions still waiting for their SUBACK on the current connection.
    var pendingSubscriptions: Set<String> = []
    var subscribed = false
    var presenceSettled = false
    var foregroundPublished = false
    var exportPresencePublished = false
    /// A new file promise waits until an already-started goodbye has released the old connection.
    var departing = false
    /// The token of the link probe in flight until it comes back (`PhoneEngine+Repair.swift`).
    var probeToken: Data?
    /// When a notification last made the engine look into each Mac's session: a burst of
    /// notifications must not become a burst of repairs.
    var lastRepairAt: [String: Date] = [:]
    var timers: [String: Task<Void, Never>] = [:]
    var timerSerial = 0
    var bucket: TokenBucket
    var eventLoop: Task<Void, Never>?

    // MARK: domain state

    var macs: [String: MacRuntime] = [:]
    var requests: [String: RequestRuntime] = [:]
    var outbox: [String: OutboxItem] = [:]
    var transmittingOutboxIds: Set<String> = []
    var historyRevision = 0
    var traffic: TrafficStats?
    var trafficBroker: String?
    var trafficLedger = TrafficLedger()
    var trafficLedgerDirty = false
    var trafficStorageIssue = false
    enum EventPublication { case normal, trafficOnly, published }
    var priorityRequestKey: String?
    var trafficPending: Set<String> = []
    var trafficInFlight: Set<String> = []
    var trafficFlushToken: [String: UInt64] = [:]
    /// When each Mac was last sent this phone's ledger by this process. It outlives the Macs' handshakes: the ledger is
    /// not sent at every session, only when `EngineConfig.trafficInterval` has passed. Empty for a Mac until the first send.
    var trafficSentAt: [String: Date] = [:]
    /// When each Mac was last asked for its records (`refreshTraffic`), so that a page that is opened again and again
    /// asks once a minute at most.
    var trafficAskedAt: [String: Date] = [:]
    var announcedPhoneTraffic: [String: TrafficRecord] = [:]
    var pairingFlow: PairingFlow?
    var pairDoneWaiters: [CheckedContinuation<Void, Never>] = []
    /// Latest presence of every Mac device seen on this connection (also those not paired yet).
    private static let presenceCacheMax = 512
    private static let updateRecoveryTimeoutSecs: TimeInterval = 90
    private let clientIdSuffix: String = Bytes.random(4).map { String(format: "%02x", $0) }.joined()
    var presenceCache: [String: Presence] = [:]
    /// Outcome of the last pairing, kept until the UI dismisses it.
    var terminalPairing: PairingState?
    var deviceToken: Data?
    var pushStatus: PushStatus = .noToken
    var relayPushStatuses: [String: PushStatus] = [:]
    var pushEpoch: UInt64 = 0
    var pushSent: [String: String] = [:]
    var downloads: [DownloadKey: Download] = [:]
    /// Macs whose active downloads survived a probe-driven reconnect and must resume once synced.
    var resumeTransfersOnSync: Set<String> = []
    var uploadMailboxes: [String: UploadMailbox] = [:]
    var uploadOwners: [String: String] = [:]
    var uploadBegins: [String: UploadBegin] = [:]

    // MARK: agents, watches, interjections and tasks

    /// Watches the user has open (`AgentItem.id`): the Mac forgets them with the connection, so
    /// they are asked for again after every handshake.
    var wantedWatches: Set<String> = []
    var watches: [String: WatchState] = [:]
    /// How each wanted watch is doing, for the watchdog that asks again for one that has gone quiet.
    var watchHealth: [String: WatchHealth] = [:]
    /// The Agent of the last `follow.set` per Mac, to name the one a `limit` refusal is about.
    var followRequests: [String: String] = [:]
    // Keep completed uploads across disconnects until the Mac acknowledges the message.
    var interjectUploadedIds: [String: [String: Date]] = [:]
    var interjectBoxes: [String: ReplyMailbox<InterjectAck>] = [:]
    var interjectStateByIdBoxes: [String: ReplyMailbox<InterjectState>] = [:]
    /// Index the same mailboxes by Agent for legacy replies without a request id.
    var interjectStateBoxes: [String: Set<String>] = [:]
    /// Todo requests waiting for their answer (`PhoneEngine+Todos.swift`), and the Macs whose todo
    /// changes the screen wants to hear about.
    var todoBoxes: [String: ReplyMailbox<TodoReply>] = [:]
    /// The project screen and answer forms can be waiting for the same Mac's list.
    var todoListReaders: [String: [UUID: CheckedContinuation<ProjectTodos, Error>]] = [:]
    var wantedTodoWatches: Set<String> = []
    /// Numbers the session-history reads (`PhoneEngine+SessionHistory.swift`); a `reqId` only has to differ from
    /// the ones still waiting for an answer.
    var sessionHistorySeq = 0
    var taskOptions: [String: TaskOptionsState] = [:]
    var refreshingTaskOptions: Set<String> = []
    var taskSkills: [TaskSkillsKey: TaskSkillsState] = [:]
    var taskOptionsRequests: [String: String] = [:]
    var taskSkillsRequests: [TaskSkillsKey: String] = [:]
    var taskTodos: [String: [TodoOption]] = [:]
    var tasks: [TaskProgress] = []
    /// What was sent for each task, so a failed one can be sent again unchanged.
    var taskBodies: [String: TaskCreate] = [:]

    public init(
        vault: Vault, store: LocalStore, broker: BrokerClient, clock: EngineClock = SystemEngineClock(),
        relay: RelayRegistering = HTTPRelayClient(), config: EngineConfig
    ) {
        self.vault = vault
        self.store = store
        self.broker = broker
        self.clock = clock
        self.relay = relay
        self.config = config
        bucket = TokenBucket(rate: Wire.publishRatePerSec, burst: Wire.publishBurst, now: clock.now().timeIntervalSince1970)
        var stateCont: AsyncStream<EngineState>.Continuation!
        states = AsyncStream(bufferingPolicy: .bufferingNewest(config.stateBufferSize)) { stateCont = $0 }
        stateOut = stateCont
        var eventCont: AsyncStream<EngineEvent>.Continuation!
        events = AsyncStream(bufferingPolicy: .unbounded) { eventCont = $0 }
        eventOut = eventCont
    }

    deinit {
        browserTask?.cancel()
        stateOut.finish()
        eventOut.finish()
    }

    // MARK: lifecycle

    public func start() async {
        guard !started else { return }
        started = true
        settings = vault.broker
        for record in vault.pairings() {
            let meta = store.meta(macId: record.macId)
            var runtime = MacRuntime(record: record, lastSeenAt: meta.lastSeenAt)
            runtime.marks = Dictionary((meta.marks ?? []).map { ($0.key, $0) }, uniquingKeysWith: { _, later in later })
            macs[record.macId] = runtime
        }
        // If setForeground(true) ran before start() finished loading vault settings/pairings, connect now.
        if foreground || !assetExports.isEmpty {
            startDirectPeers()
            startConnecting()
        }
        for item in store.outboxItems() { outbox[item.clientMsgId] = item }
        for cached in store.cachedRequests() where macs[cached.macId] != nil {
            var state = RequestState.pending
            if let entry = outbox.values.filter({ $0.macId == cached.macId && $0.requestIds.contains(cached.requestId) })
                .max(by: { $0.createdAt < $1.createdAt }) {
                state = .sending(clientMsgId: entry.clientMsgId, since: entry.createdAt)
            }
            requests[cached.id] = RequestRuntime(cached: cached, state: state)
        }
        trafficLedger = store.trafficLedger()
        trafficLedger.localPhoneId = vault.phoneId()
        loadPhoneTraffic()
        eventLoop = Task { [weak self, broker] in
            for await event in broker.events {
                guard let self else { return }
                await self.handle(event)
            }
        }
        publish()
    }

    /// How long the app may stay inactive (on screen, but not receiving events) before it says goodbye.
    /// Control Center, the notification center, the app switcher and system alerts all do that, and the
    /// user is still looking at the app: they are not a departure, and the Mac should not see one.
    public static let inactiveGrace: TimeInterval = 10

    /// The app is on screen but not receiving events. The connection stays; a stay that outlasts
    /// `inactiveGrace` says goodbye as if the app had left. Leaving (`setForeground(false)`, which a
    /// locked phone or the home screen leads to within moments) says goodbye unless a file export is active. Coming back
    /// (`setForeground(true)`) keeps the connection.
    public func setInactive() async {
        // After a departure there is nothing to cut short, and a timer started now would end the next
        // stay in the foreground.
        guard foreground else { return }
        // Already counting: the stay began with the first call.
        guard timers["inactive"] == nil else { return }
        after("inactive", Self.inactiveGrace) { engine in await engine.setForeground(false) }
    }

    public func setForeground(_ value: Bool) async {
        // Either way the grace period is over: the app is active again, or it leaves right now.
        cancelTimer("inactive")
        guard foreground != value else {
            if value { startDirectPeers() }
            return
        }
        if !value, pairingFlow?.isDirect == true { await cancelPairing() }
        foreground = value
        if value {
            for id in exportingMacIds where isDirectMac(id) && directSockets[id] != nil {
                await sendHello(id, attempt: 1)
            }
            startDirectPeers()
            startConnecting()
            await ensureForegroundPresence()
            for id in macs.keys where macs[id]?.sync == .synced {
                maybeAutoConnectDirect(id)
                await reopenWatches(id)
            }
        } else if !assetExports.isEmpty {
            foregroundPublished = false
            exportPresencePublished = false
            flushTrafficLedgerToDisk()
            await suspendWatches()
            await reconcileBackgroundExports(enteringBackground: true)
        } else {
            flushTrafficLedgerToDisk()
            await goodbye()
            // The goodbye suspends this actor while the offline presence goes out. When the app came back
            // in the meantime (a system alert, the notification center …), its `startConnecting` found the
            // old link still up and did nothing, and the goodbye then dropped that link: the app would
            // sit there disconnected, in the foreground, until the next change of scene phase.
            if foreground || !assetExports.isEmpty { startDirectPeers(); startConnecting() }
        }
        publish()
    }

    public func refresh() async {
        guard foreground else { return }
        startDirectPeers()
        switch phase {
        case .backoff, .refused:
            phase = .idle
            backoff.reset()
            startConnecting()
        case .idle:
            startConnecting()
        case .connecting, .connected:
            break
        }
        for (id, mac) in macs where mac.online || (isDirectMac(id) && isTransportReady(for: id)) {
            if mac.sync.isHandshaken {
                await requestResync(id, stream: "inbox")
                await requestResync(id, stream: "agents")
            } else {
                // The handshake never finished: a snapshot would be ignored without an epoch, so
                // start it over (the user is looking at a list that cannot fill up otherwise).
                await restartHello(id)
            }
        }
        publish()
    }

    /// Says goodbye (offline presence) and drops the connection.
    func goodbye() async {
        departing = true
        updateDirectBrowser()
        for id in macs.keys where isDirectMac(id) {
            stopDirectPeer(id)
            resetPeer(id)
            directPeerState[id] = .idle
        }
        defer { departing = false }
        flushTrafficLedgerToDisk()
        cancelTimer("watchdog")
        cancelTimer("connect")
        cancelTimer("reconnect")
        await publishOfflinePresence()
        // Pairing completion reconciles MQTT once the in-flight confirmation has settled.
        guard !finishingBrokerPairing else { return }
        flushTrafficLedgerToDisk()
        disconnectBroker()
        resetConnectionState()
        phase = .idle
    }

    private func publishOfflinePresence() async {
        if case .connected = phase, let settings {
            let presence = Presence(o: 0, t: clock.nowMs() / 1000, r: "phone", fg: 0)
            if let payload = try? AHJSON.encoder.encode(presence) {
                _ = await publishPayload(topic: Wire.topicPresence(user: settings.username, deviceId: vault.phoneId()), payload: payload, retain: true)
            }
        }
    }

    func reconcileBackgroundExports(enteringBackground: Bool = false) async {
        guard !foreground else { return }
        for id in macs.keys where isDirectMac(id) && !exportingMacIds.contains(id) && directPeerState[id] != .idle {
            stopDirectPeer(id)
            resetPeer(id)
            directPeerState[id] = .idle
        }
        updateDirectBrowser()
        if enteringBackground {
            for id in exportingMacIds where isDirectMac(id) && directSockets[id] != nil {
                await sendHello(id, attempt: 1)
            }
        }
        guard !foreground else { return }
        if wantsBrokerConnection() {
            await exportBackgroundPresence()
        } else {
            await publishOfflinePresence()
            reconcileBrokerConnection()
        }
        publish()
    }

    private var finishingBrokerPairing: Bool {
        pairingFlow?.stage == .finishing && pairingFlow?.isDirect == false
    }

    func reconcileBrokerConnection() {
        guard !finishingBrokerPairing, !wantsBrokerConnection(), phase != .idle else { return }
        flushTrafficLedgerToDisk()
        cancelTimer("connect")
        cancelTimer("reconnect")
        disconnectBroker()
        resetConnectionState()
        phase = .idle
    }

    func disconnectBroker() {
        connectAttempt &+= 1
        broker.disconnect()
    }

    func resetConnectionState(preserveTransfers: Bool = false) {
        subscribed = false
        presenceSettled = false
        foregroundPublished = false
        exportPresencePublished = false
        pendingSubscriptions = []
        presenceCache = [:]
        probeToken = nil
        cancelTimer("settle")
        cancelTimer("probe")
        cancelTimer("traffic.publish")
        cancelTimer("traffic.ledger.save")
        for id in macs.keys where !isDirectMac(id) {
            resetPeer(id, preserveTransfers: preserveTransfers)
        }
    }

    func resetPeer(_ id: String, preserveTransfers: Bool = false) {
        closeLinks(id)
        cancelTimer("traffic." + id)
        trafficInFlight.remove(id)
        trafficFlushToken[id] = (trafficFlushToken[id] ?? 0) &+ 1
        macs[id]?.resetSession()
        cancelTimer("peer.auth." + id)
        cancelTimer("hello." + id)
        cancelTimer("hello.retry." + id)
        if preserveTransfers && downloads.values.contains(where: { $0.macId == id }) {
            resumeTransfersOnSync.insert(id)
        } else {
            resumeTransfersOnSync.remove(id)
            failTransfers(for: id, with: .macOffline)
        }
        failInterjects(for: id, with: .macOffline)
        failTodos(for: id, with: .macOffline)
        dropWatches(of: id)
        interruptTasks(of: id)
    }

    // MARK: timers

    /// Runs `body` after `seconds` unless a timer with the same key is scheduled in the meantime
    /// or `cancelTimer` is called.
    func after(_ key: String, _ seconds: TimeInterval, _ body: @escaping @Sendable (PhoneEngine) async -> Void) {
        timers[key]?.cancel()
        timerSerial += 1
        let serial = timerSerial
        let clock = clock
        timers[key] = Task { [weak self] in
            guard !Task.isCancelled else { return }
            do { try await clock.sleep(seconds: seconds) } catch { return }
            guard let self else { return }
            guard await self.timerIsCurrent(key, serial) else { return }
            await body(self)
        }
        timerSerials[key] = serial
    }

    var timerSerials: [String: Int] = [:]

    func timerIsCurrent(_ key: String, _ serial: Int) -> Bool {
        guard timerSerials[key] == serial else { return false }
        timerSerials[key] = nil
        timers[key] = nil
        return true
    }

    func cancelTimer(_ key: String) {
        timers.removeValue(forKey: key)?.cancel()
        timerSerials[key] = nil
    }

    // MARK: connecting

    var hasBrokerMac: Bool { macs.values.contains { $0.record.direct == nil } }
    var activeSettings: BrokerSettings? { pairingFlow?.settings ?? settings }

    func wantsBrokerConnection() -> Bool {
        guard activeSettings != nil else { return false }
        if !foreground { return exportingMacIds.contains { macs[$0] != nil && !isDirectMac($0) } }
        return hasBrokerMac || pairingFlow?.isDirect == false
    }

    func startConnecting() {
        guard wantsBrokerConnection(), let active = activeSettings else { return }
        switch phase {
        case .connecting, .connected: return
        case .idle, .backoff, .refused: break
        }
        cancelTimer("reconnect")
        endpoints = EndpointPlan.endpoints(
            host: active.host, port: active.port, wsPort: active.wsPort, lastTransport: active.lastTransport,
            allowPlainLoopback: config.allowPlainLoopback
        )
        endpointIndex = 0
        attemptConnect()
    }

    func attemptConnect() {
        guard let active = activeSettings, endpointIndex < endpoints.count else { return }
        let endpoint = endpoints[endpointIndex]
        connectAttempt &+= 1
        let attempt = connectAttempt
        phase = .connecting(via: endpoint.kind.rawValue)
        let phoneId = vault.phoneId()
        let will = Presence(o: 0, t: clock.nowMs() / 1000, r: "phone", fg: 0)
        // Use a 2s sequential fallback only on TLS when WSS is next on the first pass so blackholed
        // TLS ports fail over quickly without truncating a remembered working WSS handshake.
        let hasWssNext = endpoint.kind == .tls
            && endpointIndex + 1 < endpoints.count
            && endpoints[endpointIndex + 1].kind == .wss
        let useFastFallback = hasWssNext && !fastFallbackUsed && config.fastFallbackTimeout > 0
        attemptUsedFastFallback = useFastFallback
        let connectTimeout = useFastFallback ? config.fastFallbackTimeout : 8
        let timerGrace: TimeInterval = useFastFallback ? 0.25 : 4
        let params = BrokerConnectParams(
            clientId: "ah-" + phoneId + "-" + clientIdSuffix, username: active.username, password: active.password,
            keepAliveSecs: Wire.keepaliveSecs, connectTimeout: connectTimeout,
            will: (try? AHJSON.encoder.encode(will)).map {
                BrokerWill(topic: Wire.topicPresence(user: active.username, deviceId: phoneId), payload: $0)
            },
            attemptId: attempt
        )
        broker.connect(endpoint: endpoint, params: params)
        after("connect", connectTimeout + timerGrace) { engine in
            await engine.connectFailed(attempt: attempt, reason: "connection timed out")
        }
        publish()
    }

    func connectFailed(attempt: UInt64, reason: String) {
        guard attempt == connectAttempt, case .connecting = phase else { return }
        if attemptUsedFastFallback { fastFallbackUsed = true }
        disconnectBroker()
        if endpointIndex + 1 < endpoints.count {
            endpointIndex += 1
            attemptConnect()
        } else {
            scheduleReconnect(reason: reason)
        }
    }

    func scheduleReconnect(reason: String) {
        guard wantsBrokerConnection() else {
            phase = .idle
            publish()
            return
        }
        let delay = backoff.next()
        phase = .backoff(retryAt: clock.now().addingTimeInterval(delay), reason: reason)
        after("reconnect", delay) { engine in
            await engine.reconnectTimerFired()
        }
        publish()
    }

    func reconnectTimerFired() {
        if case .backoff = phase { phase = .idle }
        startConnecting()
    }

    // MARK: broker events

    func handle(_ event: BrokerEvent) async {
        var publication = EventPublication.normal
        switch event {
        case .connected(let via, let attempt):
            await onConnected(via: via, attempt: attempt)
        case .disconnected(let reason, let authFailed, let requested, let attempt):
            onDisconnected(reason: reason, authFailed: authFailed, requested: requested, attempt: attempt)
        case .subscribed(let topics, let failed):
            await onSubscribeResult(topics: topics, failed: failed)
        case .message(let topic, let payload, let retained):
            publication = await onMessage(topic: topic, payload: payload, retained: retained)
        }
        finishEventPublication(publication)
    }

    func finishEventPublication(_ eventPublication: EventPublication) {
        switch eventPublication {
        case .trafficOnly:
            // Coalesce traffic-only updates during bulk chunk transfers instead of republishing every packet.
            if timers["traffic.publish"] == nil {
                after("traffic.publish", 1) { engine in await engine.publish() }
            }
        case .normal:
            cancelTimer("traffic.publish")
            publish()
        case .published:
            cancelTimer("traffic.publish")
        }
    }

    func onConnected(via: BrokerEndpoint.Kind, attempt: UInt64) async {
        guard attempt == 0 || attempt == connectAttempt else { return }
        guard case .connecting = phase, let active = activeSettings else { return }
        cancelTimer("connect")
        fastFallbackUsed = false
        attemptUsedFastFallback = false
        phase = .connected(via: via.rawValue)
        backoff.reset()
        everConnected = true
        if via != .tcp, via.rawValue != active.lastTransport {
            rememberTransport(via.rawValue)
        }
        guard let phoneId = vault.stablePhoneId() else {
            disconnectBroker()
            resetConnectionState()
            scheduleReconnect(reason: "keychain")
            return
        }
        var topics = [
            Wire.topicDown(user: active.username, phoneId: phoneId),
            Wire.topicPresenceFilter(user: active.username),
        ]
        if let flow = pairingFlow, !flow.isDirect { topics.append(flow.pairTopic) }
        pendingSubscriptions = Set(topics)
        broker.subscribe(topics)
    }

    func rememberTransport(_ kind: String) {
        if pairingFlow?.isDirect == false {
            pairingFlow?.settings?.lastTransport = kind
        } else if var current = settings {
            current.lastTransport = kind
            settings = current
            vault.broker = current
        }
    }

    func onDisconnected(reason: String, authFailed: Bool, requested: Bool, attempt: UInt64) {
        if requested { return }
        guard attempt == 0 || attempt == connectAttempt else { return }
        let wasConnected: Bool
        if case .connected = phase { wasConnected = true } else { wasConnected = false }
        cancelTimer("connect")
        // Preserve in-flight background export downloads across retryable transport fallback attempts
        // until the replacement connection resyncs (auth failures still abort transfers immediately).
        let keepTransfers = !authFailed && !assetExports.isEmpty && !downloads.isEmpty && !resumeTransfersOnSync.isEmpty
        resetConnectionState(preserveTransfers: keepTransfers)
        if authFailed {
            if pairingFlow?.isDirect == false { failPairing(.authFailed) }
            phase = .refused("The broker refused the username or password.")
            return
        }
        if wasConnected {
            endpointIndex = 0
            scheduleReconnect(reason: reason)
        } else if case .connecting = phase {
            if attemptUsedFastFallback { fastFallbackUsed = true }
            if endpointIndex + 1 < endpoints.count {
                endpointIndex += 1
                attemptConnect()
            } else {
                scheduleReconnect(reason: reason)
            }
        }
    }

    func onSubscribeResult(topics: [String], failed: [String]) async {
        guard case .connected = phase else { return }
        if !failed.isEmpty {
            phase = .refused("The broker refused the subscription (check the broker's access rules).")
            disconnectBroker()
            resetConnectionState()
            if pairingFlow?.isDirect == false { failPairing(.failed("The broker refused the subscription.")) }
            return
        }
        pendingSubscriptions.subtract(topics)
        if let flow = pairingFlow, !flow.isDirect, topics.contains(flow.pairTopic), !flow.requestSent {
            await sendPairRequest()
        }
        if !subscribed, pendingSubscriptions.isEmpty {
            subscribed = true
            after("settle", 2) { engine in await engine.presenceSettledFired() }
            for id in macs.keys.sorted() where !isDirectMac(id) { await evaluateHello(id) }
        }
    }

    func presenceSettledFired() async {
        presenceSettled = true
        await ensureForegroundPresence()
        publish()
    }

    // MARK: own presence

    /// Publishes `fg = 1` once per connection, when the first Mac is in sync (or the presence
    /// messages have settled without any Mac being online).
    func ensureForegroundPresence() async {
        guard subscribed, let active = activeSettings else { return }
        if !foreground {
            if !assetExports.isEmpty { await exportBackgroundPresence() }
            return
        }
        guard !foregroundPublished else { return }
        let anySynced = macs.values.contains { $0.record.direct == nil && $0.sync == .synced }
        guard anySynced || presenceSettled else { return }
        foregroundPublished = true
        let presence = Presence(o: 1, t: clock.nowMs() / 1000, r: "phone", fg: 1)
        guard let payload = try? AHJSON.encoder.encode(presence) else { return }
        _ = await publishPayload(
            topic: Wire.topicPresence(user: active.username, deviceId: vault.phoneId()), payload: payload, retain: true
        )
    }

    // MARK: inbound

    func onMessage(topic: String, payload: Data, retained: Bool) async -> EventPublication {
        guard let active = activeSettings else { return .normal }
        count(received: payload.count)
        if let device = Wire.presenceDevice(user: active.username, topic: topic) {
            announcePhoneTraffic()
            await onPresence(device: device, payload: payload)
            return .normal
        }
        if topic == Wire.topicDown(user: active.username, phoneId: vault.phoneId()) {
            // The link probe publishes to this very topic: when it comes back, the connection works.
            if let token = probeToken, payload == token {
                probeToken = nil
                cancelTimer("probe")
                return .normal
            }
            return await onDown(topic: topic, payload: payload)
        }
        if let flow = pairingFlow, !flow.isDirect, topic == flow.pairTopic {
            await onPairTopic(payload: payload)
        }
        return .normal
    }

    func onPresence(device: String, payload: Data) async {
        guard let presence = try? AHJSON.decoder.decode(Presence.self, from: payload), presence.r == "mac" else { return }
        if presenceCache.count < Self.presenceCacheMax || presenceCache[device] != nil || macs[device] != nil {
            presenceCache[device] = presence
        }
        guard var mac = macs[device], mac.record.direct == nil else { return }
        let wasOnline = mac.online
        let wasUpdating = mac.recoveringUpdate
        let updateInProgress = presence.u == "updating" || presence.u == "recovering"
        if updateInProgress {
            mac.recoveringUpdate = true
            if !wasUpdating {
                after("update.timeout." + device, Self.updateRecoveryTimeoutSecs) { engine in
                    await engine.updateRecoveryTimedOut(device)
                }
            }
            for item in outbox.values where item.macId == device { cancelTimer("ack." + item.clientMsgId) }
        }
        if presence.o != 1 {
            closeLinks(device)
            if wasOnline {
                if !mac.recoveringUpdate { failTransfers(for: device, with: .macOffline) }
                failInterjects(for: device, with: .macOffline)
                failTodos(for: device, with: .macOffline)
                dropWatches(of: device)
                interruptTasks(of: device)
            }
            mac.resetSession()
            cancelTimer("hello.retry." + device)
        }
        mac.presence = presence
        if presence.o == 1 {
            mac.lastSeenAt = clock.now()
            var meta = store.meta(macId: device)
            meta.lastSeenAt = mac.lastSeenAt
            meta.lastEpoch = mac.epoch
            store.saveMeta(meta, macId: device)
        }
        macs[device] = mac
        await evaluateHello(device)
        // Keep transfers and submissions parked until the authoritative inbox has recovered.
        if wasUpdating && !updateInProgress && macs[device]?.sync == .synced {
            await requestResync(device, stream: "inbox")
        }
    }

    func updateRecoveryTimedOut(_ device: String) async {
        guard var mac = macs[device], mac.recoveringUpdate else { return }
        mac.recoveringUpdate = false
        macs[device] = mac
        for item in outbox.values where item.macId == device && timers["ack." + item.clientMsgId] == nil {
            markFailed(item.clientMsgId, reason: "timeout")
        }
        if !mac.online {
            closeLinks(device)
            failTransfers(for: device, with: .macOffline)
        }
        publish()
    }

    enum MacMessage {
        case ok(String, Plain, Data?)
        case duplicate, invalid
    }

    func openFromMac(topic: String, payload: Data, expected: String? = nil) -> MacMessage {
        guard let frame = try? AHEnvelope.parseFrame(payload), expected == nil || frame.sender == expected,
              var mac = macs[frame.sender], expected != nil || mac.record.direct == nil, frame.kid == mac.record.kid else { return .invalid }
        guard let opened = try? AHEnvelope.openMessage(key: mac.record.m2p, scope: .topic(topic), frame: frame) else { return .invalid }
        let plain: Plain
        var blob: Data?
        switch opened {
        case .message(let message):
            plain = message
        case .blob(let head, let bytes):
            // The bytes ride behind the header: a header that also says them is two messages in one.
            guard (head.t == AssetChunk.type || head.t == HtmlChunk.type || head.t == PreviewData.type), head.b["data"] == nil else { return .invalid }
            plain = head
            blob = bytes
        }
        guard abs(plain.ts - clock.nowMs()) <= Wire.clockSkewMs else {
            // Only a reply to the current handshake can distinguish skew from a late message.
            if let ack = try? plain.body(as: HelloAck.self) {
                markClockSkew(frame.sender, hello: ack.nonce)
            } else if let error = try? plain.body(as: ErrorBody.self), error.code == "clock_skew" {
                markClockSkew(frame.sender, hello: error.ref)
            }
            return .invalid
        }
        // Preview replay protection uses the page ID and sequence. Bulk frames must not fill the session window.
        if plain.t != PreviewData.type, !mac.dedup.insert(plain.i, now: clock.now()) { return .duplicate }
        mac.lastSeenAt = clock.now()
        macs[frame.sender] = mac
        return .ok(frame.sender, plain, blob)
    }

    func onDown(topic: String, payload: Data) async -> EventPublication {
        // The message that completes a pairing arrives with keys that are not stored yet.
        if pairingFlow?.isDirect == false, await onPairAcceptCandidate(topic: topic, payload: payload) { return .normal }
        guard case let .ok(macId, plain, blob) = openFromMac(topic: topic, payload: payload) else { return .normal }
        if plain.t != TrafficSync.type { announcePhoneTraffic() }
        if plain.t == PreviewData.type {
            receivePage(macId, plain, blob, broker: true, length: payload.count)
            return .trafficOnly
        }
        return await dispatch(macId: macId, plain: plain, blob: blob)
    }

    func dispatch(macId: String, plain: Plain, blob: Data?) async -> EventPublication {
        do {
            switch plain.t {
            case DirectOffer.type: acceptOffer(macId, offer: try plain.body(as: DirectOffer.self))
            case PreviewReady.type: readyPage(macId, id: try plain.body(as: PreviewReady.self).id)
            case PreviewEnd.type: finishPage(macId, id: try plain.body(as: PreviewEnd.self).id)
            case Wire.T.helloAck: try await onHelloAck(macId, plain.body(as: HelloAck.self))
            case Wire.T.error: await onError(macId, try plain.body(as: ErrorBody.self))
            case Wire.T.pong: break
            case Wire.T.macInfo: onMacInfo(macId, try plain.body(as: MacInfo.self))
            case Wire.T.unpaired: await onUnpaired(macId)
            case Wire.T.pushState: onPushState(macId, try plain.body(as: PushState.self))
            case InboxSnapshot.type: await onInboxSnapshot(macId, try plain.body(as: InboxSnapshot.self))
            case RequestNew.type: await onRequestNew(macId, try plain.body(as: RequestNew.self))
            case RequestFull.type: await onRequestFull(macId, try plain.body(as: RequestFull.self))
            case RequestResolved.type: await onRequestResolved(macId, try plain.body(as: RequestResolved.self))
            case NoteAckBatchAck.type: return await onNoteAckBatchAck(macId, try plain.body(as: NoteAckBatchAck.self))
            case AnswerAck.type: await onAnswerAck(macId, try plain.body(as: AnswerAck.self))
            case ConfirmAck.type: await onConfirmAck(macId, try plain.body(as: ConfirmAck.self))
            case SlotState.type: onSlotState(macId, try plain.body(as: SlotState.self))
            case AwayState.type: onAwayState(macId, try plain.body(as: AwayState.self))
            case MarksState.type: onMarksState(macId, try plain.body(as: MarksState.self))
            case SessionEditResult.type: onSessionEditResult(macId, try plain.body(as: SessionEditResult.self))
            case AgentsSnapshot.type: await onAgentsSnapshot(macId, try plain.body(as: AgentsSnapshot.self))
            case AgentsDelta.type: await onAgentsDelta(macId, try plain.body(as: AgentsDelta.self))
            case FollowState.type: onFollowState(macId, try plain.body(as: FollowState.self))
            case FollowEvent.type: onFollowEvent(macId, try plain.body(as: FollowEvent.self))
            case WatchFrame.type: await onWatchFrame(macId, try plain.body(as: WatchFrame.self))
            case WatchClosed.type: onWatchClosed(macId, try plain.body(as: WatchClosed.self))
            case InterjectAck.type: onInterjectAck(macId, try plain.body(as: InterjectAck.self))
            case InterjectState.type: return onInterjectState(macId, try plain.body(as: InterjectState.self))
            case InterjectConsumed.type: onInterjectConsumed(macId, try plain.body(as: InterjectConsumed.self))
            case TaskOptions.type: onTaskOptions(macId, try plain.body(as: TaskOptions.self))
            case TaskSkills.type: await onTaskSkills(macId, try plain.body(as: TaskSkills.self))
            case TaskTodos.type: onTaskTodos(macId, try plain.body(as: TaskTodos.self))
            case TaskStatus.type: onTaskStatus(macId, try plain.body(as: TaskStatus.self))
            case TodoProjects.type: onTodoProjects(macId, try plain.body(as: TodoProjects.self))
            case ProjectTodos.type: onTodoList(macId, try plain.body(as: ProjectTodos.self))
            case TodoAck.type: onTodoAck(macId, try plain.body(as: TodoAck.self))
            case TodoDetail.type: onTodoDetail(macId, try plain.body(as: TodoDetail.self))
            case TodoChanged.type: onTodoChanged(macId, try plain.body(as: TodoChanged.self))
            case TrafficSync.type: onTrafficSync(macId, try plain.body(as: TrafficSync.self))
            case SessionHistory.type: onSessionHistory(macId, try plain.body(as: SessionHistory.self))
            case HistoryExchange.type: onHistoryExchange(macId, try plain.body(as: HistoryExchange.self))
            case HtmlChunk.type:
                if let blob { await onHtmlChunk(macId, try plain.body(as: HtmlChunk.self), data: blob) }
            case AssetLink.type:
                let answer = try plain.body(as: AssetLink.self)
                deliverTodo(.attachmentLink(answer), key: Self.attachmentLinkKey(macId, answer.reqId), from: macId)
            case AssetChunk.type:
                await onAssetChunk(macId, try plain.body(as: AssetChunk.self), blob: blob)
                return .trafficOnly
            case AssetError.type: await onAssetError(macId, try plain.body(as: AssetError.self))
            case UploadAck.type:
                onUploadAck(macId, try plain.body(as: UploadAck.self))
                return .trafficOnly
            default: break
            }
        } catch {
            // A body that does not decode is dropped; the stream resyncs on the next snapshot.
        }
        return .normal
    }

    // MARK: outbound

    /// Seals and publishes one message to a Mac. `false` when it could not go out.
    @discardableResult
    func send<M: WireMessage>(_ body: M, to macId: String) async -> Bool {
        guard let plain = try? Plain(body, nowMs: clock.nowMs()) else { return false }
        return await send(plain, to: macId)
    }

    struct PreparedSend: Sendable {
        let macId: String
        let sessionSeq: UInt64
        let topic: String
        let bytes: Data
        enum Route: Sendable {
            case direct
            case broker(wait: TimeInterval)
        }
        let route: Route
        let allowDirect: Bool
        let directPriority: DirectPriority
        let transferKey: DirectTransferKey?
        let announce: Bool
    }

    /// Synchronously seals one message and reserves any broker slot in caller order.
    func prepareSend<M: WireMessage>(_ body: M, to macId: String) -> PreparedSend? {
        guard let plain = try? Plain(body, nowMs: clock.nowMs()) else { return nil }
        return prepareSend(plain, to: macId)
    }

    func prepareSend(_ plain: Plain, to macId: String) -> PreparedSend? {
        guard let mac = macs[macId], let user = topicUser(for: macId), isTransportReady(for: macId) else { return nil }
        let topic = Wire.topicUp(user: user, macId: macId)
        let allowDirect = isDirectMac(macId) || (plain.t != Wire.T.hello && plain.t != DirectRequest.type)
        let direct = allowDirect && directSockets[macId] != nil
        let format: WireFormat = direct || mac.takesBinary ? .binary : .json
        guard let bytes = try? plain.sealed(
            key: mac.record.p2m, scope: .topic(topic), sender: mac.record.phoneId, kid: mac.record.kid, format: format
        ), bytes.count <= Wire.maxEnvelopeBytes
        else { return nil }
        let route: PreparedSend.Route
        if direct {
            route = .direct
        } else if plain.t == DirectRequest.type {
            // A single rendezvous must not queue behind all the snapshot's request.get reservations.
            route = .broker(wait: 0)
        } else {
            route = .broker(wait: bucket.take(now: clock.now().timeIntervalSince1970))
        }
        return PreparedSend(
            macId: macId, sessionSeq: mac.sessionSeq, topic: topic, bytes: bytes, route: route,
            allowDirect: allowDirect, directPriority: plain.t == UploadChunk.type ? .bulk : .high,
            transferKey: DirectTransferKey(plain), announce: plain.t != TrafficSync.type
        )
    }

    /// A fallback result means the broker slot is ready for the caller's final ownership checks.
    func tryDirectOrWaitForBroker(_ prepared: PreparedSend, canPromote: () -> Bool = { true }) async -> DirectSendResult {
        let id = prepared.macId
        func canSendDirect() -> Bool {
            prepared.allowDirect && directSockets[id] != nil && macs[id]?.takesBinary == true
        }
        func sendDirect() async -> DirectSendResult {
            await sendDirectOrDrop(id, frame: prepared.bytes, priority: prepared.directPriority,
                                   sessionSeq: prepared.sessionSeq, transferKey: prepared.transferKey)
        }

        let wait: TimeInterval
        switch prepared.route {
        case .direct:
            let result = await sendDirect()
            guard result == .fallback else { return result }
            wait = bucket.take(now: clock.now().timeIntervalSince1970)
        case .broker(let reserved):
            if canSendDirect() {
                let result = await sendDirect()
                guard result == .fallback else { return result }
            }
            wait = reserved
        }
        if wait > 0 {
            try? await clock.sleep(seconds: wait)
            guard liveSession(id, prepared.sessionSeq) else { return .aborted }
            if canSendDirect() {
                guard canPromote() else { return .aborted }
                let result = await sendDirect()
                guard result == .fallback else { return result }
            }
        }
        await pendingDirectClose[id]?.value
        return liveSession(id, prepared.sessionSeq) ? .fallback : .aborted
    }

    func publishPrepared(_ prepared: PreparedSend, isCurrent: () -> Bool = { true }) async -> Bool {
        switch await tryDirectOrWaitForBroker(prepared, canPromote: isCurrent) {
        case .sent: return true
        case .aborted: return false
        case .fallback:
            guard isCurrent() else { return false }
            return await publishPayload(topic: prepared.topic, payload: prepared.bytes, retain: false, announce: prepared.announce)
        }
    }

    func send(_ plain: Plain, to macId: String) async -> Bool {
        guard let prepared = prepareSend(plain, to: macId) else { return false }
        return await publishPrepared(prepared)
    }

    /// Sends one chunk of an upload. A Mac that takes binary gets a blob frame: the message without its `data`, with the
    /// bytes raw behind it. Any other Mac, or a frame that cannot be built (`AHEnvelope.sealBlob`), gets the JSON message
    /// with the bytes in base64, which every Mac reads.
    func sendUploadChunk(_ uploadId: String, index: UInt64, bytes: Data, to macId: String) async -> Bool {
        if let mac = macs[macId], mac.takesBinary, let user = topicUser(for: macId), isTransportReady(for: macId),
           let head = try? Plain(blobHeader: UploadChunk(uploadId: uploadId, index: index, data: ""), nowMs: clock.nowMs()) {
            let topic = Wire.topicUp(user: user, macId: macId)
            if let frame = AHEnvelope.sealBlob(
                key: mac.record.p2m, scope: .topic(topic), sender: mac.record.phoneId, kid: mac.record.kid, head: head, bytes: bytes
            ), frame.count <= Wire.maxEnvelopeBytes {
                let route: PreparedSend.Route = directSockets[macId] != nil
                    ? .direct : .broker(wait: bucket.take(now: clock.now().timeIntervalSince1970))
                return await publishPrepared(PreparedSend(
                    macId: macId, sessionSeq: mac.sessionSeq, topic: topic, bytes: frame,
                    route: route, allowDirect: true, directPriority: .bulk, transferKey: .upload(uploadId), announce: true
                ))
            }
        }
        return await send(UploadChunk(uploadId: uploadId, index: index, data: Bytes.b64u(bytes)), to: macId)
    }

    // MARK: traffic

    static func month(_ date: Date) -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC") ?? .current
        let parts = calendar.dateComponents([.year, .month], from: date)
        return String(format: "%04d-%02d", parts.year ?? 0, parts.month ?? 0)
    }

    func count(received bytes: Int) {
        guard let settings = activeSettings else { return }
        recordTraffic(inbound: true, bytes: bytes, broker: TrafficRecord.brokerId(settings.host), month: Self.month(clock.now()), announce: false)
    }

    // MARK: state publication

    func link(of mac: MacRuntime) -> MacLink {
        if mac.record.direct != nil {
            let id = mac.record.macId
            if directSockets[id] != nil { return mac.sync == .synced ? .online : .connecting }
            return directPeerState[id] == .connecting ? .connecting : .macOffline
        }
        switch phase {
        case .idle, .connecting: return .connecting
        case .backoff, .refused: return .brokerDown
        case .connected:
            if mac.sync == .synced { return .online }
            if mac.online { return .connecting }
            // An explicit offline presence is an answer; no presence at all is one only after a grace period.
            if mac.presence != nil { return .macOffline }
            return presenceSettled ? .macOffline : .connecting
        }
    }

    func snapshot() -> EngineState {
        // A request removed for now is off every list, the count of its Mac included.
        let listed = requests.values.filter { !$0.cached.removedForNow }
        let pending = Dictionary(grouping: listed, by: { $0.cached.macId }).mapValues(\.count)
        let list = macs.values.sorted { $0.record.pairedAt < $1.record.pairedAt }.map { mac in
            MacState(
                id: mac.record.macId, name: mac.record.displayName, macName: mac.record.macName, alias: mac.record.alias,
                macIcon: mac.record.macIcon, iconOverride: mac.record.iconOverride,
                link: link(of: mac), caps: mac.caps ?? mac.record.caps, slot: mac.slot, pairedAt: mac.record.pairedAt,
                lastSeenAt: mac.lastSeenAt, pendingCount: pending[mac.record.macId] ?? 0, pushStatus: mac.pushStatus,
                away: mac.away, update: mac.recoveringUpdate ? (mac.presence?.u == "updating" ? "updating" : "recovering") : mac.presence?.u,
                directConnected: directSockets[mac.record.macId] != nil, isDirectMode: mac.record.direct != nil
            )
        }
        let inbox = listed.compactMap { runtime -> InboxItem? in
            guard let mac = macs[runtime.cached.macId] else { return nil }
            return InboxItem(
                macId: runtime.cached.macId, macName: mac.record.displayName, requestId: runtime.cached.requestId,
                summary: runtime.cached.summary, view: runtime.cached.view, receivedAt: runtime.cached.receivedAt,
                unread: runtime.cached.unread, state: runtime.state,
                submissionAction: runtime.state.submissionId.flatMap { outbox[$0]?.body["action"]?.stringValue }
            )
        }.sorted { $0.summary.createdAt > $1.summary.createdAt }
        return EngineState(
            phase: phase, foreground: foreground, macs: list, inbox: inbox,
            removedForNowIds: Set(requests.values.filter { $0.cached.removedForNow }.map(\.cached.id)), pairing: pairingState(),
            clockSkew: macs.values.contains(where: \.clockSkew),
            push: pushStatus, historyRevision: historyRevision, traffic: traffic, brokerTraffic: brokerTraffic(), trafficStorageIssue: trafficStorageIssue, brokerHost: activeSettings?.host,
            agents: agentItems(), watches: watches, taskOptions: taskOptions,
            refreshingTaskOptions: refreshingTaskOptions, taskSkills: taskSkills,
            taskTodos: taskTodos, tasks: tasks,
            marks: MarkBook(tables: macs.compactMapValues { $0.marks.isEmpty ? nil : $0.marks })
        )
    }

    func publish() {
        stateOut.yield(snapshot())
    }

    func emit(_ event: EngineEvent) {
        eventOut.yield(event)
    }
}

// MARK: - runtime types

enum SyncPhase: Equatable {
    case none
    case helloSent(nonce: String, attempt: Int)
    case acked
    case synced

    /// The Mac answered `hello`: from there on it takes what the phone sends, snapshots or not.
    var isHandshaken: Bool { self == .acked || self == .synced }
}

struct MacRuntime {
    var record: PairingRecord
    var presence: Presence?
    var recoveringUpdate = false
    var sync: SyncPhase = .none
    var clockSkew = false
    /// The latest hellos that went unanswered so far, oldest first: an ack for any of them counts.
    var helloNonces: [String] = []
    /// Rounds of hellos that went unanswered since the last ack, to pace the slow retries.
    var helloRounds = 0
    var epoch: String?
    var caps: Caps?
    var slot: SlotInfo?
    var slotRev: UInt64?
    /// The Mac's away state and its revision; both void with the session.
    var away: AwayState?
    var awayRev: UInt64?
    /// The marks the Mac put on its sessions by key, as of its last table (docs/specs/session-marks.md §4). The table is
    /// kept across sessions and across restarts (`MacMeta.marks`) as the last known copy; only its revision is void with
    /// the session, so the first table of the next session is taken whatever its number.
    var marks: [String: MarkEntry] = [:]
    var marksRev: UInt64?
    var inboxRev: UInt64?
    /// Requests whose `request.get` is in the air. A question belongs to the session it was asked in: the
    /// answer to one that was still on its way when the session ended is not coming, so `resetSession()`
    /// voids these with the rest, and the snapshot of the next session asks again.
    var fetching: Set<String> = []
    /// Requests the Mac was told, in this session, that the user has seen. Void with the session too: the
    /// Mac may not have heard what was told before, so the next session tells it again.
    var seenSent: Set<String> = []
    /// Requests whose `request.ack` was published in this session. Cleared on `resetSession()` so a new
    /// Mac handshake replays the idempotent receipt if the Mac's clean session dropped before delivery.
    var ackSent: Set<String> = []
    var sessionSeq: UInt64 = 0
    var agents: [String: AgentView] = [:]
    var agentsRev: UInt64?
    /// Agent keys the Mac says are followed.
    var follow: Set<String> = []
    var followRev: UInt64?
    var pushStatus: String?
    var dedup = DedupWindow()
    var lastSeenAt: Date?

    init(record: PairingRecord, lastSeenAt: Date? = nil) {
        self.record = record
        self.lastSeenAt = lastSeenAt
    }

    var online: Bool { presence?.o == 1 }

    /// Whether what the phone sends to this Mac may be binary (`WireFormat.binary`): the Mac said it opens binary
    /// frames in the `hello.ack` of the session that is running. Before that ack, and after the session ends (the
    /// connection broke, the Mac went offline or restarted), everything goes as JSON, which every Mac reads.
    var takesBinary: Bool { sync.isHandshaken && caps?.binary == true }

    /// Whether `nonce` answers a hello that is still waiting for its ack. Several count, not only the
    /// latest: the Mac answers every hello it receives, and when it is slow the answer to an earlier
    /// attempt is the first to arrive. Once the handshake is done, the rest are void.
    func awaitsHelloAck(nonce: String) -> Bool {
        switch sync {
        case .none, .helloSent: return helloNonces.contains(nonce)
        case .acked, .synced: return false
        }
    }

    /// The broker link or the Mac went away: everything learned in the session is void.
    mutating func resetSession() {
        presence = nil
        sync = .none
        clockSkew = false
        helloNonces = []
        helloRounds = 0
        epoch = nil
        slot = nil
        slotRev = nil
        // Preserve only the active computer mode for the read-only offline indicator.
        if let previous = away, previous.muteAll == true || previous.global != nil {
            away = AwayState(rev: previous.rev, global: previous.global, muteAll: previous.muteAll,
                             pausedSinceMs: previous.pausedSinceMs)
        } else {
            away = nil
        }
        awayRev = nil
        marksRev = nil
        inboxRev = nil
        fetching = []
        seenSent = []
        ackSent = []
        sessionSeq &+= 1
        agents = [:]
        agentsRev = nil
        followRev = nil
    }
}

struct RequestRuntime {
    var cached: CachedRequest
    var state: RequestState
    /// A definite refusal can be retried by hand. It is no longer pending delivery.
    var rejectedNote: AnswerSubmit?
}
