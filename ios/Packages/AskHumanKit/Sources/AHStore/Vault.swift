import Foundation
import CryptoKit
import AHProtocol

/// Everything secret about this phone: its id, the broker account, the pairing keys and the push
/// handle. The notification extension reads the pairing keys through the shared keychain group.
public final class Vault: @unchecked Sendable {
    private let secrets: SecretStore
    private let lock = NSLock()
    // Cache the immutable phone id in memory to avoid synchronous Keychain IPC on every MQTT packet.
    private var cachedPhoneId: String?

    private enum Account {
        static let phone = "phone.id"
        static let broker = "broker"
        static let push = "push"
        static let urgentNotifications = "notifications.urgent"
        static let pairingPrefix = "pairing."
    }

    public init(secrets: SecretStore) { self.secrets = secrets }

    /// The phone's stable id (26 base32 characters); created on first use. It lives in the keychain, so
    /// it survives reinstalls and the pairings stay valid.
    /// Returns the persisted phone ID, or `nil` if Keychain is transiently unreadable/unwritable.
    public func stablePhoneId() -> String? {
        lock.lock(); defer { lock.unlock() }
        if let cachedPhoneId { return cachedPhoneId }
        switch secrets.getResult(Account.phone) {
        case .found(let data):
            if let id = String(data: data, encoding: .utf8), Bytes.isValidId(id) {
                cachedPhoneId = id
                return id
            }
            let id = Bytes.newId()
            guard (try? secrets.set(Data(id.utf8), for: Account.phone)) != nil else { return nil }
            cachedPhoneId = id
            return id
        case .notFound:
            let id = Bytes.newId()
            guard (try? secrets.set(Data(id.utf8), for: Account.phone)) != nil else { return nil }
            cachedPhoneId = id
            return id
        case .failed:
            return nil
        }
    }

    public func phoneId() -> String {
        stablePhoneId() ?? Bytes.newId()
    }

    // MARK: broker

    public var broker: BrokerSettings? {
        get { read(BrokerSettings.self, Account.broker) }
        set {
            // Bind a legacy handle to its original broker before changing accounts.
            if let legacy = read(PushRegistration.self, Account.push) {
                if let url = broker?.relayUrl { setPushRegistration(legacy, forRelay: url) }
                secrets.delete(Account.push)
            }
            write(newValue, Account.broker)
        }
    }

    // MARK: pairings

    public func pairings() -> [PairingRecord] {
        secrets.accounts(prefix: Account.pairingPrefix)
            .compactMap { read(PairingRecord.self, $0) }
            .sorted { $0.pairedAt < $1.pairedAt }
    }

    public func pairing(macId: String) -> PairingRecord? {
        read(PairingRecord.self, Account.pairingPrefix + macId)
    }

    public func savePairing(_ record: PairingRecord) throws {
        let data = try JSONEncoder().encode(record)
        try secrets.set(data, for: Account.pairingPrefix + record.macId)
    }

    public func removePairing(macId: String) {
        secrets.delete(Account.pairingPrefix + macId)
    }

    // MARK: push

    /// One local preference for every computer, shared with the notification extension.
    public var urgentNotifications: Bool {
        read(Bool.self, Account.urgentNotifications) ?? false
    }

    public func setUrgentNotifications(_ enabled: Bool) throws {
        try secrets.set(JSONEncoder().encode(enabled), for: Account.urgentNotifications)
    }

    private func pushAccount(_ url: String) -> String {
        Account.push + "." + SHA256.hash(data: Data(url.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    public func pushRegistration(forRelay url: String) -> PushRegistration? {
        let key = PushRegistration.normalizedRelayURL(url)
        guard !key.isEmpty else { return nil }
        if let cached = read(PushRegistration.self, pushAccount(key)) { return cached }
        guard let broker, PushRegistration.normalizedRelayURL(broker.relayUrl) == key else { return nil }
        return read(PushRegistration.self, Account.push)
    }

    public func setPushRegistration(_ registration: PushRegistration?, forRelay url: String) {
        let key = PushRegistration.normalizedRelayURL(url)
        guard !key.isEmpty else { return }
        write(registration, pushAccount(key))
        if let broker, PushRegistration.normalizedRelayURL(broker.relayUrl) == key { secrets.delete(Account.push) }
    }

    public func clearPushRegistrations() {
        secrets.delete(Account.push)
        for account in secrets.accounts(prefix: Account.push + ".") { secrets.delete(account) }
    }

    public var push: PushRegistration? {
        get {
            if let url = broker?.relayUrl, !url.isEmpty { return pushRegistration(forRelay: url) }
            return read(PushRegistration.self, Account.push)
        }
        set {
            if let url = broker?.relayUrl, !url.isEmpty { setPushRegistration(newValue, forRelay: url) }
            else { write(newValue, Account.push) }
        }
    }

    // MARK: helpers

    private func read<T: Decodable>(_ type: T.Type, _ account: String) -> T? {
        guard let data = secrets.get(account) else { return nil }
        return try? JSONDecoder().decode(type, from: data)
    }

    private func write<T: Encodable>(_ value: T?, _ account: String) {
        if let value, let data = try? JSONEncoder().encode(value) {
            try? secrets.set(data, for: account)
        } else {
            secrets.delete(account)
        }
    }
}
