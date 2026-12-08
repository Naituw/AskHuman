import SwiftUI
import AHProtocol

/// Annotation drawing mode on iOS image viewers (spec `attachment-annotations` A9).
enum ImageAnnotationTool: String, CaseIterable, Identifiable {
    case browse, box, arrow, pin

    var id: String { rawValue }

    var title: String {
        switch self {
        case .browse: return String(localized: "image.annotate.browse", defaultValue: "Browse")
        case .box: return String(localized: "image.annotate.box", defaultValue: "Box")
        case .arrow: return String(localized: "image.annotate.arrow", defaultValue: "Arrow")
        case .pin: return String(localized: "image.annotate.pin", defaultValue: "Pin")
        }
    }

    var systemImage: String {
        switch self {
        case .browse: return "hand.point.up.left"
        case .box: return "rectangle"
        case .arrow: return "arrow.up.right"
        case .pin: return "mappin"
        }
    }
}

/// Vector overlay for Box / Arrow / Pin image annotations in screen space, aligned to the
/// displayed `imageRect` of `ZoomableImage` so strokes and ①②③ badges stay crisp at any zoom.
struct ImageAnnotationOverlayView: View {
    let imageRect: CGRect
    let marks: [ImageMark]
    let tool: ImageAnnotationTool
    @Binding var selectedNumber: Int?
    let readonly: Bool
    let canAdd: Bool
    let onAdd: (ImageMarkGeometry) -> Void
    var onUpdateNote: (Int, String) -> Void = { _, _ in }
    var onDelete: (Int) -> Void = { _ in }

    @State private var draftStart: CGPoint?
    @State private var draftCurrent: CGPoint?

    private static let accent = Color(red: 175.0 / 255.0, green: 82.0 / 255.0, blue: 222.0 / 255.0)

    var body: some View {
        ZStack(alignment: .topLeading) {
            if imageRect.width > 1, imageRect.height > 1 {
                // Vector shapes layer (non-interactive so Browse pan/zoom passes through).
                Canvas { context, _ in
                    for mark in marks {
                        drawMark(mark, in: &context)
                    }
                    if let start = draftStart, let curr = draftCurrent {
                        drawDraft(from: start, to: curr, in: &context)
                    }
                }
                .allowsHitTesting(false)

                // Drawing surface sits below badges so existing ①②③ badges stay tappable in every mode.
                if !readonly && tool != .browse && canAdd {
                    Color.clear
                        .contentShape(Rectangle())
                        .gesture(
                            DragGesture(minimumDistance: 0)
                                .onChanged { value in
                                    if tool == .pin {
                                        draftStart = value.location
                                        draftCurrent = value.location
                                    } else {
                                        if draftStart == nil { draftStart = value.startLocation }
                                        draftCurrent = value.location
                                    }
                                }
                                .onEnded { value in
                                    defer {
                                        draftStart = nil
                                        draftCurrent = nil
                                    }
                                    switch tool {
                                    case .pin:
                                        let pt = normalize(value.location)
                                        onAdd(.pin(x: pt.x, y: pt.y))
                                    case .box:
                                        let a = normalize(value.startLocation)
                                        let b = normalize(value.location)
                                        let x = min(a.x, b.x)
                                        let y = min(a.y, b.y)
                                        let w = abs(b.x - a.x)
                                        let h = abs(b.y - a.y)
                                        if w > 0.008 && h > 0.008 {
                                            onAdd(.box(x: x, y: y, w: w, h: h))
                                        }
                                    case .arrow:
                                        let a = normalize(value.startLocation)
                                        let b = normalize(value.location)
                                        if hypot(b.x - a.x, b.y - a.y) > 0.01 {
                                            onAdd(.arrow(x1: a.x, y1: a.y, x2: b.x, y2: b.y))
                                        }
                                    case .browse:
                                        break
                                    }
                                }
                        )
                }

                // Interactive numbered badges anchored with native popovers (no full-screen dim scrim).
                ForEach(marks, id: \.number) { mark in
                    let pt = badgeCenter(for: mark.geometry)
                    let isSelected = selectedNumber == mark.number
                    let popoverBinding = Binding<Bool>(
                        get: { !readonly && selectedNumber == mark.number },
                        set: { presented in
                            if !presented && selectedNumber == mark.number {
                                selectedNumber = nil
                            }
                        }
                    )
                    Button {
                        selectedNumber = isSelected ? nil : mark.number
                    } label: {
                        Text("\(mark.number)")
                            .font(.system(size: 12, weight: .bold))
                            .foregroundStyle(.white)
                            .frame(width: 24, height: 24)
                            .background(Self.accent, in: Circle())
                            .overlay(
                                Circle().stroke(Color.white, lineWidth: isSelected ? 2.8 : 2)
                            )
                            .scaleEffect(isSelected ? 1.08 : 1)
                            .shadow(color: .black.opacity(0.3), radius: 2, y: 1)
                    }
                    .buttonStyle(.plain)
                    .popover(isPresented: popoverBinding) {
                        ImageMarkNotePopover(
                            mark: mark,
                            onSave: { note in
                                onUpdateNote(mark.number, note)
                                selectedNumber = nil
                            },
                            onDelete: {
                                onDelete(mark.number)
                                selectedNumber = nil
                            },
                            onCancel: {
                                selectedNumber = nil
                            }
                        )
                        .presentationCompactAdaptation(.popover)
                    }
                    .position(x: pt.x, y: pt.y)
                    .accessibilityLabel("Mark \(mark.number)")
                }
            }
        }
    }

    private func normalize(_ point: CGPoint) -> (x: Double, y: Double) {
        let nx = Double((point.x - imageRect.minX) / max(1, imageRect.width))
        let ny = Double((point.y - imageRect.minY) / max(1, imageRect.height))
        return (min(1, max(0, nx)), min(1, max(0, ny)))
    }

    private func denormalize(x: Double, y: Double) -> CGPoint {
        CGPoint(
            x: imageRect.minX + CGFloat(x) * imageRect.width,
            y: imageRect.minY + CGFloat(y) * imageRect.height
        )
    }

    private func badgeCenter(for geometry: ImageMarkGeometry) -> CGPoint {
        let r: CGFloat = 14
        switch geometry {
        case let .box(x, y, _, _):
            let p = denormalize(x: x, y: y)
            let cx = p.x < imageRect.minX + r ? min(imageRect.maxX - r, p.x + r) : p.x
            let cy = p.y < imageRect.minY + r ? min(imageRect.maxY - r, p.y + r) : p.y
            return CGPoint(x: cx, y: cy)
        case let .arrow(x1, y1, _, _):
            return denormalize(x: x1, y: y1)
        case let .pin(x, y):
            let p = denormalize(x: x, y: y)
            return CGPoint(x: p.x, y: max(imageRect.minY + r, p.y - 20))
        }
    }

    private func drawMark(_ mark: ImageMark, in context: inout GraphicsContext) {
        switch mark.geometry {
        case let .box(x, y, w, h):
            let origin = denormalize(x: x, y: y)
            let rect = CGRect(
                x: origin.x, y: origin.y,
                width: CGFloat(w) * imageRect.width,
                height: CGFloat(h) * imageRect.height
            )
            let path = RoundedRectangle(cornerRadius: 6, style: .continuous).path(in: rect)
            context.stroke(path, with: .color(.white.opacity(0.92)), style: StrokeStyle(lineWidth: 5.5))
            context.stroke(path, with: .color(Self.accent), style: StrokeStyle(lineWidth: 2.5))
        case let .arrow(x1, y1, x2, y2):
            let p1 = denormalize(x: x1, y: y1)
            let p2 = denormalize(x: x2, y: y2)
            drawArrow(from: p1, to: p2, in: &context)
        case let .pin(x, y):
            let tip = denormalize(x: x, y: y)
            let center = badgeCenter(for: mark.geometry)
            var tri = Path()
            tri.move(to: tip)
            tri.addLine(to: CGPoint(x: center.x - 6, y: center.y + 8))
            tri.addLine(to: CGPoint(x: center.x + 6, y: center.y + 8))
            tri.closeSubpath()
            context.stroke(tri, with: .color(.white), style: StrokeStyle(lineWidth: 2, lineJoin: .round))
            context.fill(tri, with: .color(Self.accent))
        }
    }

    private func drawDraft(from start: CGPoint, to curr: CGPoint, in context: inout GraphicsContext) {
        switch tool {
        case .box:
            let rect = CGRect(
                x: min(start.x, curr.x), y: min(start.y, curr.y),
                width: abs(curr.x - start.x), height: abs(curr.y - start.y)
            )
            let path = RoundedRectangle(cornerRadius: 6).path(in: rect)
            context.stroke(path, with: .color(.white.opacity(0.9)), style: StrokeStyle(lineWidth: 5, dash: [6, 4]))
            context.stroke(path, with: .color(Self.accent), style: StrokeStyle(lineWidth: 2.5, dash: [6, 4]))
        case .arrow:
            drawArrow(from: start, to: curr, in: &context)
        case .pin, .browse:
            break
        }
    }

    private func drawArrow(from p1: CGPoint, to p2: CGPoint, in context: inout GraphicsContext) {
        var line = Path()
        line.move(to: p1)
        line.addLine(to: p2)
        context.stroke(line, with: .color(.white.opacity(0.92)), style: StrokeStyle(lineWidth: 5.5, lineCap: .round))
        context.stroke(line, with: .color(Self.accent), style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
        let dx = p2.x - p1.x
        let dy = p2.y - p1.y
        let len = hypot(dx, dy)
        guard len > 2 else { return }
        let ux = dx / len
        let uy = dy / len
        let size: CGFloat = 14
        let bx = p2.x - ux * size
        let by = p2.y - uy * size
        let px = -uy * (size * 0.55)
        let py = ux * (size * 0.55)
        var head = Path()
        head.move(to: p2)
        head.addLine(to: CGPoint(x: bx + px, y: by + py))
        head.addLine(to: CGPoint(x: bx - px, y: by - py))
        head.closeSubpath()
        context.stroke(head, with: .color(.white), style: StrokeStyle(lineWidth: 2, lineJoin: .round))
        context.fill(head, with: .color(Self.accent))
    }
}

/// Bottom floating monochrome Liquid Glass annotation dock for iOS image viewers.
struct ImageAnnotationToolbar: View {
    @Binding var tool: ImageAnnotationTool
    let selectedMark: ImageMark?
    let canUndo: Bool
    let readonly: Bool
    let onUpdateNote: (Int, String) -> Void
    let onDelete: (Int) -> Void
    let onDismissSelection: () -> Void
    let onUndo: () -> Void

    @Namespace private var toolNamespace

    var body: some View {
        VStack(spacing: 12) {
            if readonly, let mark = selectedMark, let note = mark.note, !note.isEmpty {
                HStack(alignment: .top, spacing: 10) {
                    Text("\(mark.number)")
                        .font(.caption2.weight(.bold))
                        .foregroundStyle(.white)
                        .frame(width: 20, height: 20)
                        .background(Color.purple, in: Circle())
                    Text(verbatim: note)
                        .font(.subheadline)
                        .foregroundStyle(.primary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Button { onDismissSelection() } label: {
                        Image(systemName: "xmark.circle.fill")
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 12)
                .modifier(ImageDockCardSurface())
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }

            if !readonly && selectedMark == nil {
                dockBar
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .animation(.snappy(duration: 0.22), value: selectedMark == nil)
        .padding(.horizontal, 16)
        .padding(.bottom, 12)
    }

    @ViewBuilder
    private var dockBar: some View {
        let segmented = HStack(spacing: 2) {
            ForEach(ImageAnnotationTool.allCases) { item in
                let isSelected = tool == item
                Button {
                    withAnimation(.snappy(duration: 0.22)) {
                        tool = item
                    }
                    if item != .browse { onDismissSelection() }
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
                    .padding(.horizontal, 12)
                    .frame(height: 34)
                    .background {
                        if isSelected {
                            Capsule()
                                .fill(Color.primary.opacity(0.16))
                                .matchedGeometryEffect(id: "image-tool-pill", in: toolNamespace)
                        }
                    }
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
            }
        }
        .padding(4)
        .modifier(ImageDockCapsuleSurface())

        let undoButton = Button {
            onUndo()
        } label: {
            Image(systemName: "arrow.uturn.backward")
                .font(.subheadline.weight(.medium))
                .foregroundStyle(canUndo ? .primary : .tertiary)
                .frame(width: 42, height: 42)
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .disabled(!canUndo)
        .modifier(ImageDockCircleSurface())
        .accessibilityLabel(String(localized: "image.annotate.undo", defaultValue: "Undo"))

        if #available(iOS 26, *) {
            GlassEffectContainer(spacing: 10) {
                HStack(spacing: 10) {
                    segmented
                    undoButton
                }
            }
        } else {
            HStack(spacing: 10) {
                segmented
                undoButton
            }
        }
    }
}

/// Compact native popover anchored directly to a tapped ①②③ badge (no full-screen dimmed sheet).
private struct ImageMarkNotePopover: View {
    let mark: ImageMark
    let onSave: (String) -> Void
    let onDelete: () -> Void
    let onCancel: () -> Void

    @State private var text: String
    @FocusState private var focused: Bool

    init(
        mark: ImageMark,
        onSave: @escaping (String) -> Void,
        onDelete: @escaping () -> Void,
        onCancel: @escaping () -> Void
    ) {
        self.mark = mark
        self.onSave = onSave
        self.onDelete = onDelete
        self.onCancel = onCancel
        _text = State(initialValue: mark.note ?? "")
    }

    private var kindTitle: String {
        switch mark.geometry {
        case .box: return String(localized: "image.annotate.box", defaultValue: "Box")
        case .arrow: return String(localized: "image.annotate.arrow", defaultValue: "Arrow")
        case .pin: return String(localized: "image.annotate.pin", defaultValue: "Pin")
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Text("\(mark.number)")
                    .font(.caption2.weight(.bold))
                    .foregroundStyle(.white)
                    .frame(width: 22, height: 22)
                    .background(Color.purple, in: Circle())
                Text(kindTitle)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                Spacer()
            }

            TextField(
                String(localized: "image.annotate.notePlaceholder", defaultValue: "Optional note…"),
                text: $text,
                axis: .vertical
            )
            .lineLimit(2...5)
            .focused($focused)
            .font(.subheadline)
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                Color(.tertiarySystemFill),
                in: RoundedRectangle(cornerRadius: 14, style: .continuous)
            )
            .onChange(of: text) { _, new in
                if new.count > Wire.maxNoteChars { text = String(new.prefix(Wire.maxNoteChars)) }
            }

            HStack(spacing: 10) {
                Button(String(localized: "Delete"), role: .destructive) {
                    onDelete()
                }
                .font(.subheadline)
                .buttonStyle(.plain)
                .foregroundStyle(.red)

                Spacer()

                Button(String(localized: "Cancel")) {
                    onCancel()
                }
                .font(.subheadline)
                .foregroundStyle(.secondary)

                Button(String(localized: "Done")) {
                    onSave(text)
                }
                .font(.subheadline.weight(.semibold))
                .buttonStyle(.borderedProminent)
                .buttonBorderShape(.capsule)
                .controlSize(.small)
                .tint(.purple)
            }
            .padding(.top, 2)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 18)
        .frame(width: 300)
        .task { focused = true }
    }
}

private struct ImageDockCapsuleSurface: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26, *) {
            content.glassEffect(.regular.interactive(), in: .capsule)
        } else {
            content
                .background(.regularMaterial, in: Capsule())
                .overlay(Capsule().strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.5))
                .shadow(color: .black.opacity(0.18), radius: 10, y: 3)
        }
    }
}

private struct ImageDockCircleSurface: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26, *) {
            content.glassEffect(.regular.interactive(), in: .circle)
        } else {
            content
                .background(.regularMaterial, in: Circle())
                .overlay(Circle().strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.5))
                .shadow(color: .black.opacity(0.18), radius: 10, y: 3)
        }
    }
}

private struct ImageDockCardSurface: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26, *) {
            content.glassEffect(.regular, in: .rect(cornerRadius: 18))
        } else {
            content
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 18, style: .continuous)
                        .strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.5)
                )
                .shadow(color: .black.opacity(0.16), radius: 10, y: 3)
        }
    }
}
