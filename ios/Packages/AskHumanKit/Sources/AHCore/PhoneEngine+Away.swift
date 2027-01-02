import Foundation
import AHProtocol

// Away mode commands (docs/specs/special-replies.md D31–D34, N9). Each Mac keeps its own state, so
// the phone talks to the Macs one by one; the answer is the Mac's `away.state` push, which lands in
// `MacState.away` like any change made on the Mac itself.

/// Tracks an in-flight confirmed `away.set` or `away.session.set` + `resync("away")` round trip.
struct AwayConfirmMailbox {
    var macId: String
    var messageId: String
    var epoch: String
    var baselineRev: UInt64?
    var armed = false
    var replies: [AwayState] = []
    var failure: Error?
    var waiter: CheckedContinuation<AwayState, Error>?

    mutating func deliver(_ state: AwayState) {
        guard failure == nil else { return }
        if let waiter {
            self.waiter = nil
            waiter.resume(returning: state)
        } else {
            replies.append(state)
        }
    }

    mutating func fail(_ error: Error) {
        guard failure == nil else { return }
        failure = error
        if let waiter {
            self.waiter = nil
            waiter.resume(throwing: error)
        }
    }
}

extension PhoneEngine {
    public func setAway(macId: String, on: Bool, note: String?, muteAll: Bool? = nil) async throws {
        try requireAwayMac(macId)
        if muteAll != nil && macs[macId]?.away?.muteAll == nil {
            throw BackendError.invalid(String(localized: "Update AskHuman on that device first"))
        }
        let message = AwaySet(clientMsgId: Bytes.newMsgId(), on: on, note: AwayNote.clean(note), muteAll: muteAll)
        guard await send(message, to: macId) else { throw BackendError.macOffline }
    }

    /// Sends `AwaySet` followed by `Resync(stream: "away")` so already-deployed Macs confirm persistence
    /// even when the phone is backgrounded (`fg == 0`) or the requested state is a no-op with unchanged `rev`.
    public func setAwayConfirmed(
        macId: String, on: Bool, note: String?, muteAll: Bool? = nil, timeout: TimeInterval = 8
    ) async throws -> AwayState {
        try requireAwayMac(macId)
        if muteAll != nil && macs[macId]?.away?.muteAll == nil {
            throw BackendError.invalid(String(localized: "Update AskHuman on that device first"))
        }
        let message = AwaySet(clientMsgId: Bytes.newMsgId(), on: on, note: AwayNote.clean(note), muteAll: muteAll)
        return try await sendAwayAndConfirm(message, to: macId, timeout: timeout)
    }

    public func setSessionAway(macId: String, sessionId: String, setting: AwaySessionSetting, note: String?) async throws {
        try requireAwayMac(macId)
        let message = AwaySessionSet(
            clientMsgId: Bytes.newMsgId(), sessionId: sessionId, setting: setting, note: AwayNote.clean(note)
        )
        guard await send(message, to: macId) else { throw BackendError.macOffline }
    }

    /// Sends `AwaySessionSet` followed by `Resync(stream: "away")` and waits for the authoritative `AwayState`.
    public func setSessionAwayConfirmed(
        macId: String, sessionId: String, setting: AwaySessionSetting, note: String?, timeout: TimeInterval = 8
    ) async throws -> AwayState {
        try requireAwayMac(macId)
        let message = AwaySessionSet(
            clientMsgId: Bytes.newMsgId(), sessionId: sessionId, setting: setting, note: AwayNote.clean(note)
        )
        return try await sendAwayAndConfirm(message, to: macId, timeout: timeout)
    }

    private func sendAwayAndConfirm<M: WireMessage>(
        _ message: M, to macId: String, timeout: TimeInterval
    ) async throws -> AwayState {
        guard let plain = try? Plain(message, nowMs: clock.nowMs()) else {
            throw BackendError.invalid("Could not encode away command.")
        }
        guard let epoch = macs[macId]?.epoch else { throw BackendError.macOffline }
        let token = UUID()
        let baselineRev = macs[macId]?.awayRev
        awayConfirmBoxes[token] = AwayConfirmMailbox(macId: macId, messageId: plain.i, epoch: epoch, baselineRev: baselineRev)
        defer {
            awayConfirmBoxes[token] = nil
            cancelTimer("away.confirm." + token.uuidString)
        }
        guard await send(plain, to: macId) else { throw BackendError.macOffline }
        guard macs[macId]?.epoch == epoch else { throw BackendError.macOffline }
        if let box = awayConfirmBoxes[token] {
            if let error = box.failure { throw error }
            if let reply = box.replies.first { return reply }
        }
        // Arm before dispatching Resync so an immediate loopback reply with unchanged `rev` is captured.
        awayConfirmBoxes[token]?.armed = true
        guard await send(Resync(stream: "away"), to: macId) else { throw BackendError.macOffline }
        guard macs[macId]?.epoch == epoch else { throw BackendError.macOffline }
        return try await nextAwayConfirm(token, timeout: max(0.5, timeout))
    }

    private func nextAwayConfirm(_ token: UUID, timeout: TimeInterval) async throws -> AwayState {
        if var box = awayConfirmBoxes[token] {
            if let error = box.failure { throw error }
            if !box.replies.isEmpty {
                let reply = box.replies.removeFirst()
                awayConfirmBoxes[token] = box
                return reply
            }
        }
        let timerKey = "away.confirm." + token.uuidString
        after(timerKey, timeout) { engine in await engine.failAwayConfirm(token: token, with: BackendError.timedOut) }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (cont: CheckedContinuation<AwayState, Error>) in
                if var box = awayConfirmBoxes[token] {
                    if let error = box.failure {
                        cont.resume(throwing: error)
                    } else if !box.replies.isEmpty {
                        let reply = box.replies.removeFirst()
                        awayConfirmBoxes[token] = box
                        cont.resume(returning: reply)
                    } else {
                        box.waiter = cont
                        awayConfirmBoxes[token] = box
                    }
                } else {
                    cont.resume(throwing: BackendError.cancelled)
                }
            }
        } onCancel: {
            Task { await self.failAwayConfirm(token: token, with: BackendError.cancelled) }
        }
    }

    func observeAwayConfirmation(macId: String, state: AwayState) {
        let currentEpoch = macs[macId]?.epoch
        for (id, box) in awayConfirmBoxes where box.macId == macId && box.epoch == currentEpoch {
            if box.armed || box.baselineRev == nil || state.rev > (box.baselineRev ?? 0) {
                awayConfirmBoxes[id]?.deliver(state)
            }
        }
    }

    func failAwayConfirm(token: UUID, with error: BackendError) {
        awayConfirmBoxes[token]?.fail(error)
    }

    func failAwayConfirm(macId: String, messageId: String, with error: BackendError) {
        for (id, box) in awayConfirmBoxes where box.macId == macId && box.messageId == messageId {
            awayConfirmBoxes[id]?.fail(error)
        }
    }

    func failAwayConfirms(for macId: String?, with error: BackendError) {
        for (id, box) in awayConfirmBoxes where macId == nil || box.macId == macId {
            awayConfirmBoxes[id]?.fail(error)
        }
    }
}

extension PhoneEngine {
    /// The Mac answers and has away mode: an older Mac would take the message for noise and the user would think it was on.
    private func requireAwayMac(_ macId: String) throws {
        guard let mac = macs[macId], mac.sync == .synced else { throw BackendError.macOffline }
        guard (mac.caps ?? mac.record.caps).away else { throw BackendError.invalid(String(localized: "That device has no away mode.")) }
    }
}

/// The note a user types for the Agents: trimmed, and blank means none.
public enum AwayNote {
    /// The Mac keeps at most this many characters (the engine's `NOTE_MAX_CHARS`).
    public static let maxCharacters = 500

    /// The Mac counts Unicode scalars. Keep a composed character whole at the boundary.
    public static func limited(_ text: String) -> String {
        var remaining = maxCharacters
        return String(text.prefix { character in
            remaining -= character.unicodeScalars.count
            return remaining >= 0
        })
    }

    public static func clean(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let note = limited(raw.trimmingCharacters(in: .whitespacesAndNewlines))
        return note.isEmpty ? nil : note
    }
}
