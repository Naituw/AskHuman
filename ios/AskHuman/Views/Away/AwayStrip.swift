import SwiftUI
import AHCore

// Away and pause share the same bottom strip. The tint distinguishes automatic replies
// from a pause, including on systems before Liquid Glass.

extension View {
    /// Shows the away strip at the foot of a tab's root page, above the tab bar. A page pushed over the root has no
    /// strip (the escalated question carries its own way to end away mode).
    func awayStrip() -> some View {
        safeAreaInset(edge: .bottom, spacing: 0) { AwayStrip() }
    }
}

struct AwayStrip: View {
    @Environment(AppStore.self) private var store
    @State private var managing = false
    @State private var ending = false
    @State private var problem = false

    var body: some View {
        let away = store.away
        ZStack {
            if !away.active.isEmpty {
                TimelineView(.periodic(from: .now, by: 30)) { context in
                    content(away: away, now: context.date)
                }
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .animation(.snappy, value: away.active)
        .sheet(isPresented: $managing) { AwayStartSheet() }
        .alert("Could not change question mode", isPresented: $problem) {
            Button("OK", role: .cancel) {}
        } message: {
            Text("The computer did not answer. Try again when it is online.")
        }
    }

    private func content(away: AwayOverview, now: Date) -> some View {
        let paused = !away.paused.isEmpty
        let mixed = paused && away.isGlobal
        let manage = away.singleActive?.online != true
        let title: LocalizedStringKey = mixed ? "Question mode" : paused ? "AskHuman paused" : "Away mode is on"
        let action: LocalizedStringKey = manage ? "Manage" : paused ? "Resume" : "End"
        return HStack(spacing: 12) {
            Image(systemName: mixed ? "slider.horizontal.3" : paused ? "pause.fill" : "moon.fill")
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 34, height: 34)
                .background(.white.opacity(0.22), in: Circle())
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(title)
                    .font(.subheadline.weight(.semibold))
                    .lineLimit(1)
                let detail = AwayTexts.stripDetail(away, now: now)
                if !detail.isEmpty {
                    Text(verbatim: detail)
                        .font(.caption)
                        .opacity(0.85)
                        .lineLimit(1)
                }
            }
            .foregroundStyle(.white)
            Spacer(minLength: 8)
            Button {
                if let mac = away.singleActive, mac.online { end(mac.id) } else { managing = true }
            } label: {
                Group {
                    if ending { ProgressView().tint(AwayStyle.onWhite) } else { Text(action) }
                }
                .font(.subheadline.weight(.bold))
                .foregroundStyle(paused ? AwayStyle.paused : AwayStyle.onWhite)
                .frame(minWidth: 40)
                .padding(.horizontal, 14)
                .padding(.vertical, 7)
                .background(.white, in: Capsule())
            }
            .buttonStyle(.plain)
            .disabled(ending)
            .accessibilityIdentifier("away-end")
        }
        .padding(.leading, 10)
        .padding(.trailing, 10)
        .padding(.vertical, 8)
        .modifier(AwayStripBackground(tint: paused ? AwayStyle.paused : AwayStyle.tint))
        .pageMargins()
        .padding(.bottom, 6)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("away-strip")
    }

    private func end(_ id: String) {
        ending = true
        Task {
            let failed = await store.setMode(.normal, macIds: [id])
            ending = false
            if !failed.isEmpty { problem = true }
        }
    }
}

/// The strip's body: tinted glass from iOS 26, a material under the tint before.
private struct AwayStripBackground: ViewModifier {
    let tint: Color
    func body(content: Content) -> some View {
        if #available(iOS 26, *) {
            content.glassEffect(.regular.tint(tint), in: .capsule)
        } else {
            content
                .background(tint.opacity(0.94), in: Capsule())
                .background(.ultraThinMaterial, in: Capsule())
                .shadow(color: .black.opacity(0.14), radius: 8, y: 2)
        }
    }
}
