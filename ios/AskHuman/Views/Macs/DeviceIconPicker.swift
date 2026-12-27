import SwiftUI
import AHProtocol

/// Localized display label for a canonical `DeviceIcon`.
extension DeviceIcon {
    var localizedString: String {
        switch self {
        case .macbook: return "MacBook"
        case .macMini: return "Mac mini"
        case .macStudio: return "Mac Studio"
        case .imac: return "iMac"
        case .macPro: return "Mac Pro"
        case .pc: return "PC"
        case .server: return String(localized: "Server")
        case .cloud: return String(localized: "Cloud VM")
        case .iphone: return "iPhone"
        case .ipad: return "iPad"
        case .androidPhone: return "Android"
        case .androidTablet: return String(localized: "Android Tablet")
        }
    }
}

/// Compact native SwiftUI menu row for picking a device's hardware icon (with Detected/Default tag).
struct DeviceIconMenuRow: View {
    let title: LocalizedStringKey
    /// Current manual override (`nil` = follow `defaultIcon`).
    let selected: DeviceIcon?
    /// Hardware-detected or peer-reported default icon.
    let defaultIcon: DeviceIcon?
    /// Tag shown next to `defaultIcon` in the picker menu (e.g. `"Detected"` or `"Default"`).
    let defaultBadge: String
    let fallback: DeviceIcon
    let onSelect: (DeviceIcon?) -> Void

    private var effective: DeviceIcon {
        selected ?? defaultIcon ?? fallback
    }

    var body: some View {
        LabeledContent(title) {
            Menu {
                ForEach(DeviceIcon.allCases) { icon in
                    Button {
                        if let defaultIcon, icon == defaultIcon {
                            onSelect(nil)
                        } else {
                            onSelect(icon)
                        }
                    } label: {
                        HStack {
                            let label = icon == defaultIcon
                                ? "\(icon.localizedString) (\(defaultBadge))"
                                : icon.localizedString
                            if icon == effective {
                                Label(label, systemImage: "checkmark")
                            } else {
                                Label(label, systemImage: icon.sfSymbol)
                            }
                        }
                    }
                }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: effective.sfSymbol)
                        .imageScale(.medium)
                    Text(verbatim: effective.localizedString)
                    Image(systemName: "chevron.up.chevron.down")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            }
        }
    }
}
