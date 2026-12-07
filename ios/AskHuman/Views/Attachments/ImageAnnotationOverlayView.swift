import SwiftUI
import AHProtocol

/// Annotation drawing mode on iOS image viewers (spec `attachment-annotations` A9).
enum ImageAnnotationTool: String, CaseIterable, Identifiable {
    case browse, box, arrow, pin

    var id: String { rawValue }

    var title: String {
        switch self {
        case .browse: return String(localized: "Browse")
        case .box: return String(localized: "Box")
        case .arrow: return String(localized: "Arrow")
        case .pin: return String(localized: "Pin")
        }
    }

    var systemImage: String {
        switch self {
        case .browse: return "hand.draw"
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

    @State private var draftStart: CGPoint?
    @State private var draftCurrent: CGPoint?

    private static let red = Color(red: 1.0, green: 59.0 / 255.0, blue: 48.0 / 255.0)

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

                // Interactive numbered badges (tappable even in Browse and read-only History mode).
                ForEach(marks, id: \.number) { mark in
                    let pt = badgeCenter(for: mark.geometry)
                    Button {
                        selectedNumber = (selectedNumber == mark.number) ? nil : mark.number
                    } label: {
                        Text("\(mark.number)")
                            .font(.system(size: 12, weight: .bold))
                            .foregroundStyle(.white)
                            .frame(width: 24, height: 24)
                            .background(Self.red, in: Circle())
                            .overlay(
                                Circle().stroke(
                                    selectedNumber == mark.number ? Color.yellow : Color.white,
                                    lineWidth: selectedNumber == mark.number ? 3 : 2
                                )
                            )
                            .shadow(color: .black.opacity(0.3), radius: 2, y: 1)
                    }
                    .buttonStyle(.plain)
                    .position(x: pt.x, y: pt.y)
                    .accessibilityLabel("Mark \(mark.number)")
                }

                // Drawing surface active only when a drawing tool is selected.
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
            context.stroke(path, with: .color(Self.red), style: StrokeStyle(lineWidth: 2.5))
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
            context.fill(tri, with: .color(Self.red))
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
            context.stroke(path, with: .color(Self.red), style: StrokeStyle(lineWidth: 2.5, dash: [6, 4]))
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
        context.stroke(line, with: .color(Self.red), style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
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
        context.fill(head, with: .color(Self.red))
    }
}

/// Bottom floating annotation toolbar + inline mark note editor for iOS image viewers.
struct ImageAnnotationToolbar: View {
    @Binding var tool: ImageAnnotationTool
    let selectedMark: ImageMark?
    let canUndo: Bool
    let readonly: Bool
    let onUpdateNote: (Int, String) -> Void
    let onDelete: (Int) -> Void
    let onDismissSelection: () -> Void
    let onUndo: () -> Void

    @State private var noteText = ""
    @FocusState private var noteFocused: Bool

    var body: some View {
        VStack(spacing: 10) {
            if let mark = selectedMark {
                if readonly {
                    if let note = mark.note, !note.isEmpty {
                        HStack(alignment: .top, spacing: 8) {
                            markBadge(mark.number)
                            Text(verbatim: note)
                                .font(.subheadline)
                                .foregroundStyle(.primary)
                                .frame(maxWidth: .infinity, alignment: .leading)
                            Button { onDismissSelection() } label: {
                                Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
                            }
                            .buttonStyle(.plain)
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 10)
                        .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    }
                } else {
                    VStack(spacing: 8) {
                        HStack(spacing: 8) {
                            markBadge(mark.number)
                            Text(mark.geometry.kindName.capitalized)
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.secondary)
                            Spacer()
                            Button(role: .destructive) {
                                onDelete(mark.number)
                                onDismissSelection()
                            } label: {
                                Image(systemName: "trash").font(.footnote)
                            }
                            .buttonStyle(.plain)
                            .foregroundStyle(.red)
                            .accessibilityLabel("Delete mark")
                            Button("Done") {
                                onUpdateNote(mark.number, noteText)
                                noteFocused = false
                                onDismissSelection()
                            }
                            .font(.footnote.weight(.semibold))
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                        }
                        TextField("Optional note…", text: $noteText, axis: .vertical)
                            .lineLimit(1...4)
                            .textFieldStyle(.roundedBorder)
                            .focused($noteFocused)
                            .onSubmit {
                                onUpdateNote(mark.number, noteText)
                                noteFocused = false
                                onDismissSelection()
                            }
                    }
                    .padding(12)
                    .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                    .onAppear { noteText = mark.note ?? "" }
                    .onChange(of: mark.number) { _, _ in noteText = mark.note ?? "" }
                }
            }

            if !readonly {
                HStack(spacing: 6) {
                    ForEach(ImageAnnotationTool.allCases) { item in
                        Button {
                            tool = item
                            if item != .browse { onDismissSelection() }
                        } label: {
                            HStack(spacing: 4) {
                                Image(systemName: item.systemImage).font(.caption)
                                Text(item.title).font(.caption.weight(.medium))
                            }
                            .padding(.horizontal, 10)
                            .padding(.vertical, 7)
                            .background(
                                tool == item ? Color(red: 1.0, green: 59.0 / 255.0, blue: 48.0 / 255.0) : Color.clear,
                                in: Capsule()
                            )
                            .foregroundStyle(tool == item ? .white : .primary)
                        }
                        .buttonStyle(.plain)
                    }
                    Divider().frame(height: 18)
                    Button {
                        onUndo()
                    } label: {
                        Image(systemName: "arrow.uturn.backward")
                            .font(.caption.weight(.semibold))
                            .padding(.horizontal, 8)
                            .padding(.vertical, 7)
                    }
                    .buttonStyle(.plain)
                    .disabled(!canUndo)
                    .opacity(canUndo ? 1 : 0.35)
                    .accessibilityLabel("Undo")
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 6)
                .background(.ultraThinMaterial, in: Capsule())
                .shadow(color: .black.opacity(0.18), radius: 8, y: 2)
            }
        }
        .padding(.horizontal, 16)
        .padding(.bottom, 12)
    }

    private func markBadge(_ number: Int) -> some View {
        Text("\(number)")
            .font(.caption2.weight(.bold))
            .foregroundStyle(.white)
            .frame(width: 20, height: 20)
            .background(Color(red: 1.0, green: 59.0 / 255.0, blue: 48.0 / 255.0), in: Circle())
    }
}
