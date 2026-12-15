import SwiftUI
import UIKit
import AHCore
import AHProtocol

// What a session mark looks like (docs/specs/session-marks.md §3): the corner chip of an avatar and the label pill beside a
// title. The geometry and the colours are the desktop windows': the chip is 0.56 of the avatar, overhangs its bottom right
// corner by a quarter of itself and is cut out of whatever is behind it with a ring.

extension Color {
    /// The fill of a colour id of the vocabulary; an id this phone does not know (a newer Mac) is the neutral slate.
    init(markColorId id: String) {
        let hex = SessionMarkVocab.colorHex[id] ?? SessionMarkVocab.colorHex["slate"] ?? 0x6A7787
        self.init(red: Double((hex >> 16) & 0xFF) / 255, green: Double((hex >> 8) & 0xFF) / 255, blue: Double(hex & 0xFF) / 255)
    }
}

extension MarkView {
    var tint: Color { Color(markColorId: color) }

    /// Spoken for the chip: the label when there is one.
    var spokenLabel: String? { label.isEmpty ? nil : label }
}

/// The glyph of a mark in white on its chip: one text character, or a built-in icon.
struct MarkGlyphView: View {
    let glyph: String
    /// The side of the square the glyph sits in (the chip, or the swatch of the editor).
    let side: CGFloat

    var body: some View {
        if SessionMarkRules.isIcon(glyph) {
            // An icon this build does not carry (a newer Mac's) shows the plain dot.
            Image(Self.iconAsset(SessionMarkRules.iconName(of: glyph)))
                .renderingMode(.template)
                .resizable()
                .scaledToFit()
                .frame(width: side * 0.66, height: side * 0.66)
        } else {
            // U+FE0E asks for the text form of a character that also has an emoji form.
            Text(verbatim: glyph + "\u{FE0E}")
                .font(.system(size: side * 0.68, weight: .bold))
                .lineLimit(1)
                .minimumScaleFactor(0.5)
                .frame(width: side, height: side)
        }
    }

    static func iconAsset(_ name: String) -> String {
        "mark-" + (SessionMarkVocab.icons.contains(name) ? name : "circle")
    }
}

/// A rounded square of the mark's colour with its glyph: the chip on an avatar, and the swatch the editor previews it in.
struct MarkTile: View {
    let mark: MarkView
    let side: CGFloat

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: side * 0.3, style: .continuous)
        ZStack {
            shape.fill(LinearGradient(
                colors: [mark.tint.mixed(with: .white, by: 0.14), mark.tint], startPoint: .top, endPoint: .bottom
            ))
            shape.strokeBorder(Color.white.opacity(0.24), lineWidth: 0.5)
            MarkGlyphView(glyph: mark.glyph, side: side)
                .foregroundStyle(.white)
        }
        .frame(width: side, height: side)
        .clipShape(shape)
    }
}

/// The corner chip of a marked session: bottom right of the avatar it decorates.
struct SessionMarkChip: View {
    let mark: MarkView
    /// The side of the avatar.
    let avatar: CGFloat
    /// The colour behind the avatar, which the ring round the chip takes.
    let cutout: Color

    var body: some View {
        let side = avatar * 0.56
        MarkTile(mark: mark, side: side)
            .background {
                RoundedRectangle(cornerRadius: side * 0.3 + 1.5, style: .continuous)
                    .fill(cutout)
                    .padding(-1.5)
            }
            .offset(x: side * 0.26, y: side * 0.26)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}

/// The label of a mark, in a pill beside the title.
struct MarkLabelPill: View {
    let mark: MarkView
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        if let label = mark.spokenLabel {
            let tint = mark.tint
            // The ink is the colour pulled towards black on a light screen and towards white on a dark one, as on the Mac.
            let ink = scheme == .dark ? tint.mixed(with: .white, by: 0.48) : tint.mixed(with: .black, by: 0.24)
            let shape = RoundedRectangle(cornerRadius: 5, style: .continuous)
            Text(verbatim: label)
                .font(.caption2.weight(.semibold))
                .lineLimit(1)
                .foregroundStyle(ink)
                .padding(.horizontal, 5)
                .padding(.vertical, 1.5)
                .background(tint.opacity(scheme == .dark ? 0.22 : 0.13), in: shape)
                .overlay(shape.strokeBorder(tint.opacity(0.28), lineWidth: 0.5))
                .fixedSize()
        }
    }
}

extension Color {
    /// This colour pulled towards `other` by `amount` (0…1), in sRGB: the mix the Mac does with `color-mix`.
    func mixed(with other: Color, by amount: Double) -> Color {
        var (r1, g1, b1, a1) = (CGFloat(0), CGFloat(0), CGFloat(0), CGFloat(0))
        var (r2, g2, b2, a2) = (CGFloat(0), CGFloat(0), CGFloat(0), CGFloat(0))
        UIColor(self).getRed(&r1, green: &g1, blue: &b1, alpha: &a1)
        UIColor(other).getRed(&r2, green: &g2, blue: &b2, alpha: &a2)
        let t = CGFloat(amount)
        return Color(red: Double(r1 + (r2 - r1) * t), green: Double(g1 + (g2 - g1) * t), blue: Double(b1 + (b2 - b1) * t))
    }
}
