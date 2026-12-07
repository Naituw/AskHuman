import SwiftUI
import AHCore

// The parts the Inbox and Agents tabs share: how they say "still updating", what they show before
// the first answer of a Mac arrived, and how a problem is told.
//
// Three rules keep these tabs calm:
//  - Nothing about loading is announced at once. A refresh that takes half a second is not worth a
//    word; the title only turns into "Updating…" when it takes longer, and fades in and out.
//  - An empty list that has not heard from its Macs yet is not empty: it shows grey stand-ins.
//  - Only a problem the user can act on gets a card in the list, and it stays neutral: the colour
//    belongs to its icon.

extension View {
    /// Raises `flag` once `condition` has held for `seconds` without a break, and lowers it as soon
    /// as it stops holding. Short episodes therefore never show.
    func raised(_ flag: Binding<Bool>, after seconds: Double, while condition: Bool) -> some View {
        task(id: condition) {
            guard condition else {
                flag.wrappedValue = false
                return
            }
            try? await Task.sleep(for: .seconds(seconds))
            if !Task.isCancelled { flag.wrappedValue = true }
        }
    }
}

extension View {
    /// Puts what a list says when it has nothing to list in its middle, aligned to the split
    /// view's shared vertical center in two-column layouts so sidebar and detail empty states
    /// stay on the same horizontal line.
    func emptyState<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        overlay { EmptyStateCenter { content() } }
    }
}

/// Centers an empty state in its real safe area, or aligns its vertical midpoint to the enclosing
/// `ListDetailColumns` safe-area center so the sidebar and detail columns do not sit at different
/// heights due to column-local bars (navigation bar, search bar, or away strip).
struct EmptyStateCenter<Content: View>: View {
    @Environment(\.emptyStateCenterY) private var targetCenterY
    @State private var localFrame: CGRect = .zero
    private let content: Content

    init(@ViewBuilder content: () -> Content) {
        self.content = content()
    }

    private var verticalOffset: CGFloat {
        guard let targetCenterY, localFrame.height > 0 else { return 0 }
        let desired = targetCenterY - localFrame.midY
        // Clamp when the local safe area is compressed (e.g. search bar plus an open keyboard)
        // so the empty state is not pushed into the top bar or behind the keyboard.
        let maxShift = max(0, (localFrame.height - 220) / 2)
        return max(-maxShift, min(maxShift, desired))
    }

    var body: some View {
        content
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .offset(y: verticalOffset)
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { localFrame = $0 }
    }
}

extension SyncStatus {
    /// The phone is working on it, as opposed to done or stuck.
    var isBusy: Bool { self == .updating || self == .reconnecting }
}

// MARK: title

/// The title of a list tab. While the phone catches up with its Macs it fades into a quiet
/// "Updating…", after a short delay and without moving anything else.
struct SyncTitle: View {
    let title: LocalizedStringKey
    @Environment(AppStore.self) private var store
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var showStatus = false

    var body: some View {
        let status = store.syncStatus
        ZStack {
            if showStatus && status.isBusy {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.small)
                    (status == .reconnecting ? Text("Connecting…") : Text("Updating…"))
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                .transition(.opacity)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("sync-status")
            } else {
                Text(title)
                    .font(.headline)
                    .transition(.opacity)
                    .accessibilityAddTraits(.isHeader)
            }
        }
        .animation(reduceMotion ? nil : .easeInOut(duration: 0.3), value: showStatus && status.isBusy)
        .raised($showStatus, after: 0.6, while: status.isBusy)
    }
}

// MARK: filter

/// The toolbar icon of a filter menu. The bar already puts it in a round button, so the plain glyph
/// is enough; while a filter narrows the list it turns into the filled, tinted one.
struct FilterIcon: View {
    let active: Bool

    var body: some View {
        if active {
            Image(systemName: "line.3.horizontal.decrease.circle.fill").foregroundStyle(Color.accentColor)
        } else {
            Image(systemName: "line.3.horizontal.decrease")
        }
    }
}

/// The first row of a filtered list: what narrows it, and the way back. An unfiltered list has no
/// such row, so the filter costs no space until it is used.
struct FilterNote: View {
    let name: String
    let clear: () -> Void

    var body: some View {
        Section {
            HStack(spacing: 10) {
                Label {
                    Text("Filtered: \(name)").font(.subheadline)
                } icon: {
                    Image(systemName: "line.3.horizontal.decrease.circle.fill").foregroundStyle(Color.accentColor)
                }
                .lineLimit(1)
                .accessibilityIdentifier("filter-note")
                Spacer(minLength: 8)
                Button("Clear", action: clear)
                    .font(.subheadline.weight(.semibold))
                    .buttonStyle(.borderless)
                    .accessibilityIdentifier("filter-clear")
            }
        }
    }
}

// MARK: notices

/// A problem the user can act on, as a list row: a neutral card whose icon carries the colour.
///
/// With `onClose` the row ends in a ✕ that closes it, for a notice that is only worth showing again once what it says
/// has changed.
struct NoticeRow: View {
    let id: String
    let text: LocalizedStringKey
    let symbol: String
    let tint: Color
    var onClose: (() -> Void)?

    var body: some View {
        HStack(spacing: 0) {
            Label {
                Text(text).font(.footnote)
            } icon: {
                Image(systemName: symbol).foregroundStyle(tint)
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("notice-" + id)
            if let onClose {
                Spacer(minLength: 4)
                // 44 pt to hit, drawn quietly; it reaches into the row's trailing inset so that the text keeps its width.
                Button(action: onClose) {
                    Image(systemName: "xmark")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .padding(.trailing, -10)
                .accessibilityLabel(Text("Close"))
                .accessibilityIdentifier("notice-" + id + "-close")
            }
        }
    }
}

// MARK: loading

/// Grey stand-ins for rows that are on their way. They breathe slowly, and hold still when the
/// user asks for less motion.
struct SkeletonRows: View {
    var count = 3

    var body: some View {
        Section {
            ForEach(0..<count, id: \.self) { index in
                SkeletonRow(seed: index)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Text("Loading…"))
                    .accessibilityHidden(index > 0)
                    .accessibilityIdentifier("loading-placeholder")
            }
        } header: {
            SkeletonBar(width: 120, height: 11)
                .breathing()
                .padding(.vertical, 2)
                .accessibilityHidden(true)
        }
    }
}

private struct SkeletonBar: View {
    let width: CGFloat?
    let height: CGFloat

    var body: some View {
        RoundedRectangle(cornerRadius: height / 2.5, style: .continuous)
            .fill(Color(.tertiarySystemFill))
            .frame(width: width, height: height)
    }
}

private struct SkeletonRow: View {
    let seed: Int

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            RoundedRectangle(cornerRadius: 11, style: .continuous)
                .fill(Color(.tertiarySystemFill))
                .frame(width: 36, height: 36)
            VStack(alignment: .leading, spacing: 7) {
                SkeletonBar(width: 90 + CGFloat(seed % 2) * 30, height: 12)
                SkeletonBar(width: nil, height: 10)
                SkeletonBar(width: 150 + CGFloat(seed % 3) * 20, height: 10)
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 6)
        .breathing()
    }
}

private struct Breathing: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        if reduceMotion {
            content
        } else {
            content.phaseAnimator([1.0, 0.45]) { view, opacity in
                view.opacity(opacity)
            } animation: { _ in
                .easeInOut(duration: 0.9)
            }
        }
    }
}

private extension View {
    /// A slow fade between full and half strength: "something is on its way".
    func breathing() -> some View { modifier(Breathing()) }
}
