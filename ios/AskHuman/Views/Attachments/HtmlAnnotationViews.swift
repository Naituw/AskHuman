import AHCore
import AHProtocol
import os
import SwiftUI
import UIKit
import WebKit

private let htmlAnnotatorLogger = Logger(subsystem: "com.naituw.humaninloop.ios", category: "html-annotator")

/// Explicit four-segment toolbar modes for HTML preview & attachment annotations (spec H5).
enum HtmlAnnotationTool: String, CaseIterable, Identifiable, Sendable {
    case browse
    case element
    case area
    case text

    var id: String { rawValue }

    var title: String {
        switch self {
        case .browse: return String(localized: "html.annotate.tool.browse", defaultValue: "Browse")
        case .element: return String(localized: "html.annotate.tool.element", defaultValue: "Element")
        case .area: return String(localized: "html.annotate.tool.area", defaultValue: "Area")
        case .text: return String(localized: "html.annotate.tool.text", defaultValue: "Text")
        }
    }

    var systemImage: String {
        switch self {
        case .browse: return "hand.tap"
        case .element: return "cursorarrow.rays"
        case .area: return "rectangle.dashed"
        case .text: return "text.cursor"
        }
    }
}

struct HtmlAnchorRect: Equatable {
    var left: CGFloat
    var top: CGFloat
    var width: CGFloat
    var height: CGFloat

    var midX: CGFloat { left + width / 2 }
    var midY: CGFloat { top + height / 2 }
}

/// How the reader draws a page of HTML (docs/specs/html-annotations.md H13, H14).
enum HtmlPageLook: Equatable, Sendable {
    /// The page as it was written, like a browser tab: no colour scheme and no colours of ours, so what the page leaves
    /// unset is the browser's, whatever the app's theme. An attached `.html` file and a page opened by hand.
    case paper
    /// The expanded view of an automatic preview: the page takes the app's type and colours, as it does in the message.
    /// `tokens` are the `--name: value;` declarations the message published to the page and `dark` the scheme they were
    /// read in, so the page stays as it was drawn if the system changes theme while it is open.
    case themed(tokens: String, dark: Bool)

    /// The look an expand message of the message view asks for. A message that is not a plain set of declarations
    /// leaves the page as written: the text ends up in a `<style>` of the page.
    static func asked(by fields: [String: Any]) -> HtmlPageLook {
        guard fields["preview"] as? String == "auto",
              let tokens = fields["tokens"] as? String,
              let dark = fields["dark"] as? Bool,
              isPlainDeclarations(tokens) else { return .paper }
        return .themed(tokens: tokens, dark: dark)
    }

    /// Custom properties and their values only: nothing that could close the `<style>` or open another rule.
    static func isPlainDeclarations(_ text: String) -> Bool {
        !text.isEmpty && text.utf8.count <= 16_384
            && !text.contains(where: { "<>{}\\".contains($0) }) && !text.contains("/*")
    }

    /// The scheme a themed page keeps; a page on paper follows the app's.
    var fixedDark: Bool? {
        if case .themed(_, let dark) = self { return dark }
        return nil
    }

    /// Part of what tells one loaded document from another.
    var cacheKey: String {
        switch self {
        case .paper: return "p"
        case .themed(let tokens, let dark): return "t\(dark ? "d" : "l")\(tokens.hashValue)"
        }
    }

    /// The `<meta>` the head carries for the scheme: a themed page sits in the app's scheme, a page on paper declares none.
    var schemeMeta: String {
        switch self {
        case .paper: return ""
        case .themed(_, let dark): return "<meta name=\"color-scheme\" content=\"\(dark ? "dark" : "light")\">\n"
        }
    }

    /// The theme `<style>` of the head. `vars` are the `--ah-*` variables of the app's theme, `padding` the inset of the body.
    func css(vars: String, padding: String) -> String {
        switch self {
        case .paper:
            // No colour scheme, and no text, link or background colour of our own. What the page leaves unset is the
            // browser's, whatever the app's theme; the theme is still published as variables.
            return ":root{\(vars)}" +
                ":where(html,body){font-family:-apple-system,BlinkMacSystemFont,\"SF Pro Text\",\"PingFang SC\",sans-serif;line-height:1.5;}" +
                ":where(body){margin:0;padding:\(padding);}"
        case .themed(let tokens, let dark):
            // The type, colours and link colour of the message the page came from. There is no message to show through
            // here, so the page stands on the surface its variables name; `where` leaves the page free to paint its own.
            return ":root{color-scheme:\(dark ? "dark" : "light");\(vars) \(tokens)}" +
                ":where(html){background:var(--background);}" +
                ":where(html,body){color:var(--foreground);font-family:var(--font-sans);font-size:var(--font-size-base);line-height:1.5;}" +
                ":where(body){margin:0;padding:\(padding);}" +
                ":where(a){color:var(--link);}"
        }
    }
}

enum HtmlSandboxEvent {
    case ready(viewport: HtmlViewport)
    case pickElement(label: String, selector: String, htmlSnippet: String?, bbox: HtmlRect, anchor: HtmlAnchorRect, viewport: HtmlViewport)
    case pickArea(bbox: HtmlRect, container: String?, elements: [HtmlAreaElement], totalElements: Int, anchor: HtmlAnchorRect, viewport: HtmlViewport)
    case pickText(quote: String, prefix: String?, suffix: String?, label: String, selector: String, bbox: HtmlRect, anchor: HtmlAnchorRect, viewport: HtmlViewport)
    case badgeClick(number: Int, anchor: HtmlAnchorRect)
    case hint(code: String, fallback: TextFallback?)

    struct TextFallback {
        let quote: String
        let label: String
        let selector: String
        let bbox: HtmlRect
        let anchor: HtmlAnchorRect
        let viewport: HtmlViewport
    }
}

/// Interactive HTML annotation workspace combining an offline sandboxed WKWebView, monochrome iOS 26
/// Liquid Glass dock, and host-rendered keyboard-docked Liquid Glass note card with auto-scroll avoidance.
struct HtmlAnnotationWorkspaceView: View {
    let source: String
    let target: AttachmentAnnotationTarget
    var composer: AnswerComposer? = nil
    var allowsAnnotations: Bool = false
    var readonlyEntries: [HtmlAnnotationEntry] = []
    var initialTool: HtmlAnnotationTool = .browse
    var initialSelection: Data?
    var look: HtmlPageLook = .paper

    @State private var tool: HtmlAnnotationTool
    @State private var editor: EditorState?
    @State private var hintBanner: (code: String, fallback: HtmlSandboxEvent.TextFallback?)?
    @State private var cardHeight: CGFloat = 132
    @Environment(\.findSession) private var findSession

    init(
        source: String,
        target: AttachmentAnnotationTarget,
        composer: AnswerComposer? = nil,
        allowsAnnotations: Bool = false,
        readonlyEntries: [HtmlAnnotationEntry] = [],
        initialTool: HtmlAnnotationTool = .browse,
        initialSelection: Data? = nil,
        look: HtmlPageLook = .paper
    ) {
        self.source = source
        self.target = target
        self.composer = composer
        self.allowsAnnotations = allowsAnnotations
        self.readonlyEntries = readonlyEntries
        self.initialTool = initialTool
        self.initialSelection = initialSelection
        self.look = look
        _tool = State(initialValue: allowsAnnotations ? initialTool : .browse)
    }

    private struct EditorState: Identifiable, Equatable {
        let id = UUID()
        let isNew: Bool
        let number: Int
        let payload: HtmlAnnotationKind
        let viewport: HtmlViewport?
        var note: String
        let anchor: HtmlAnchorRect

        var docRect: HtmlRect? {
            switch payload {
            case let .element(_, _, _, bbox): return bbox
            case let .area(bbox, _, _, _): return bbox
            case let .text(_, _, _, _, _, bbox): return bbox
            }
        }
    }

    private var entries: [HtmlAnnotationEntry] {
        if let composer {
            return composer.htmlAnnotations(for: target)
        }
        return readonlyEntries
    }

    private var isEditable: Bool {
        allowsAnnotations && composer != nil
    }

    private var activeNumber: Int? {
        guard let editor, !editor.isNew else { return nil }
        return editor.number
    }

    private var draftHighlight: (kind: String, bbox: HtmlRect)? {
        guard let editor, editor.isNew else { return nil }
        switch editor.payload {
        case let .element(_, _, _, bbox): return ("element", bbox)
        case let .area(bbox, _, _, _): return ("area", bbox)
        case let .text(_, _, _, _, _, bbox):
            if let bbox { return ("text", bbox) }
            return nil
        }
    }

    var body: some View {
        ZStack(alignment: .bottom) {
            AnnotatableHtmlWebView(
                source: source,
                look: look,
                enableAnnotator: isEditable || !entries.isEmpty,
                tool: isEditable ? tool : .browse,
                readonly: !isEditable,
                isEditing: editor != nil,
                initialSelection: isEditable ? initialSelection : nil,
                entries: entries,
                activeNumber: activeNumber,
                draft: draftHighlight,
                cardHeight: editor != nil ? cardHeight : 0,
                revealTarget: editor.flatMap { ed in
                    ed.docRect.map { RevealRequest(id: ed.id, docRect: $0) }
                },
                onEvent: handleEvent
            )
            .ignoresSafeArea(.container, edges: .bottom)
            // The page goes under the keyboard (the note card brings its own room), except while the search is up: the
            // bar's keyboard would otherwise cover the hits at the end of the page, which cannot be scrolled above it.
            .ignoresSafeArea(findSession?.isPresented == true ? [] : .keyboard, edges: .bottom)

            if let hint = hintBanner, isEditable {
                VStack {
                    hintBar(code: hint.code, fallback: hint.fallback)
                    Spacer()
                }
                .padding(.top, 8)
                .padding(.horizontal, 12)
                .transition(.move(edge: .top).combined(with: .opacity))
            }

            if let current = editor {
                HtmlAnnotationNoteCard(
                    number: current.number,
                    payload: current.payload,
                    initialNote: current.note,
                    readonly: !isEditable,
                    isExisting: !current.isNew,
                    onSave: { savedText in
                        saveEditor(current, text: savedText)
                    },
                    onDelete: {
                        if !current.isNew {
                            composer?.removeHtmlAnnotation(for: target, number: current.number)
                        }
                        editor = nil
                    },
                    onCancel: {
                        editor = nil
                    }
                )
                .id(current.id)
                .frame(maxWidth: 420)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { h in
                    if h > 40 { cardHeight = h }
                }
                .padding(.horizontal, 12)
                .padding(.bottom, 10)
                .transition(.move(edge: .bottom).combined(with: .opacity))
            } else if isEditable {
                HtmlAnnotationDock(tool: $tool)
                    .padding(.horizontal, 16)
                    .padding(.bottom, 12)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .interactiveDismissDisabled(isEditable && (tool == .area || editor != nil))
        .animation(.snappy(duration: 0.24), value: editor?.id)
        .animation(.snappy(duration: 0.2), value: hintBanner?.code)
    }

    @ViewBuilder
    private func hintBar(code: String, fallback: HtmlSandboxEvent.TextFallback?) -> some View {
        HStack(spacing: 8) {
            Text(
                code == "non_selectable_canvas"
                    ? String(localized: "html.annotate.hintCanvas", defaultValue: "No selectable text here. Use Element or Area.")
                    : String(localized: "html.annotate.hintButton", defaultValue: "Text drag restricted on this control.")
            )
            .font(.caption)
            .foregroundStyle(.primary)
            .lineLimit(2)
            Spacer(minLength: 4)
            if let fallback {
                Button(String(localized: "html.annotate.useLabel", defaultValue: "Annotate")) {
                    hintBanner = nil
                    editor = EditorState(
                        isNew: true,
                        number: entries.count + 1,
                        payload: .text(
                            quote: fallback.quote, prefix: nil, suffix: nil,
                            label: fallback.label, selector: fallback.selector, bbox: fallback.bbox
                        ),
                        viewport: fallback.viewport,
                        note: "",
                        anchor: fallback.anchor
                    )
                }
                .font(.caption.weight(.semibold))
                .buttonStyle(.bordered)
                .controlSize(.mini)
            }
            Button(HtmlAnnotationTool.element.title) {
                hintBanner = nil
                tool = .element
            }
            .font(.caption.weight(.semibold))
            .buttonStyle(.bordered)
            .controlSize(.mini)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }

    private func saveEditor(_ state: EditorState, text: String) {
        guard let composer else {
            editor = nil
            return
        }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if state.isNew {
            _ = composer.addHtmlAnnotation(
                for: target,
                payload: state.payload,
                viewport: state.viewport,
                note: trimmed.isEmpty ? nil : trimmed
            )
        } else {
            _ = composer.updateHtmlAnnotationNote(
                for: target,
                number: state.number,
                note: trimmed.isEmpty ? nil : trimmed
            )
        }
        editor = nil
    }

    private func handleEvent(_ event: HtmlSandboxEvent) {
        switch event {
        case .ready:
            break
        case let .pickElement(label, selector, htmlSnippet, bbox, anchor, viewport):
            guard isEditable else { return }
            hintBanner = nil
            // If this element is already annotated, reopen the existing entry for editing/deletion
            // instead of creating a duplicate entry without a Delete button.
            if let existing = entries.first(where: { entry in
                if case let .element(_, existingSelector, _, _) = entry.payload {
                    return existingSelector == selector
                }
                return false
            }) {
                editor = EditorState(
                    isNew: false,
                    number: existing.number,
                    payload: existing.payload,
                    viewport: nil,
                    note: existing.note ?? "",
                    anchor: anchor
                )
                return
            }
            guard composer?.canAddAttachmentAnnotation(for: target) == true else { return }
            editor = EditorState(
                isNew: true,
                number: entries.count + 1,
                payload: .element(label: label, selector: selector, htmlSnippet: htmlSnippet, bbox: bbox),
                viewport: viewport,
                note: "",
                anchor: anchor
            )
        case let .pickArea(bbox, container, elements, totalElements, anchor, viewport):
            guard isEditable, composer?.canAddAttachmentAnnotation(for: target) == true else { return }
            hintBanner = nil
            editor = EditorState(
                isNew: true,
                number: entries.count + 1,
                payload: .area(bbox: bbox, container: container, elements: elements, totalElements: totalElements),
                viewport: viewport,
                note: "",
                anchor: anchor
            )
        case let .pickText(quote, prefix, suffix, label, selector, bbox, anchor, viewport):
            guard isEditable, composer?.canAddAttachmentAnnotation(for: target) == true else { return }
            hintBanner = nil
            editor = EditorState(
                isNew: true,
                number: entries.count + 1,
                payload: .text(quote: quote, prefix: prefix, suffix: suffix, label: label, selector: selector, bbox: bbox),
                viewport: viewport,
                note: "",
                anchor: anchor
            )
        case let .badgeClick(number, anchor):
            guard let existing = entries.first(where: { $0.number == number }) else { return }
            hintBanner = nil
            editor = EditorState(
                isNew: false,
                number: existing.number,
                payload: existing.payload,
                viewport: nil,
                note: existing.note ?? "",
                anchor: anchor
            )
        case let .hint(code, fallback):
            hintBanner = (code, fallback)
        }
    }
}

/// Bottom floating monochrome Liquid Glass dock matching `ImageAnnotationToolbar` (spec §7.2).
private struct HtmlAnnotationDock: View {
    @Binding var tool: HtmlAnnotationTool
    @Namespace private var pillNamespace

    var body: some View {
        let bar = HStack(spacing: 2) {
            ForEach(HtmlAnnotationTool.allCases) { item in
                let isSelected = tool == item
                Button {
                    withAnimation(.snappy(duration: 0.22)) {
                        tool = item
                    }
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: item.systemImage)
                            .font(.footnote.weight(.medium))
                        Text(item.title)
                            .font(.footnote.weight(isSelected ? .semibold : .medium))
                            .lineLimit(1)
                            .fixedSize(horizontal: true, vertical: false)
                    }
                    .foregroundStyle(isSelected ? .primary : .secondary)
                    .padding(.horizontal, 11)
                    .frame(height: 34)
                    .background {
                        if isSelected {
                            Capsule()
                                .fill(Color.primary.opacity(0.16))
                                .matchedGeometryEffect(id: "html-tool-pill", in: pillNamespace)
                        }
                    }
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("html-tool-\(item.rawValue)")
            }
        }
        .padding(4)

        if #available(iOS 26.0, *) {
            bar.glassEffect(.regular.interactive(), in: .capsule)
        } else {
            bar
                .background(.ultraThinMaterial, in: Capsule())
                .overlay(Capsule().strokeBorder(.white.opacity(0.22), lineWidth: 0.75))
                .shadow(color: .black.opacity(0.16), radius: 12, y: 4)
        }
    }
}

/// Floating monochrome Liquid Glass note card docked above the keyboard so corners stay symmetrical
/// and the selected element remains clearly visible above the card via automatic scroll avoidance.
private struct HtmlAnnotationNoteCard: View {
    let number: Int
    let payload: HtmlAnnotationKind
    let readonly: Bool
    let isExisting: Bool
    let onSave: (String) -> Void
    let onDelete: () -> Void
    let onCancel: () -> Void

    @State private var text: String
    @FocusState private var focused: Bool

    init(
        number: Int,
        payload: HtmlAnnotationKind,
        initialNote: String,
        readonly: Bool,
        isExisting: Bool,
        onSave: @escaping (String) -> Void,
        onDelete: @escaping () -> Void,
        onCancel: @escaping () -> Void
    ) {
        self.number = number
        self.payload = payload
        self.readonly = readonly
        self.isExisting = isExisting
        self.onSave = onSave
        self.onDelete = onDelete
        self.onCancel = onCancel
        _text = State(initialValue: initialNote)
    }

    private var requiresNote: Bool {
        if case .text = payload { return true }
        return false
    }

    private var canSave: Bool {
        !requiresNote || !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private var titleText: String {
        switch payload {
        case let .element(label, _, _, _):
            return label
        case let .area(bbox, _, elements, totalElements):
            let areaWord = HtmlAnnotationTool.area.title
            if elements.isEmpty { return "\(areaWord) (\(bbox.w)×\(bbox.h))" }
            let names = elements.prefix(2).map(\.label).joined(separator: ", ")
            return "\(areaWord) (\(totalElements)): \(names)"
        case let .text(quote, _, _, _, _, _):
            return "“\(quote)”"
        }
    }

    private var subtitleText: String? {
        switch payload {
        case let .element(_, selector, _, _): return selector
        case let .area(_, container, _, _): return container
        case let .text(_, _, _, _, selector, _): return selector
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 8) {
                Text("\(number)")
                    .font(.caption2.weight(.bold))
                    .foregroundStyle(.white)
                    .frame(width: 22, height: 22)
                    .background(Color.purple, in: Circle())
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: titleText)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    if let subtitleText, !subtitleText.isEmpty {
                        Text(verbatim: subtitleText)
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: 4)
                if readonly {
                    Button {
                        onCancel()
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .font(.title3)
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("html-note-cancel")
                }
            }

            if readonly {
                if !text.isEmpty {
                    Text(verbatim: text)
                        .font(.subheadline)
                        .foregroundStyle(.primary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                } else {
                    Text(String(localized: "html.annotate.noNote", defaultValue: "No note (marked on page)"))
                        .font(.footnote)
                        .italic()
                        .foregroundStyle(.secondary)
                }
            } else {
                TextField(
                    requiresNote
                        ? String(localized: "Write your question or comment…")
                        : String(localized: "html.annotate.optionalPlaceholder", defaultValue: "Optional note…"),
                    text: $text,
                    axis: .vertical
                )
                .font(.subheadline)
                .lineLimit(1...4)
                .focused($focused)
                .padding(.horizontal, 11)
                .padding(.vertical, 7)
                .background(Color(.tertiarySystemFill), in: RoundedRectangle(cornerRadius: 11, style: .continuous))
                .accessibilityIdentifier("html-note-field")

                HStack(spacing: 12) {
                    if isExisting {
                        Button(String(localized: "Delete"), role: .destructive) {
                            onDelete()
                        }
                        .font(.subheadline)
                        .buttonStyle(.plain)
                        .foregroundStyle(.red)
                        .accessibilityIdentifier("html-note-delete")
                    }
                    Spacer()
                    Button(String(localized: "Cancel")) {
                        onCancel()
                    }
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .accessibilityIdentifier("html-note-cancel")
                    Button(String(localized: "Done")) {
                        onSave(text)
                    }
                    .font(.subheadline.weight(.semibold))
                    .buttonStyle(.borderedProminent)
                    .buttonBorderShape(.capsule)
                    .controlSize(.small)
                    .tint(.purple)
                    .disabled(!canSave)
                    .accessibilityIdentifier("html-note-save")
                }
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 11)
        .modifier(HtmlDockCardSurface())
        .onAppear {
            if !readonly {
                focused = true
            }
        }
    }
}

private struct HtmlDockCardSurface: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26.0, *) {
            content.glassEffect(.regular, in: .rect(cornerRadius: 22))
        } else {
            content
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 22, style: .continuous)
                        .strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.5)
                )
                .shadow(color: .black.opacity(0.20), radius: 14, y: 4)
        }
    }
}

/// Custom WKWebView that exposes an "Add annotation" item in the native iOS text-selection edit menu
/// for selectable text in Browse and Text modes.
final class AnnotatableHtmlWKWebView: WKWebView {
    var allowsTextNoteMenu = false
    var hasTextSelection = false
    var onAnnotateSelection: (() -> Void)?

    override func buildMenu(with builder: any UIMenuBuilder) {
        super.buildMenu(with: builder)
        guard builder.system == UIMenuSystem.context, allowsTextNoteMenu, hasTextSelection else { return }
        let title = String(localized: "Add annotation")
        let action = UIAction(title: title, image: UIImage(systemName: "text.bubble")) { [weak self] _ in
            self?.onAnnotateSelection?()
        }
        let menu = UIMenu(title: "", options: .displayInline, children: [action])
        builder.insertChild(menu, atStartOfMenu: .standardEdit)
    }
}

struct RevealRequest: Equatable {
    let id: UUID
    let docRect: HtmlRect
}

/// Ephemeral, opaque-origin offline `WKWebView` with optional nonce-authenticated HTML annotator bridge.
struct AnnotatableHtmlWebView: UIViewRepresentable {
    let source: String
    let look: HtmlPageLook
    let enableAnnotator: Bool
    let tool: HtmlAnnotationTool
    let readonly: Bool
    let isEditing: Bool
    let initialSelection: Data?
    let entries: [HtmlAnnotationEntry]
    let activeNumber: Int?
    let draft: (kind: String, bbox: HtmlRect)?
    let cardHeight: CGFloat
    let revealTarget: RevealRequest?
    let onEvent: (HtmlSandboxEvent) -> Void

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.openURL) private var openURL
    /// The search of the screen: the document is searched by the page's find (see `Find/`), which scrolls it itself.
    @Environment(\.findSession) private var findSession

    private static let handlerName = "ahHtmlAnnotate"
    private static let offlineCSP =
        "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; " +
        "img-src data:; font-src data:; connect-src 'none'; media-src 'none'; " +
        "object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'"

    static let annotatorScriptSource: String = {
        let url = Bundle.main.url(forResource: "annotator", withExtension: "js", subdirectory: "HtmlAnnotator")
            ?? Bundle.main.url(forResource: "annotator", withExtension: "js")
        guard let url, let text = try? String(contentsOf: url, encoding: .utf8), !text.isEmpty else {
            htmlAnnotatorLogger.error("HtmlAnnotator/annotator.js missing from app bundle")
            return ""
        }
        return text
    }()

    func makeCoordinator() -> Coordinator {
        Coordinator(openURL: openURL, onEvent: onEvent)
    }

    func makeUIView(context: Context) -> AnnotatableHtmlWKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.defaultWebpagePreferences.allowsContentJavaScript = true
        let proxy = WeakMessageProxy(target: context.coordinator)
        config.userContentController.add(proxy, name: Self.handlerName)
        let finder = WebDocumentFind(installingIn: config.userContentController)
        let view = AnnotatableHtmlWKWebView(frame: .zero, configuration: config)
        // The page is drawn the way it was written, like a browser tab, so the web view stays opaque and the browser
        // paints the page's canvas: white for a page that declares no colour scheme, the dark one in dark mode for a
        // page that declares `color-scheme: light dark`. A clear web view would show the app's own background through
        // whatever the page leaves unpainted, and any backing of ours would cover the dark canvas.
        view.allowsLinkPreview = false
        #if DEBUG
        view.isInspectable = true
        #endif
        view.navigationDelegate = context.coordinator
        view.onAnnotateSelection = { [weak coordinator = context.coordinator] in
            coordinator?.captureSelection()
        }
        context.coordinator.webView = view
        context.coordinator.initialSelection = initialSelection
        finder.attach(view)
        context.coordinator.finder = finder
        return view
    }

    func updateUIView(_ view: AnnotatableHtmlWKWebView, context: Context) {
        let coord = context.coordinator
        coord.openURL = openURL
        coord.onEvent = onEvent
        coord.finder?.join(findSession)
        let textMenuAllowed = enableAnnotator && !readonly && !isEditing && (tool == .browse || tool == .text)
        view.allowsTextNoteMenu = textMenuAllowed
        if !textMenuAllowed {
            view.hasTextSelection = false
        }
        let blockScroll = enableAnnotator && !readonly && tool == .area && !isEditing
        view.scrollView.isScrollEnabled = !blockScroll
        view.scrollView.panGestureRecognizer.isEnabled = !blockScroll
        coord.dockInset = (enableAnnotator && !readonly) ? 80 : 0
        coord.cardHeight = isEditing ? cardHeight : 0
        coord.pendingReveal = revealTarget
        coord.updateInsetsAndReveal(forceReveal: revealTarget != nil && coord.lastRevealedId != revealTarget?.id)
        if revealTarget == nil {
            coord.lastRevealedId = nil
        }

        // A themed page keeps the scheme it was published in; a page on paper follows the app's.
        let dark = look.fixedDark ?? (colorScheme == .dark)
        // The document is compared by value rather than hashed: documents run to megabytes and this runs on every update, while
        // comparing the very string that was loaded costs nothing.
        let key = "\(dark ? "d" : "l"):\(enableAnnotator ? "a" : "p"):\(look.cacheKey)"
        if coord.loadedKey != key || coord.loadedSource != source {
            coord.loadedKey = key
            coord.loadedSource = source
            coord.isReady = false
            view.hasTextSelection = false
            let nonce = UUID().uuidString
            coord.nonce = nonce
            view.loadHTMLString(
                Self.wrap(source, dark: dark, look: look, enableAnnotator: enableAnnotator, nonce: nonce),
                baseURL: nil
            )
        }
        coord.pendingTool = readonly ? .browse : tool
        coord.pendingReadonly = readonly
        coord.pendingEntries = entries
        coord.pendingActiveNumber = activeNumber
        coord.pendingDraft = draft
        coord.syncIfReady()
    }

    static func dismantleUIView(_ view: AnnotatableHtmlWKWebView, coordinator: Coordinator) {
        coordinator.stopKeyboardObservers()
        coordinator.finder?.detach(from: view.configuration.userContentController)
        coordinator.finder = nil
        view.configuration.userContentController.removeScriptMessageHandler(forName: handlerName)
        view.navigationDelegate = nil
        coordinator.webView = nil
    }

    static func wrap(_ source: String, dark: Bool, look: HtmlPageLook = .paper, enableAnnotator: Bool, nonce: String) -> String {
        let theme = dark ? "dark" : "light"
        let vars = dark
            ? "--ah-bg:#1e1e20;--ah-surface:#28282c;--ah-text:rgba(255,255,255,0.92);--ah-muted:rgba(255,255,255,0.58);--ah-border:rgba(255,255,255,0.12);--ah-accent:#0a84ff;"
            : "--ah-bg:#ffffff;--ah-surface:#f5f5f7;--ah-text:rgba(29,29,31,0.92);--ah-muted:rgba(29,29,31,0.58);--ah-border:rgba(0,0,0,0.10);--ah-accent:#007aff;"
        let bodyPadding = enableAnnotator ? "16px 16px 88px" : "16px"
        let css = look.css(vars: vars, padding: bodyPadding)
        var annotatorTag = ""
        if enableAnnotator, !annotatorScriptSource.isEmpty {
            let safeNonce = (try? String(data: JSONEncoder().encode(nonce), encoding: .utf8)) ?? "\"\""
            let boot = """
            (function(){
            "use strict";
            var N=\(safeNonce);
            var post=function(msg){try{window.webkit.messageHandlers.\(handlerName).postMessage(msg);}catch(e){}};
            window.addEventListener("error",function(e){post({type:"ah-html-log",nonce:N,message:"JS error: "+e.message+" (line "+e.lineno+")"});});
            \(annotatorScriptSource)
            var api=initAskHumanHtmlAnnotator({nonce:N,post:post,isIos:true});
            document.addEventListener("ah-cmd-"+N,function(ev){if(api&&typeof api.handleCommand==="function"){api.handleCommand(ev.detail);}});
            })();
            """
            annotatorTag = "\n<script data-ah-sandbox-annotator>\(boot)</script>"
        }
        let inject = """
        <meta charset="utf-8">
        <meta http-equiv="Content-Security-Policy" content="\(offlineCSP)">
        <meta name="referrer" content="no-referrer">
        <meta name="viewport" content="width=device-width, initial-scale=1">
        \(look.schemeMeta)<style data-ah-sandbox-theme>\(css)</style>
        <script data-ah-sandbox-theme>if(document.documentElement)document.documentElement.setAttribute("data-theme","\(theme)");</script>\(annotatorTag)
        """
        // A byte scan with the meaning of /<head\b[^>]*>/i: a regular-expression search costs ~175 ms per scan on a 10 MiB document.
        if let end = HtmlOpenTag.end(of: "head", in: source) {
            return String(source[..<end]) + "\n" + inject + "\n" + String(source[end...])
        }
        if let end = HtmlOpenTag.end(of: "html", in: source) {
            return String(source[..<end]) + "\n<head>\n" + inject + "\n</head>\n" + String(source[end...])
        }
        return "<!doctype html>\n<html data-theme=\"\(theme)\">\n<head>\n\(inject)\n</head>\n<body>\n\(source)\n</body>\n</html>"
    }

    private final class WeakMessageProxy: NSObject, WKScriptMessageHandler {
        weak var target: Coordinator?
        init(target: Coordinator) { self.target = target }
        func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
            Task { @MainActor [weak target] in
                target?.receive(message.body)
            }
        }
    }

    @MainActor
    final class Coordinator: NSObject, WKNavigationDelegate {
        var openURL: OpenURLAction
        var onEvent: (HtmlSandboxEvent) -> Void
        weak var webView: AnnotatableHtmlWKWebView?
        var finder: WebDocumentFind?
        var loadedKey: String?
        var loadedSource: String?
        var nonce: String = ""
        var isReady = false
        var initialSelection: Data?
        var pendingTool: HtmlAnnotationTool = .browse
        var pendingReadonly = false
        var pendingEntries: [HtmlAnnotationEntry] = []
        var pendingActiveNumber: Int?
        var pendingDraft: (kind: String, bbox: HtmlRect)?
        var dockInset: CGFloat = 0
        var cardHeight: CGFloat = 0
        var keyboardOverlap: CGFloat = 0
        var pendingReveal: RevealRequest?
        var lastRevealedId: UUID?
        private var keyboardObservers: [NSObjectProtocol] = []

        init(openURL: OpenURLAction, onEvent: @escaping (HtmlSandboxEvent) -> Void) {
            self.openURL = openURL
            self.onEvent = onEvent
            super.init()
            startKeyboardObservers()
        }

        private func startKeyboardObservers() {
            let center = NotificationCenter.default
            let changeObs = center.addObserver(
                forName: UIResponder.keyboardWillChangeFrameNotification,
                object: nil,
                queue: .main
            ) { [weak self] note in
                let endFrame = (note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? NSValue)?.cgRectValue
                Task { @MainActor [weak self] in
                    self?.handleKeyboardFrame(endFrame)
                }
            }
            let hideObs = center.addObserver(
                forName: UIResponder.keyboardWillHideNotification,
                object: nil,
                queue: .main
            ) { [weak self] _ in
                Task { @MainActor [weak self] in
                    self?.handleKeyboardFrame(nil)
                }
            }
            keyboardObservers = [changeObs, hideObs]
        }

        func stopKeyboardObservers() {
            for obs in keyboardObservers {
                NotificationCenter.default.removeObserver(obs)
            }
            keyboardObservers.removeAll()
        }

        private func handleKeyboardFrame(_ screenFrame: CGRect?) {
            guard let webView else { return }
            let newOverlap: CGFloat
            if let screenFrame, let window = webView.window {
                let kbInWindow = window.convert(screenFrame, from: nil)
                let webFrameInWindow = webView.convert(webView.bounds, to: window)
                newOverlap = max(0, webFrameInWindow.maxY - kbInWindow.minY)
            } else {
                newOverlap = 0
            }
            if abs(newOverlap - keyboardOverlap) > 1 {
                keyboardOverlap = newOverlap
                updateInsetsAndReveal(forceReveal: pendingReveal != nil)
            }
        }

        func updateInsetsAndReveal(forceReveal: Bool) {
            guard let webView else { return }
            let scroll = webView.scrollView
            let effectiveBottom: CGFloat = cardHeight > 0
                ? (keyboardOverlap + cardHeight + 36)
                : dockInset
            if abs(scroll.contentInset.bottom - effectiveBottom) > 0.5 {
                scroll.contentInset.bottom = effectiveBottom
                scroll.verticalScrollIndicatorInsets.bottom = effectiveBottom
                scroll.layoutIfNeeded()
            }
            guard forceReveal, isReady, let reveal = pendingReveal else { return }
            lastRevealedId = reveal.id
            let clearHeight = max(64, webView.bounds.height - keyboardOverlap - cardHeight - 28)
            scrollDocRectIntoClearArea(reveal, clearHeight: clearHeight, effectiveBottomInset: effectiveBottom, in: webView)
        }

        private func scrollDocRectIntoClearArea(
            _ reveal: RevealRequest,
            clearHeight: CGFloat,
            effectiveBottomInset: CGFloat,
            in webView: WKWebView
        ) {
            let scroll = webView.scrollView
            let topInset = scroll.adjustedContentInset.top
            let bottomInset = max(scroll.adjustedContentInset.bottom, effectiveBottomInset)
            let minOffset = -topInset
            let contentH = max(scroll.contentSize.height, CGFloat(reveal.docRect.y + reveal.docRect.h) + 24)
            let maxOffset = max(minOffset, contentH + bottomInset - scroll.bounds.height)
            let rectTop = CGFloat(reveal.docRect.y)
            let rectHeight = CGFloat(reveal.docRect.h)
            let rectBottom = rectTop + rectHeight
            let visibleTop = scroll.contentOffset.y + topInset
            let visibleBottom = visibleTop + clearHeight
            let margin: CGFloat = 14
            guard rectTop < visibleTop + margin || rectBottom > visibleBottom - margin else { return }

            let desiredTop: CGFloat
            if rectHeight <= clearHeight - margin * 2 {
                // Keep the selected element comfortably centered in the unobstructed area above the note card.
                desiredTop = rectTop - max(margin, (clearHeight - rectHeight) * 0.45)
            } else {
                desiredTop = rectTop - margin
            }
            let targetY = min(maxOffset, max(minOffset, desiredTop - topInset))
            if abs(scroll.contentOffset.y - targetY) > 1 {
                scroll.setContentOffset(CGPoint(x: scroll.contentOffset.x, y: targetY), animated: true)
            }
        }

        func captureSelection() {
            sendCommand(["type": "ah-html-capture-selection", "nonce": nonce])
        }

        func syncIfReady() {
            guard isReady else { return }
            sendCommand([
                "type": "ah-html-set-tool",
                "nonce": nonce,
                "tool": pendingReadonly ? "browse" : pendingTool.rawValue,
                "readonly": pendingReadonly,
            ])
            let serializedEntries: [[String: Any]] = pendingEntries.map { entry in
                var item: [String: Any] = [
                    "id": String(entry.number),
                    "number": entry.number,
                    "kind": entry.payload.kindName,
                ]
                switch entry.payload {
                case let .element(_, selector, _, bbox):
                    item["selector"] = selector
                    item["bbox"] = ["x": bbox.x, "y": bbox.y, "w": bbox.w, "h": bbox.h]
                case let .area(bbox, _, _, _):
                    item["bbox"] = ["x": bbox.x, "y": bbox.y, "w": bbox.w, "h": bbox.h]
                case let .text(quote, prefix, suffix, _, selector, bbox):
                    item["quote"] = quote
                    if let prefix { item["prefix"] = prefix }
                    if let suffix { item["suffix"] = suffix }
                    item["selector"] = selector
                    if let bbox { item["bbox"] = ["x": bbox.x, "y": bbox.y, "w": bbox.w, "h": bbox.h] }
                }
                return item
            }
            var syncPayload: [String: Any] = [
                "type": "ah-html-sync-annotations",
                "nonce": nonce,
                "entries": serializedEntries,
            ]
            if let active = pendingActiveNumber {
                syncPayload["activeId"] = String(active)
            }
            if let draft = pendingDraft {
                syncPayload["draft"] = [
                    "kind": draft.kind,
                    "bbox": ["x": draft.bbox.x, "y": draft.bbox.y, "w": draft.bbox.w, "h": draft.bbox.h],
                ]
            }
            sendCommand(syncPayload)
        }

        private func sendCommand(_ dict: [String: Any]) {
            guard let webView,
                  let data = try? JSONSerialization.data(withJSONObject: dict),
                  let json = String(data: data, encoding: .utf8),
                  let eventNameData = try? JSONEncoder().encode("ah-cmd-" + nonce),
                  let eventName = String(data: eventNameData, encoding: .utf8) else { return }
            webView.evaluateJavaScript("document.dispatchEvent(new CustomEvent(\(eventName), { detail: \(json) }));") { _, error in
                if let error {
                    htmlAnnotatorLogger.error("sendCommand failed: \(error.localizedDescription, privacy: .public)")
                }
            }
        }

        func receive(_ body: Any) {
            guard let dict = body as? [String: Any],
                  let msgNonce = dict["nonce"] as? String,
                  msgNonce == nonce,
                  let type = dict["type"] as? String else { return }

            switch type {
            case "ah-html-ready":
                isReady = true
                syncIfReady()
                if let data = initialSelection, !pendingReadonly, let pick = try? JSONSerialization.jsonObject(with: data) {
                    initialSelection = nil
                    sendCommand(["type": "ah-html-open-selection", "nonce": nonce, "pick": pick])
                }
                if pendingReveal != nil {
                    updateInsetsAndReveal(forceReveal: true)
                }
                onEvent(.ready(viewport: Self.parseViewport(dict["viewport"])))
            case "ah-html-selection-state":
                let hasSelection = (dict["hasSelection"] as? Bool) ?? false
                webView?.hasTextSelection = hasSelection && (webView?.allowsTextNoteMenu ?? false)
            case "ah-html-log":
                if let msg = dict["message"] as? String {
                    htmlAnnotatorLogger.error("sandbox: \(msg, privacy: .public)")
                }
            case "ah-html-pick-element":
                guard let label = dict["label"] as? String,
                      let selector = dict["selector"] as? String,
                      let bbox = Self.parseRect(dict["bbox"]),
                      let anchor = Self.parseAnchor(dict["anchorRect"]) else { return }
                let snippet = (dict["htmlSnippet"] as? String).flatMap { $0.isEmpty ? nil : $0 }
                onEvent(.pickElement(
                    label: label, selector: selector, htmlSnippet: snippet,
                    bbox: bbox, anchor: anchor, viewport: Self.parseViewport(dict["viewport"])
                ))
            case "ah-html-pick-area":
                guard let bbox = Self.parseRect(dict["bbox"]),
                      let anchor = Self.parseAnchor(dict["anchorRect"]) else { return }
                let container = (dict["container"] as? String).flatMap { $0.isEmpty ? nil : $0 }
                let rawEls = (dict["elements"] as? [[String: Any]]) ?? []
                let els = rawEls.prefix(5).compactMap { item -> HtmlAreaElement? in
                    guard let l = item["label"] as? String, let s = item["selector"] as? String else { return nil }
                    return HtmlAreaElement(label: l, selector: s)
                }
                let total = max(els.count, (dict["totalElements"] as? NSNumber)?.intValue ?? els.count)
                onEvent(.pickArea(
                    bbox: bbox, container: container, elements: els, totalElements: total,
                    anchor: anchor, viewport: Self.parseViewport(dict["viewport"])
                ))
            case "ah-html-pick-text":
                guard let quote = dict["quote"] as? String, !quote.isEmpty,
                      let label = dict["label"] as? String,
                      let selector = dict["selector"] as? String,
                      let bbox = Self.parseRect(dict["bbox"]),
                      let anchor = Self.parseAnchor(dict["anchorRect"]) else { return }
                let prefix = (dict["prefix"] as? String).flatMap { $0.isEmpty ? nil : $0 }
                let suffix = (dict["suffix"] as? String).flatMap { $0.isEmpty ? nil : $0 }
                onEvent(.pickText(
                    quote: quote, prefix: prefix, suffix: suffix, label: label,
                    selector: selector, bbox: bbox, anchor: anchor,
                    viewport: Self.parseViewport(dict["viewport"])
                ))
            case "ah-html-badge-click":
                guard let idStr = dict["id"] as? String,
                      let number = Int(idStr),
                      let anchor = Self.parseAnchor(dict["anchorRect"]) else { return }
                onEvent(.badgeClick(number: number, anchor: anchor))
            case "ah-html-hint":
                guard let code = dict["code"] as? String else { return }
                var fb: HtmlSandboxEvent.TextFallback?
                if let fp = dict["fallbackPayload"] as? [String: Any],
                   let quote = fp["quote"] as? String,
                   let label = fp["label"] as? String,
                   let selector = fp["selector"] as? String,
                   let bbox = Self.parseRect(fp["bbox"]),
                   let anchor = Self.parseAnchor(fp["anchorRect"]) {
                    fb = .init(
                        quote: quote, label: label, selector: selector,
                        bbox: bbox, anchor: anchor, viewport: Self.parseViewport(fp["viewport"])
                    )
                }
                onEvent(.hint(code: code, fallback: fb))
            default:
                break
            }
        }

        private static func parseRect(_ raw: Any?) -> HtmlRect? {
            guard let d = raw as? [String: Any],
                  let x = (d["x"] as? NSNumber)?.intValue,
                  let y = (d["y"] as? NSNumber)?.intValue,
                  let w = (d["w"] as? NSNumber)?.intValue,
                  let h = (d["h"] as? NSNumber)?.intValue,
                  w > 0, h > 0 else { return nil }
            return HtmlRect(x: x, y: y, w: w, h: h)
        }

        private static func parseAnchor(_ raw: Any?) -> HtmlAnchorRect? {
            guard let d = raw as? [String: Any],
                  let left = (d["left"] as? NSNumber)?.doubleValue,
                  let top = (d["top"] as? NSNumber)?.doubleValue,
                  let width = (d["width"] as? NSNumber)?.doubleValue,
                  let height = (d["height"] as? NSNumber)?.doubleValue else { return nil }
            return HtmlAnchorRect(left: left, top: top, width: max(1, width), height: max(1, height))
        }

        private static func parseViewport(_ raw: Any?) -> HtmlViewport {
            if let d = raw as? [String: Any],
               let w = (d["width"] as? NSNumber)?.intValue,
               let h = (d["height"] as? NSNumber)?.intValue,
               w > 0, h > 0 {
                return HtmlViewport(width: w, height: h)
            }
            return HtmlViewport(width: 390, height: 640)
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            finder?.documentDidLoad()
        }

        func webView(
            _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction
        ) async -> WKNavigationActionPolicy {
            if navigationAction.navigationType == .linkActivated,
               let url = navigationAction.request.url {
                if url.absoluteString.hasPrefix("about:blank#") {
                    return .allow
                }
                if pendingTool == .browse,
                   let scheme = url.scheme?.lowercased(),
                   ["http", "https", "mailto"].contains(scheme) {
                    openURL(url)
                }
                return .cancel
            }
            if navigationAction.navigationType == .other,
               navigationAction.targetFrame?.isMainFrame == true,
               let url = navigationAction.request.url,
               url.absoluteString == "about:blank" {
                return .allow
            }
            return .cancel
        }
    }
}
