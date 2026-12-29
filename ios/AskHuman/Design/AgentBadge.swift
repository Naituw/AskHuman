import SwiftUI
import UIKit
import AHProtocol

/// The mark of an Agent on a rounded tile in its brand color; non-Agent / unknown kinds use AskHuman's porcelain
/// question-bubble tile so the static badge matches the arrival animation across desktop and iOS.
struct AgentBadge: View {
    let agent: AgentRef
    var size: CGFloat = 36
    /// Say the Agent's name to VoiceOver. Beside a text that already names the Agent the badge stays
    /// silent; where a session's title took the name's place, the badge is the only one left to tell.
    var spoken = false
    /// The mark on the session this badge stands for (docs/specs/session-marks.md): a chip over its bottom right corner.
    var mark: MarkView?
    /// The colour behind the badge, which the ring round the chip takes.
    var cutout: Color = Color(.systemBackground)

    var body: some View {
        let style = AgentStyle(kind: agent.kind)
        ZStack {
            RoundedRectangle(cornerRadius: size * 0.3, style: .continuous)
                .fill(style.tile)
            // A hairline keeps the dark tiles apart from a dark background, and a white one from a light one.
            RoundedRectangle(cornerRadius: size * 0.3, style: .continuous)
                .strokeBorder(style.hairline, lineWidth: max(0.5, size / 72))
            mark(style)
        }
        .frame(width: size, height: size)
        .overlay(alignment: .bottomTrailing) {
            if let mark { SessionMarkChip(mark: mark, avatar: size, cutout: cutout) }
        }
        .accessibilityHidden(!spoken)
        .accessibilityLabel(spoken ? agent.label : "")
    }

    @ViewBuilder
    private func mark(_ style: AgentStyle) -> some View {
        if let logo = style.logo {
            Image(logo)
                .resizable()
                .renderingMode(style.tintsLogo ? .template : .original)
                .scaledToFit()
                .foregroundStyle(style.markPaint)
                .frame(width: size * style.markScale, height: size * style.markScale)
        } else {
            // AskHuman's signature blue question-mark speech bubble (Lucide MessageCircleQuestionMark).
            ZStack {
                Image("arrival-body")
                    .resizable()
                    .renderingMode(.template)
                    .scaledToFit()
                    .foregroundStyle(AgentStyle.askHumanBlue)
                Image("arrival-hole")
                    .resizable()
                    .renderingMode(.template)
                    .scaledToFit()
                    .foregroundStyle(Color(red: 248 / 255, green: 251 / 255, blue: 1))
            }
            .frame(width: size * style.markScale, height: size * style.markScale)
        }
    }
}

/// Compact overlapping stack of mini Agent badges for folded tree disclosure rows.
/// Carves each 1.5pt cutout ring via `destinationOut` inside a compositing group so the ring
/// reveals the true surface behind it across light cards, dark cards, and translucent sidebar glass.
struct AgentBadgeStack: View {
    let kinds: [String]
    var size: CGFloat = 18
    var overlap: CGFloat = 4
    var cutout: CGFloat = 1.5

    var body: some View {
        let step = size - overlap
        let corner = size * 0.3
        let totalWidth = kinds.isEmpty ? 0 : size + CGFloat(kinds.count - 1) * step
        ZStack(alignment: .leading) {
            ForEach(Array(kinds.enumerated().reversed()), id: \.offset) { index, kind in
                let x = CGFloat(index) * step
                if index < kinds.count - 1 {
                    RoundedRectangle(cornerRadius: corner + cutout, style: .continuous)
                        .fill(Color.black)
                        .frame(width: size + cutout * 2, height: size + cutout * 2)
                        .offset(x: x - cutout)
                        .blendMode(.destinationOut)
                }
                AgentBadge(agent: AgentRef(kind: kind, label: ""), size: size)
                    .offset(x: x)
            }
        }
        .frame(width: totalWidth, height: size, alignment: .leading)
        .compositingGroup()
        .accessibilityHidden(true)
    }
}

/// How an Agent kind looks: the logo in the asset catalog (`AgentLogos`, see `ios/Tools/agent-logos`)
/// and the tile behind it.
struct AgentStyle {
    /// Asset name of the logo; `nil` for non-Agent / unknown kinds (rendered with the AskHuman question bubble).
    let logo: String?
    let tile: AnyShapeStyle
    /// The logo is a one-color shape painted with `markPaint`; otherwise it keeps its own colors.
    let tintsLogo: Bool
    /// What a one-color logo is painted with: white on a tile in the brand's color, the brand's own
    /// gradient on Codex's white tile.
    let markPaint: AnyShapeStyle
    /// The thin outline round the tile: light on a dark tile, dark on a white one.
    let hairline: Color
    /// Width of the logo relative to the tile.
    let markScale: CGFloat

    static let knownKinds: Set<String> = ["claude", "cursor", "codex", "grok", "pi", "antigravity", "dsh"]

    static func isKnownAgent(_ kind: String) -> Bool {
        knownKinds.contains(kind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
    }

    fileprivate static let askHumanBlue = LinearGradient(
        colors: [
            Color(red: 71 / 255, green: 151 / 255, blue: 235 / 255),
            Color(red: 38 / 255, green: 133 / 255, blue: 232 / 255),
        ],
        startPoint: .topLeading, endPoint: .bottomTrailing
    )

    private static let porcelain = LinearGradient(
        stops: [
            .init(color: .white, location: 0.1),
            .init(color: Color(red: 248 / 255, green: 251 / 255, blue: 1), location: 0.47),
            .init(color: Color(red: 234 / 255, green: 241 / 255, blue: 251 / 255), location: 1),
        ],
        startPoint: .topLeading, endPoint: .bottomTrailing
    )

    /// DeepSeek's blue, lighter at the top, behind the white whale of DeepSeek Harness.
    private static let deepSeekBlue = LinearGradient(
        colors: [Color(red: 0.435, green: 0.533, blue: 1), Color(red: 0.302, green: 0.420, blue: 0.996)],
        startPoint: .top, endPoint: .bottom
    )

    private static let night = LinearGradient(
        colors: [Color(red: 0.23, green: 0.23, blue: 0.25), Color(red: 0.09, green: 0.09, blue: 0.10)],
        startPoint: .top, endPoint: .bottom
    )

    /// The cloud of the Codex app icon: violet at the top to blue at the bottom (#B1A7FF, #7A9DFF, #3941FF).
    private static let codexCloud = LinearGradient(
        stops: [
            .init(color: Color(red: 0.694, green: 0.655, blue: 1), location: 0),
            .init(color: Color(red: 0.478, green: 0.616, blue: 1), location: 0.5),
            .init(color: Color(red: 0.224, green: 0.255, blue: 1), location: 1),
        ],
        startPoint: .top, endPoint: .bottom
    )

    init(kind: String) {
        switch kind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "claude":
            self.init(logo: "agent-claude", tile: Color(red: 0.85, green: 0.47, blue: 0.34).gradient, markScale: 0.56)
        case "cursor":
            self.init(logo: "agent-cursor", tile: Self.night, markScale: 0.52)
        case "codex":
            // As its app icon: a white tile with the gradient cloud, not a blue tile with a white one.
            self.init(
                logo: "agent-codex",
                tile: Color.white,
                markPaint: AnyShapeStyle(Self.codexCloud),
                hairline: Color.black.opacity(0.10),
                markScale: 0.68
            )
        case "grok":
            self.init(logo: "agent-grok", tile: Color(red: 0.03, green: 0.03, blue: 0.03).gradient, markScale: 0.52)
        case "pi":
            self.init(logo: "agent-pi", tile: Self.night, tintsLogo: false, markScale: 0.48)
        case "dsh":
            self.init(logo: "agent-dsh", tile: Self.deepSeekBlue, markScale: 0.6)
        case "antigravity":
            // A white tile with the arch in its own colors, like Google's icon.
            self.init(
                logo: "agent-antigravity",
                tile: Color.white,
                tintsLogo: false,
                hairline: Color.black.opacity(0.10),
                markScale: 0.62
            )
        default:
            self.init(
                logo: nil,
                tile: Self.porcelain,
                tintsLogo: false,
                hairline: Color(red: 84 / 255, green: 114 / 255, blue: 150 / 255).opacity(0.24),
                markScale: 0.64
            )
        }
    }

    private init<S: ShapeStyle>(
        logo: String?,
        tile: S,
        tintsLogo: Bool = true,
        markPaint: AnyShapeStyle = AnyShapeStyle(Color.white),
        hairline: Color = Color.white.opacity(0.12),
        markScale: CGFloat
    ) {
        self.logo = logo
        self.tile = AnyShapeStyle(tile)
        self.tintsLogo = tintsLogo
        self.markPaint = markPaint
        self.hairline = hairline
        self.markScale = markScale
    }
}

/// CoreGraphics / UIKit counterpart of `AgentStyle` for the arrival decoration window.
struct AgentTileAppearance {
    let logo: String
    let tileColors: [CGColor]
    let hairlineColor: CGColor
    let tintsLogo: Bool
    let markGradientColors: [CGColor]?
    let markScale: CGFloat

    init?(kind: String) {
        switch kind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "claude":
            logo = "agent-claude"
            tileColors = [
                UIColor(red: 0.863, green: 0.518, blue: 0.396, alpha: 1).cgColor,
                UIColor(red: 0.851, green: 0.471, blue: 0.341, alpha: 1).cgColor,
            ]
            hairlineColor = UIColor.white.withAlphaComponent(0.16).cgColor
            tintsLogo = true
            markGradientColors = nil
            markScale = 0.56
        case "cursor":
            logo = "agent-cursor"
            tileColors = [
                UIColor(red: 0.23, green: 0.23, blue: 0.25, alpha: 1).cgColor,
                UIColor(red: 0.09, green: 0.09, blue: 0.10, alpha: 1).cgColor,
            ]
            hairlineColor = UIColor.white.withAlphaComponent(0.16).cgColor
            tintsLogo = true
            markGradientColors = nil
            markScale = 0.52
        case "codex":
            logo = "agent-codex"
            tileColors = [UIColor.white.cgColor, UIColor.white.cgColor]
            hairlineColor = UIColor.black.withAlphaComponent(0.12).cgColor
            tintsLogo = true
            markGradientColors = [
                UIColor(red: 0.694, green: 0.655, blue: 1, alpha: 1).cgColor,
                UIColor(red: 0.478, green: 0.616, blue: 1, alpha: 1).cgColor,
                UIColor(red: 0.224, green: 0.255, blue: 1, alpha: 1).cgColor,
            ]
            markScale = 0.68
        case "grok":
            logo = "agent-grok"
            tileColors = [
                UIColor(red: 0.11, green: 0.11, blue: 0.11, alpha: 1).cgColor,
                UIColor(red: 0.03, green: 0.03, blue: 0.03, alpha: 1).cgColor,
            ]
            hairlineColor = UIColor.white.withAlphaComponent(0.16).cgColor
            tintsLogo = true
            markGradientColors = nil
            markScale = 0.52
        case "pi":
            logo = "agent-pi"
            tileColors = [
                UIColor(red: 0.23, green: 0.23, blue: 0.25, alpha: 1).cgColor,
                UIColor(red: 0.09, green: 0.09, blue: 0.10, alpha: 1).cgColor,
            ]
            hairlineColor = UIColor.white.withAlphaComponent(0.16).cgColor
            tintsLogo = false
            markGradientColors = nil
            markScale = 0.48
        case "dsh":
            logo = "agent-dsh"
            tileColors = [
                UIColor(red: 0.435, green: 0.533, blue: 1, alpha: 1).cgColor,
                UIColor(red: 0.302, green: 0.420, blue: 0.996, alpha: 1).cgColor,
            ]
            hairlineColor = UIColor.white.withAlphaComponent(0.16).cgColor
            tintsLogo = true
            markGradientColors = nil
            markScale = 0.6
        case "antigravity":
            logo = "agent-antigravity"
            tileColors = [UIColor.white.cgColor, UIColor.white.cgColor]
            hairlineColor = UIColor.black.withAlphaComponent(0.12).cgColor
            tintsLogo = false
            markGradientColors = nil
            markScale = 0.62
        default:
            return nil
        }
    }
}
