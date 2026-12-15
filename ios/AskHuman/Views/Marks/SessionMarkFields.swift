import SwiftUI
import AHCore
import AHProtocol

/// The text fields of a mark and of its editor that can hold the keyboard.
enum MarkEditorField: Hashable {
    case title, glyph, label
}

/// The fields that make a mark: a symbol, a built-in icon, a colour, a label, the marks already in use on the Mac and a way to
/// take the mark off (`docs/specs/session-marks.md` §6.4). The editor of a session and the form of a new task (D16) share them.
/// Put it inside a `Section`: every field is a row.
struct SessionMarkFields: View {
    @Binding var draft: MarkDraft
    /// The marks in use on the Mac, most used first.
    let common: [MarkView]
    /// Whether to offer "Clear mark": the Mac holds a mark, or the draft makes one.
    let canClear: Bool
    var focus: FocusState<MarkEditorField?>.Binding

    var body: some View {
        Group {
            glyphField
            iconGrid
            colorGrid
            labelField
            if !common.isEmpty { commonMarks }
            if canClear {
                Button(role: .destructive) {
                    draft = MarkDraft(of: nil, suggested: draft.color)
                    focus.wrappedValue = nil
                } label: {
                    Label("Clear mark", systemImage: "tag.slash")
                }
                .accessibilityIdentifier("mark-editor-clear")
            }
        }
    }

    private var glyphText: Binding<String> {
        Binding(
            get: { SessionMarkRules.isIcon(draft.glyph) ? "" : draft.glyph },
            set: { draft.glyph = $0 }
        )
    }

    private var glyphField: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("Symbol")
                Spacer()
                TextField("A", text: glyphText)
                    .multilineTextAlignment(.trailing)
                    .textInputAutocapitalization(.characters)
                    .autocorrectionDisabled()
                    .focused(focus, equals: .glyph)
                    .frame(maxWidth: 120)
                    .accessibilityIdentifier("mark-editor-glyph")
            }
            if !draft.glyphIsValid {
                Text("The symbol must be one letter, digit, character or text symbol. Colour emoji are not supported; pick a built-in icon below instead.")
                    .font(.footnote)
                    .foregroundStyle(.red)
                    .accessibilityIdentifier("mark-editor-glyph-invalid")
            }
        }
    }

    private var iconGrid: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Built-in icons").font(.footnote).foregroundStyle(.secondary)
            LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 8), count: 6), spacing: 8) {
                ForEach(SessionMarkVocab.icons, id: \.self) { name in
                    let glyph = SessionMarkRules.iconGlyph(name)
                    let selected = draft.glyph == glyph
                    Button {
                        draft.glyph = glyph
                        focus.wrappedValue = nil
                    } label: {
                        Image(MarkGlyphView.iconAsset(name))
                            .renderingMode(.template)
                            .resizable()
                            .scaledToFit()
                            .padding(9)
                            .frame(maxWidth: .infinity)
                            .aspectRatio(1, contentMode: .fit)
                            .foregroundStyle(selected ? Color.white : Color.primary)
                            .background(
                                selected ? Color(markColorId: draft.color) : Color(.tertiarySystemFill),
                                in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                            )
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(Self.iconTitle(name))
                    .accessibilityAddTraits(selected ? .isSelected : [])
                    .accessibilityIdentifier("mark-icon-\(name)")
                }
            }
        }
        .padding(.vertical, 2)
    }

    private var colorGrid: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Colour").font(.footnote).foregroundStyle(.secondary)
            LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 8), count: 5), spacing: 10) {
                ForEach(SessionMarkVocab.colors, id: \.self) { id in
                    let selected = draft.color == id
                    Button {
                        draft.color = id
                        draft.colorTouched = true
                    } label: {
                        Circle()
                            .fill(Color(markColorId: id))
                            .frame(width: 34, height: 34)
                            .overlay {
                                if selected { Image(systemName: "checkmark").font(.footnote.weight(.bold)).foregroundStyle(.white) }
                            }
                            .overlay { Circle().strokeBorder(Color.primary.opacity(selected ? 0.55 : 0), lineWidth: 2).padding(-3) }
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(Self.colorTitle(id))
                    .accessibilityAddTraits(selected ? .isSelected : [])
                    .accessibilityIdentifier("mark-color-\(id)")
                }
            }
        }
        .padding(.vertical, 2)
    }

    private var labelField: some View {
        VStack(alignment: .leading, spacing: 6) {
            TextField("Label, e.g. Frontend / iOS release", text: $draft.label)
                .focused(focus, equals: .label)
                .accessibilityIdentifier("mark-editor-label")
            if !draft.labelIsValid {
                Text("The label can have up to \(SessionMarkRules.maxLabelChars) characters and no emoji.")
                    .font(.footnote)
                    .foregroundStyle(.red)
                    .accessibilityIdentifier("mark-editor-label-invalid")
            }
        }
    }

    private var commonMarks: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Common marks").font(.footnote).foregroundStyle(.secondary)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(Array(common.enumerated()), id: \.offset) { _, mark in
                        Button {
                            draft = MarkDraft(of: mark, suggested: draft.color)
                            focus.wrappedValue = nil
                        } label: {
                            HStack(spacing: 6) {
                                MarkTile(mark: mark, side: 24)
                                if !mark.label.isEmpty {
                                    Text(verbatim: mark.label).font(.footnote).lineLimit(1)
                                }
                            }
                            .padding(.horizontal, 8)
                            .padding(.vertical, 6)
                            .background(Color(.tertiarySystemFill), in: Capsule())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(Text(verbatim: mark.label.isEmpty ? mark.glyph : mark.label))
                    }
                }
            }
        }
        .padding(.vertical, 2)
    }

    static func colorTitle(_ id: String) -> String {
        switch id {
        case "red": String(localized: "Red")
        case "orange": String(localized: "Orange")
        case "gold": String(localized: "Gold")
        case "green": String(localized: "Green")
        case "teal": String(localized: "Teal")
        case "blue": String(localized: "Blue")
        case "indigo": String(localized: "Indigo")
        case "violet": String(localized: "Violet")
        case "pink": String(localized: "Pink")
        case "slate": String(localized: "Slate")
        default: id
        }
    }

    static func iconTitle(_ name: String) -> String {
        switch name {
        case "circle": String(localized: "Dot")
        case "square": String(localized: "Square")
        case "triangle": String(localized: "Triangle")
        case "diamond": String(localized: "Diamond")
        case "star": String(localized: "Star")
        case "heart": String(localized: "Heart")
        case "bolt": String(localized: "Bolt")
        case "flag": String(localized: "Flag")
        case "bookmark": String(localized: "Bookmark")
        case "bug": String(localized: "Bug")
        case "wrench": String(localized: "Wrench")
        case "code": String(localized: "Code")
        case "terminal": String(localized: "Terminal")
        case "rocket": String(localized: "Rocket")
        case "flask": String(localized: "Flask")
        case "book": String(localized: "Book")
        case "chat": String(localized: "Chat")
        case "shield": String(localized: "Shield")
        case "gear": String(localized: "Gear")
        case "globe": String(localized: "Globe")
        case "phone": String(localized: "Phone")
        case "chart": String(localized: "Chart")
        case "fire": String(localized: "Fire")
        case "moon": String(localized: "Moon")
        default: name
        }
    }
}
