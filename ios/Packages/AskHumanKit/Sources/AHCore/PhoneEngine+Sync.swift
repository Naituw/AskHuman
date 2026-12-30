import Foundation
import AHProtocol
import AHStore

// Handshake and stream synchronisation (plan §3.5): `hello` once the Mac is online, then the
// Mac's snapshots; deltas are applied only in order and only for the epoch the handshake named.

extension PhoneEngine {
    static let helloTimeout: TimeInterval = 5
    /// Hellos in one round: one every `helloTimeout` seconds until the Mac answers.
    static let helloAttempts = 3
    /// When a whole round went unanswered, the next one starts after the first of these delays;
    /// each further failed round waits for the next, the last one repeating. A Mac that was only
    /// busy, or a link that was only bad for a while, gets another chance without the phone
    /// pestering one that never answers.
    static let helloRetryDelays: [TimeInterval] = [30, 60, 120]
    /// How many of the latest hellos still count when their ack arrives: a slow Mac's answer to an
    /// earlier attempt completes the handshake just as well as the newest one's.
    static let helloNoncesKept = 8

    /// Sends `hello` when the connection is subscribed, the Mac is online and no handshake is
    /// running or done for the Mac's current epoch.
    func evaluateHello(_ macId: String) async {
        guard let mac = macs[macId], isTransportReady(for: macId), isDirectMac(macId) || (subscribed && mac.online) else { return }
        switch mac.sync {
        case .none:
            await sendHello(macId, attempt: 1)
        case .helloSent:
            break
        case .acked, .synced:
            // The Mac restarted: its epoch changed, so everything we hold is stale.
            if let epoch = mac.presence?.e, epoch != mac.epoch { await sendHello(macId, attempt: 1) }
        }
    }

    /// Starts the handshake over for a Mac that is online but never completed it, without waiting
    /// for the next scheduled attempt: the user pulled to refresh, or a notification showed that
    /// the phone and the Mac are out of step. Does nothing for a Mac that answered already.
    func restartHello(_ macId: String) async {
        guard let mac = macs[macId], isTransportReady(for: macId), isDirectMac(macId) || (subscribed && mac.online), !mac.sync.isHandshaken else { return }
        macs[macId]?.helloRounds = 0
        await sendHello(macId, attempt: 1)
    }

    func sendHello(_ macId: String, attempt: Int) async {
        guard var mac = macs[macId] else { return }
        if isDirectMac(macId) {
            guard wantsDirectPeer(macId), directSockets[macId] != nil else { return }
        } else {
            closeLinks(macId)
        }
        mac.sessionSeq &+= 1
        let nonce = Bytes.newMsgId()
        mac.sync = .helloSent(nonce: nonce, attempt: attempt)
        mac.helloNonces.append(nonce)
        if mac.helloNonces.count > Self.helloNoncesKept {
            mac.helloNonces.removeFirst(mac.helloNonces.count - Self.helloNoncesKept)
        }
        macs[macId] = mac
        // A slow retry that was waiting is replaced by this attempt.
        cancelTimer("hello.retry." + macId)
        // `leanAgents`: a working Agent nobody watches is shown without its live tool, step count and activity time
        // (`AppStore.showsLiveActivity`). `compression`: the list streams may arrive compressed (`AHEnvelope.open`).
        // `binary`: the phone opens binary envelopes and blob frames; the broker hello is JSON, because only its ack tells
        // whether the Mac does too (`MacRuntime.takesBinary`). `messageRefs`: the phone opens the links a message holds to
        // a todo (docs/specs/todo-collaboration.md 6.3); a Mac without it writes them out as plain words. `sessionMarks`:
        // the phone draws the marks on sessions and edits them (docs/specs/session-marks.md §4).
        let hello = Hello(
            nonce: nonce, appVer: config.appVersion, deviceName: config.deviceName,
            deviceIcon: DeviceIcon(wireValue: config.deviceIcon)?.rawValue,
            foreground: isDirectMac(macId) && !foreground ? false : nil,
            lifecycleResults: true, trafficUsage: !isDirectMac(macId),
            leanWatch: true, leanAgents: true, compression: true, binary: true, inlineSnapshot: true, inlineAssets: true,
            messageRefs: true, agentRefs: true, sessionMarks: true
        )
        if var plain = try? Plain(hello, nowMs: clock.nowMs()) {
            // The Mac references the envelope ID when it rejects hello for clock skew.
            plain.i = nonce
            await send(plain, to: macId)
        }
        guard macs[macId]?.awaitsHelloAck(nonce: nonce) == true else { return }
        after("hello." + macId, Self.helloTimeout) { engine in await engine.helloTimedOut(macId, nonce: nonce) }
    }

    func helloTimedOut(_ macId: String, nonce: String) async {
        guard let mac = macs[macId], case .helloSent(let pending, let attempt) = mac.sync, pending == nonce else { return }
        if attempt < Self.helloAttempts {
            await sendHello(macId, attempt: attempt + 1)
        } else if isDirectMac(macId), let socket = directSockets[macId] {
            onUnexpectedDirectLoss(macId, socket: socket)
        } else {
            // The Mac did not answer this round. Its presence changing or the connection being renewed
            // starts the handshake again at once; failing that, a slower round follows by itself, and
            // an answer to any hello of the earlier rounds is still accepted when it arrives.
            macs[macId]?.sync = .none
            scheduleHelloRetry(macId)
        }
        publish()
    }

    /// Plans the next round of hellos after one went unanswered.
    func scheduleHelloRetry(_ macId: String) {
        guard var mac = macs[macId] else { return }
        let delays = Self.helloRetryDelays
        let delay = delays[min(mac.helloRounds, delays.count - 1)]
        mac.helloRounds += 1
        macs[macId] = mac
        after("hello.retry." + macId, delay) { engine in await engine.evaluateHello(macId) }
    }

    func onHelloAck(_ macId: String, _ ack: HelloAck) async {
        guard var mac = macs[macId], mac.awaitsHelloAck(nonce: ack.nonce) else { return }
        cancelTimer("hello." + macId)
        cancelTimer("hello.retry." + macId)
        mac.helloNonces = []
        mac.helloRounds = 0
        mac.sync = .acked
        mac.clockSkew = false
        mac.epoch = ack.epoch
        mac.caps = ack.caps
        mac.slot = ack.slot
        mac.inboxRev = nil
        mac.slotRev = nil
        mac.away = nil
        mac.awayRev = nil
        mac.marksRev = nil
        // A Mac restart starts a new epoch; never let its initial away snapshot confirm an earlier epoch's write.
        failAwayConfirms(for: macId, with: .macOffline)
        // A Mac that says nothing of marks (an older build) has none to show: what the phone kept of its table is stale.
        let droppedMarks = !ack.caps.sessionMarks && !mac.marks.isEmpty
        if droppedMarks { mac.marks = [:] }
        // A Mac that restarted answers none of what was asked of its earlier self, and has not been told
        // what the user saw or received.
        mac.fetching = []
        mac.seenSent = []
        mac.ackSent = []
        mac.sessionSeq &+= 1
        // The next inbox snapshot replays outstanding answers to recover acks lost with the previous connection.
        for item in outbox.values where item.macId == macId && (item.kind == .answer || item.kind == .noteAckBatch) {
            cancelTimer("ack." + item.id)
        }
        mac.agents = [:]
        mac.agentsRev = nil
        mac.followRev = nil
        let previousRecord = mac.record
        if var endpoint = mac.record.direct {
            cancelTimer("peer.auth." + macId)
            remainingTargets[macId] = nil
            directBackoff[macId] = nil
            if let hosts = ack.directHosts { endpoint.hosts = hosts }
            if let port = ack.directPort, port != 0 { endpoint.port = port }
            if ack.directPort != nil || ack.directFixedHost != nil { endpoint.fixedHost = ack.directFixedHost }
            mac.record.direct = endpoint
            mac.lastSeenAt = clock.now()
        }
        mac.record.caps = ack.caps
        if !ack.macName.isEmpty { mac.record.macName = ack.macName }
        if let icon = DeviceIcon(wireValue: ack.macIcon)?.rawValue { mac.record.macIcon = icon }
        if mac.record != previousRecord { saveSessionMetadata(mac.record) }
        macs[macId] = mac
        var meta = store.meta(macId: macId)
        meta.lastEpoch = ack.epoch
        meta.lastSeenAt = clock.now()
        if droppedMarks { meta.marks = nil }
        store.saveMeta(meta, macId: macId)
        // Every session starts with the Mac getting the handle again: a message sent while the link was
        // going down, or dropped on the way, is otherwise lost for good, and nothing tells the phone.
        pushSent[macId] = nil
        // Reserve traffic flush synchronously before detaching post-hello sends so an arriving
        // inbox.snapshot does not schedule a duplicate zero-delay TrafficSync timer.
        let trafficToken: UInt64?
        if !isDirectMac(macId), ack.caps.trafficUsage {
            trafficPending.insert(macId)
            if trafficDue(macId) {
                cancelTimer("traffic." + macId)
                trafficInFlight.insert(macId)
                trafficToken = nextTrafficFlushToken(macId)
            } else {
                scheduleTraffic(macId)
                trafficToken = nil
            }
        } else {
            trafficToken = nil
        }
        // Dispatch post-hello outbound messages off the eventLoop so incoming inbox.snapshot is not
        // head-of-line blocked waiting for sequential QoS 1 PUBACKs.
        let epoch = ack.epoch
        Task { [weak self] in
            await self?.runPostHelloOutbound(macId: macId, epoch: epoch, trafficToken: trafficToken)
        }
    }

    private func runPostHelloOutbound(macId: String, epoch: String, trafficToken: UInt64?) async {
        guard macs[macId]?.epoch == epoch else {
            if let trafficToken, trafficFlushToken[macId] == trafficToken {
                trafficInFlight.remove(macId)
            }
            return
        }
        await withTaskGroup(of: Void.self) { group in
            group.addTask { [weak self] in
                await self?.sendPushHandle(to: macId)
            }
            group.addTask { [weak self] in
                await self?.reopenTodoWatch(macId)
            }
            if let trafficToken {
                group.addTask { [weak self] in
                    await self?.flushTraffic(macId, expectedToken: trafficToken)
                }
            }
        }
    }

    private func saveSessionMetadata(_ record: PairingRecord) {
        // During PairDone the previous session still receives updates, but the vault holds the new keys.
        if let flow = pairingFlow, flow.macId == record.macId, flow.writingPairDone { return }
        try? vault.savePairing(record)
    }

    func onMacInfo(_ macId: String, _ info: MacInfo) {
        guard var mac = macs[macId] else { return }
        let previous = mac.record
        if !info.macName.isEmpty { mac.record.macName = info.macName }
        if let icon = DeviceIcon(wireValue: info.macIcon)?.rawValue { mac.record.macIcon = icon }
        guard mac.record != previous else { return }
        macs[macId] = mac
        saveSessionMetadata(mac.record)
    }

    func onSlotState(_ macId: String, _ state: SlotState) {
        guard var mac = macs[macId], mac.epoch != nil else { return }
        if let last = mac.slotRev, state.rev <= last { return }
        mac.slotRev = state.rev
        mac.slot = SlotInfo(active: state.active, autoActivation: state.autoActivation)
        macs[macId] = mac
    }

    /// The Mac's away state. Revisions only grow within a session (`hello.ack` starts a new one), so an
    /// older or repeated state is dropped for cached state updates, while armed `Resync("away")`
    /// confirmation waiters still observe unchanged revisions so background and no-op writes confirm cleanly.
    func onAwayState(_ macId: String, _ state: AwayState) {
        guard var mac = macs[macId], mac.epoch != nil else { return }
        let last = mac.awayRev
        if last == nil || state.rev > last! {
            mac.awayRev = state.rev
            mac.away = state
            macs[macId] = mac
        }
        if last == nil || state.rev >= last! {
            observeAwayConfirmation(macId: macId, state: state)
        }
    }

    /// The Mac's table of marks on its sessions (docs/specs/session-marks.md §4): the whole table each time, so a mark taken
    /// off is simply missing from the next one. Revisions only grow within a session (`hello.ack` starts a new one), so an
    /// older or repeated table is dropped. The Mac sends one right after `hello.ack` even when it has no marks, which is
    /// how the phone drops a copy of a table that has since been emptied.
    func onMarksState(_ macId: String, _ state: MarksState) {
        guard var mac = macs[macId], mac.epoch != nil, mac.caps?.sessionMarks == true else { return }
        if let last = mac.marksRev, state.rev <= last { return }
        mac.marksRev = state.rev
        let table = Dictionary(state.marks.map { ($0.key, $0) }, uniquingKeysWith: { _, later in later })
        let changed = table != mac.marks
        mac.marks = table
        macs[macId] = mac
        guard changed else { return }
        var meta = store.meta(macId: macId)
        meta.marks = state.marks
        store.saveMeta(meta, macId: macId)
    }

    func onError(_ macId: String, _ error: ErrorBody) async {
        switch error.code {
        case "clock_skew":
            markClockSkew(macId, hello: error.ref)
        case "not_paired":
            // The Mac forgot this phone (it was revoked there while we were away).
            Task { await self.onUnpaired(macId) }
        case "not_found":
            // The Mac's answer to a `request.get` for a request it has no trace of (`ref` is the request
            // id): there is no full view to wait for, and what became of the request is for its inbox to say.
            if macs[macId]?.fetching.remove(error.ref) != nil { await requestResync(macId, stream: "inbox") }
        default:
            failAwayConfirm(macId: macId, messageId: error.ref, with: .rejected(error.code))
        }
    }

    func markClockSkew(_ macId: String, hello: String) {
        guard case .helloSent(let nonce, _) = macs[macId]?.sync, nonce == hello else { return }
        macs[macId]?.clockSkew = true
    }

    func requestResync(_ macId: String, stream: String) async {
        await send(Resync(stream: stream), to: macId)
    }

    /// The Mac revoked this phone, or the user removed the pairing here.
    func onUnpaired(_ macId: String) async {
        guard let mac = macs[macId] else { return }
        removeMac(macId)
        emit(.macUnpaired(macId: macId, macName: mac.record.displayName))
        publish()
    }

    /// Forgets a Mac: keys, cached requests, outbox, notes and history.
    func removeMac(_ macId: String) {
        stopDirectPeer(macId)
        closeLinks(macId)
        failTransfers(for: macId, with: .unknownMac)
        failInterjects(for: macId, with: .unknownMac)
        failTodos(for: macId, with: .unknownMac)
        failAwayConfirms(for: macId, with: .unknownMac)
        wantedTodoWatches.remove(macId)
        dropWatches(of: macId, forget: true)
        interruptTasks(of: macId, forget: true)
        taskOptions[macId] = nil
        dropTaskSkills(of: macId)
        taskTodos = taskTodos.filter { !$0.key.hasPrefix(macId + "|") }
        followRequests[macId] = nil
        cancelTimer("hello." + macId)
        cancelTimer("hello.retry." + macId)
        cancelTimer("traffic." + macId)
        trafficPending.remove(macId)
        trafficInFlight.remove(macId)
        trafficFlushToken[macId] = (trafficFlushToken[macId] ?? 0) &+ 1
        trafficSentAt[macId] = nil
        trafficAskedAt[macId] = nil
        lastRepairAt[macId] = nil
        vault.removePairing(macId: macId)
        store.forget(macId: macId)
        for key in requests.keys where requests[key]?.cached.macId == macId {
            store.removeDraft(key: key)
            requests[key] = nil
        }
        for (id, item) in outbox where item.macId == macId {
            outbox[id] = nil
            cancelTimer("ack." + id)
        }
        pushSent[macId] = nil
        macs[macId] = nil
        historyRevision += 1
        refreshPushStatus()
        updateDirectBrowser()
        reconcileBrokerConnection()
    }

    // MARK: renaming

    public func renameMac(macId: String, alias: String?) async {
        guard var mac = macs[macId] else { return }
        let trimmed = alias?.trimmingCharacters(in: .whitespacesAndNewlines)
        mac.record.alias = (trimmed?.isEmpty ?? true) ? nil : trimmed
        macs[macId] = mac
        saveSessionMetadata(mac.record)
        publish()
    }

    public func setMacIcon(macId: String, icon: String?) async {
        guard var mac = macs[macId] else { return }
        mac.record.iconOverride = DeviceIcon(wireValue: icon)?.rawValue
        macs[macId] = mac
        saveSessionMetadata(mac.record)
        publish()
    }

    public func setDeviceName(_ name: String) async {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        config.deviceName = String(trimmed.prefix(60))
    }

    public func setDeviceIcon(_ icon: String?) async {
        let normalized = DeviceIcon(wireValue: icon)?.rawValue
        guard config.deviceIcon != normalized else { return }
        config.deviceIcon = normalized
        for id in macs.keys.sorted() where isTransportReady(for: id) && macs[id]?.sync == .synced {
            await sendHello(id, attempt: 1)
        }
    }

    public func unpair(macId: String) async {
        guard macs[macId] != nil else { return }
        if macs[macId]?.sync == .synced { await send(Unpair(), to: macId) }
        removeMac(macId)
        flushTrafficLedgerToDisk()
        publish()
    }

    /// Back to the first-launch state: every pairing, the broker account and the push handle are
    /// gone (the history of answered requests stays until it is cleared).
    public func forgetAll() async {
        flushTrafficLedgerToDisk()
        pushEpoch &+= 1
        while pairingFlow?.writingPairDone == true {
            await withCheckedContinuation { pairDoneWaiters.append($0) }
        }
        if pairingFlow != nil { await cancelPairing() }
        for macId in Array(macs.keys) {
            if macs[macId]?.sync == .synced { await send(Unpair(), to: macId) }
            removeMac(macId)
        }
        vault.broker = nil
        vault.clearPushRegistrations()
        settings = nil
        pushSent = [:]
        relayPushStatuses = [:]
        refreshPushStatus()
        terminalPairing = nil
        flushTrafficLedgerToDisk()
        disconnectBroker()
        resetConnectionState()
        phase = .idle
        publish()
    }
}
