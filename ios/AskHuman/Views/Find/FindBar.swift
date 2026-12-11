import SwiftUI

/// The bar of a screen's search: the words, how many hits there are and which one is current, a step to each side, and
/// "Done". It sits under the navigation bar, so that the keyboard that comes with it covers none of it.
///
/// Counting is quiet: the numbers change in place, and a search that finds nothing says so in the same place, so that
/// typing never moves anything but the digits.
struct FindBar: View {
    let session: FindSession
    @FocusState private var focused: Bool
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    /// The side of a step button: it grows with the text, up to a size that two of them still fit beside "Done".
    @ScaledMetric(relativeTo: .subheadline) private var stepSide: CGFloat = 34

    var body: some View {
        GlassGroup(spacing: 8) {
            if dynamicTypeSize.isAccessibilitySize {
                // The words in the field would be squeezed out of a single row, with the controls running off its end: the
                // controls go to a row of their own under the field.
                VStack(alignment: .leading, spacing: 8) {
                    field
                    HStack(spacing: 8) {
                        steps
                        Spacer(minLength: 0)
                        done
                    }
                }
            } else {
                HStack(spacing: 8) {
                    field
                    steps
                    done
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .classicBarBacking()
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("find-bar")
        .onAppear { focused = true }
        .onChange(of: session.focusRequest) { _, _ in focused = true }
        .onChange(of: session.isCovered) { _, covered in if covered { focused = false } }
    }

    private var queryBinding: Binding<String> {
        Binding(get: { session.query }, set: { session.setQuery($0) })
    }

    private var field: some View {
        HStack(spacing: 6) {
            Menu {
                Toggle(isOn: Binding(get: { session.caseSensitive }, set: { session.setCaseSensitive($0) })) {
                    Text("Match Case")
                }
            } label: {
                Image(systemName: session.caseSensitive ? "textformat.abc" : "magnifyingglass")
                    .foregroundStyle(session.caseSensitive ? Color.accentColor : .secondary)
                    .frame(width: 22, height: 22)
                    .contentShape(.rect)
            }
            .accessibilityLabel("Find options")
            .accessibilityIdentifier("find-options")
            TextField("Find", text: queryBinding)
                .textFieldStyle(.plain)
                .focused($focused)
                .submitLabel(.next)
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
                .onSubmit {
                    session.next()
                    focused = true
                }
                // A key without a modifier goes to the text field first: Esc has to be taken here to close the bar while it has
                // the keyboard (the screen's own shortcut takes it when the field does not).
                .onKeyPress(.escape) {
                    session.dismiss()
                    return .handled
                }
                .accessibilityIdentifier("find-field")
            counter
            if !session.query.isEmpty {
                Button {
                    session.setQuery("")
                    focused = true
                } label: {
                    Image(systemName: "xmark.circle.fill").foregroundStyle(.tertiary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear")
                .accessibilityIdentifier("find-clear")
            }
        }
        .barFieldBox(focus: $focused)
    }

    @ViewBuilder
    private var counter: some View {
        if !session.query.isEmpty {
            Group {
                if session.total == 0 {
                    Text("No results")
                } else if let position = session.position {
                    Text("\(position) / \(session.total)")
                } else {
                    Text("\(session.total) found")
                }
            }
            .font(.footnote.monospacedDigit())
            .foregroundStyle(.secondary)
            .lineLimit(1)
            .fixedSize()
            .accessibilityIdentifier("find-count")
        }
    }

    private var steps: some View {
        HStack(spacing: 2) {
            stepButton("chevron.up", label: "Previous match", id: "find-previous") { session.previous() }
            stepButton("chevron.down", label: "Next match", id: "find-next") { session.next() }
        }
    }

    private var done: some View {
        Button("Done") { session.dismiss() }
            .font(.body.weight(.semibold))
            .accessibilityIdentifier("find-done")
    }

    private func stepButton(_ symbol: String, label: LocalizedStringKey, id: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.subheadline.weight(.semibold))
                .frame(width: min(stepSide, 64), height: min(stepSide, 64))
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .disabled(session.total == 0)
        .accessibilityLabel(label)
        .accessibilityIdentifier(id)
    }
}

/// The search of a screen: the bar under the navigation bar while it is up, and the keyboard shortcuts of a find
/// (⌘F, ⌘G, ⇧⌘G, Esc). The session goes to everything below through the environment.
private struct FindableScreen: ViewModifier {
    let session: FindSession
    /// Whether there is anything on the screen to search. A screen without (a picture) still lies over the ones below it, so
    /// the keys that are not its own do not reach them.
    let enabled: Bool
    @State private var identity = UUID()

    func body(content: Content) -> some View {
        withBar(content.environment(\.findSession, enabled ? session : nil))
            .animation(.snappy(duration: 0.2), value: session.isPresented)
            .background {
                // The shortcuts are buttons nobody sees: a screen with a hardware keyboard answers to them. They act on the screen
                // that is on top, which is not always the one whose button the system picked (a viewer over its page).
                if enabled {
                    Group {
                        Button("Find") { FindScreens.top?.present() }.keyboardShortcut("f", modifiers: .command)
                        Button("Next match") { FindScreens.top?.next() }.keyboardShortcut("g", modifiers: .command)
                        Button("Previous match") { FindScreens.top?.previous() }.keyboardShortcut("g", modifiers: [.command, .shift])
                        if session.isPresented {
                            Button("Done") { FindScreens.top?.dismiss() }.keyboardShortcut(.escape, modifiers: [])
                        }
                    }
                    .opacity(0)
                    .frame(width: 0, height: 0)
                    .accessibilityHidden(true)
                }
            }
            .onAppear { FindScreens.appear(identity, session: enabled ? session : nil) }
            .onChange(of: enabled) { FindScreens.appear(identity, session: enabled ? session : nil) }
            .onDisappear { FindScreens.disappear(identity) }
    }

    /// The bar over the screen's top edge. From iOS 26 it is a `safeAreaBar`, so that what scrolls under it fades out
    /// at the edge instead of showing through the glass; before that it is an inset with the classic bar's material.
    @ViewBuilder
    private func withBar(_ content: some View) -> some View {
        if #available(iOS 26, *) {
            content
                .scrollEdgeEffectStyle(session.isPresented ? .soft : .automatic, for: .top)
                .safeAreaBar(edge: .top, spacing: 0) { slot }
        } else {
            content.safeAreaInset(edge: .top, spacing: 0) { slot }
        }
    }

    @ViewBuilder
    private var slot: some View {
        if session.isPresented {
            FindBar(session: session).transition(.move(edge: .top).combined(with: .opacity))
        }
    }
}

/// A screen that lies over the searchable ones without a search of its own: what the find keys would do to the screen under
/// it is not wanted, so they go nowhere.
private struct CoversFind: ViewModifier {
    @State private var identity = UUID()

    func body(content: Content) -> some View {
        content
            .onAppear { FindScreens.appear(identity, session: nil) }
            .onDisappear { FindScreens.disappear(identity) }
    }
}

extension View {
    /// Gives the screen a search: its bar, its shortcuts, and `session` for the participants below to join. With `enabled`
    /// off (a screen with nothing to search) there is no search, and the screen only covers the ones under it.
    func findable(_ session: FindSession, enabled: Bool = true) -> some View {
        modifier(FindableScreen(session: session, enabled: enabled))
    }

    /// Marks a screen (a sheet, a cover) that has no search and lies over screens that do.
    func coversFind() -> some View {
        modifier(CoversFind())
    }
}

/// The button that brings a screen's search up, for a toolbar.
struct FindToolbarButton: View {
    let session: FindSession

    var body: some View {
        Button { session.present() } label: {
            Label("Find", systemImage: "magnifyingglass")
        }
        .accessibilityIdentifier("find-button")
    }
}
