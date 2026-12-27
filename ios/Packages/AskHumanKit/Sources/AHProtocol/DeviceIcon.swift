import Foundation

/// Canonical hardware device icon identifiers synced across Desktop, iOS, and the daemon.
public enum DeviceIcon: String, Codable, CaseIterable, Sendable, Identifiable {
    case macbook = "macbook"
    case macMini = "mac-mini"
    case macStudio = "mac-studio"
    case imac = "imac"
    case macPro = "mac-pro"
    case pc = "pc"
    case server = "server"
    case cloud = "cloud"
    case iphone = "iphone"
    case ipad = "ipad"
    case androidPhone = "android-phone"
    case androidTablet = "android-tablet"

    public var id: String { rawValue }

    /// Forward-compatible parser: trims and lowercases wire values, returning `nil` for unknown values.
    public init?(wireValue: String?) {
        guard let trimmed = wireValue?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
              !trimmed.isEmpty,
              let icon = DeviceIcon(rawValue: trimmed)
        else { return nil }
        self = icon
    }

    public static let defaultComputer: DeviceIcon = .pc

    /// Resolves the displayed icon: local override > peer/detected icon > fallback.
    public static func effective(override: String?, reported: String?, fallback: DeviceIcon = .defaultComputer) -> DeviceIcon {
        DeviceIcon(wireValue: override) ?? DeviceIcon(wireValue: reported) ?? fallback
    }

    /// SF Symbol name for iOS / macOS rendering.
    public var sfSymbol: String {
        switch self {
        case .macbook: return "laptopcomputer"
        case .macMini: return "macmini"
        case .macStudio: return "macstudio"
        case .imac: return "desktopcomputer"
        case .macPro: return "macpro.gen3"
        case .pc: return "pc"
        case .server: return "server.rack"
        case .cloud: return "cloud"
        case .iphone: return "iphone"
        case .ipad: return "ipad"
        case .androidPhone: return "rectangle.portrait"
        case .androidTablet: return "rectangle"
        }
    }

    /// Default English hardware label.
    public var defaultLabel: String {
        switch self {
        case .macbook: return "MacBook"
        case .macMini: return "Mac mini"
        case .macStudio: return "Mac Studio"
        case .imac: return "iMac"
        case .macPro: return "Mac Pro"
        case .pc: return "PC"
        case .server: return "Server"
        case .cloud: return "Cloud VM"
        case .iphone: return "iPhone"
        case .ipad: return "iPad"
        case .androidPhone: return "Android phone"
        case .androidTablet: return "Android tablet"
        }
    }
}
