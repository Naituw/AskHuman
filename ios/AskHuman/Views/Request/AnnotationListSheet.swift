import SwiftUI
import AHCore
import AHProtocol

/// Unified list of annotations on the message, attachments, and reply images
/// (docs/specs/message-annotations.md D18 & docs/specs/attachment-annotations.md A8).
struct AnnotationListSheet: View {
    let composer: AnswerComposer
    let host: AnnotationHost

    var body: some View {
        let rows = composer.annotationRows
        let attachmentGroups = composer.attachmentAnnotations
        let total = composer.totalAnnotationCount
        NavigationStack {
            List {
                if !rows.isEmpty {
                    Section {
                        AnnotationListRows(composer: composer, leave: host.leaveTheList(for:))
                    } header: {
                        if !attachmentGroups.isEmpty {
                            Text("Message")
                        }
                    } footer: {
                        if attachmentGroups.isEmpty {
                            Text("Tap a note to see its passage. Swipe left to edit or delete. Annotations are sent to the Agent with your answer.")
                        }
                    }
                }
                AttachmentAnnotationSections(composer: composer)
            }
            .navigationTitle(Text("Annotations · \(total)"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    ConfirmToolbarButton("Done", systemImage: "checkmark") { host.listing = false }
                        .accessibilityIdentifier("annotation-list-done")
                }
            }
            .onChange(of: total == 0) { _, empty in
                if empty { host.listing = false }
            }
        }
        .presentationDetents([.medium, .large])
    }
}

private struct AttachmentAnnotationSections: View {
    let composer: AnswerComposer

    var body: some View {
        ForEach(Array(composer.attachmentAnnotations.enumerated()), id: \.offset) { _, group in
            Section {
                switch group {
                case let .text(target, entries):
                    ForEach(Array(entries.enumerated()), id: \.offset) { entryIndex, entry in
                        HStack(alignment: .top, spacing: 10) {
                            VStack(alignment: .leading, spacing: 3) {
                                if let loc = Self.locationLabel(entry) {
                                    Text(verbatim: loc)
                                        .font(.caption.monospaced().weight(.semibold))
                                        .foregroundStyle(.purple)
                                }
                                Text(verbatim: "“\(entry.quote)”")
                                    .font(.footnote)
                                    .foregroundStyle(.secondary)
                                    .lineLimit(2)
                                Text(verbatim: entry.note)
                                    .font(.body)
                                    .foregroundStyle(.primary)
                                    .lineLimit(6)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            if case let .attachment(_, _, assetId?, _) = target {
                                Button(role: .destructive) {
                                    composer.removeTextAttachmentAnnotation(assetId: assetId, entryIndex: entryIndex)
                                } label: {
                                    Image(systemName: "trash")
                                        .font(.subheadline)
                                        .foregroundStyle(.secondary)
                                        .frame(width: 30, height: 30)
                                        .contentShape(Rectangle())
                                }
                                .buttonStyle(.borderless)
                                .accessibilityLabel(String(localized: "Delete"))
                            }
                        }
                        .padding(.vertical, 2)
                        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                            if case let .attachment(_, _, assetId?, _) = target {
                                Button(role: .destructive) {
                                    composer.removeTextAttachmentAnnotation(assetId: assetId, entryIndex: entryIndex)
                                } label: {
                                    Label("Delete", systemImage: "trash")
                                }
                            }
                        }
                    }
                case let .image(target, marks, _, _, _, _, _, _):
                    ForEach(marks, id: \.number) { mark in
                        HStack(alignment: .top, spacing: 12) {
                            Text("\(mark.number)")
                                .font(.caption2.weight(.bold))
                                .foregroundStyle(.white)
                                .frame(width: 20, height: 20)
                                .background(Color.purple, in: Circle())
                            VStack(alignment: .leading, spacing: 2) {
                                Text(mark.geometry.kindName.capitalized)
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                if let note = mark.note, !note.isEmpty {
                                    Text(verbatim: note)
                                        .font(.body)
                                        .foregroundStyle(.primary)
                                        .lineLimit(6)
                                } else {
                                    Text("No note (marked on image)")
                                        .font(.footnote)
                                        .italic()
                                        .foregroundStyle(.secondary)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            Button(role: .destructive) {
                                composer.removeImageMark(for: target, number: mark.number)
                            } label: {
                                Image(systemName: "trash")
                                    .font(.subheadline)
                                    .foregroundStyle(.secondary)
                                    .frame(width: 30, height: 30)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.borderless)
                            .accessibilityLabel(String(localized: "Delete"))
                        }
                        .padding(.vertical, 2)
                        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                            Button(role: .destructive) {
                                composer.removeImageMark(for: target, number: mark.number)
                            } label: {
                                Label("Delete", systemImage: "trash")
                            }
                        }
                    }
                case let .html(target, _, entries):
                    ForEach(entries, id: \.number) { entry in
                        HStack(alignment: .top, spacing: 12) {
                            Text("\(entry.number)")
                                .font(.caption2.weight(.bold))
                                .foregroundStyle(.white)
                                .frame(width: 20, height: 20)
                                .background(Color.purple, in: Circle())
                            VStack(alignment: .leading, spacing: 2) {
                                Text(verbatim: Self.htmlSummary(entry))
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                    .lineLimit(2)
                                if let note = entry.note, !note.isEmpty {
                                    Text(verbatim: note)
                                        .font(.body)
                                        .foregroundStyle(.primary)
                                        .lineLimit(6)
                                } else {
                                    Text(String(localized: "html.annotate.noNote", defaultValue: "No note (marked on page)"))
                                        .font(.footnote)
                                        .italic()
                                        .foregroundStyle(.secondary)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            Button(role: .destructive) {
                                composer.removeHtmlAnnotation(for: target, number: entry.number)
                            } label: {
                                Image(systemName: "trash")
                                    .font(.subheadline)
                                    .foregroundStyle(.secondary)
                                    .frame(width: 30, height: 30)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.borderless)
                            .accessibilityLabel(String(localized: "Delete"))
                        }
                        .padding(.vertical, 2)
                        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                            Button(role: .destructive) {
                                composer.removeHtmlAnnotation(for: target, number: entry.number)
                            } label: {
                                Label("Delete", systemImage: "trash")
                            }
                        }
                    }
                }
            } header: {
                Text(verbatim: group.target.displayName)
            }
        }
    }

    private static func htmlSummary(_ entry: HtmlAnnotationEntry) -> String {
        switch entry.payload {
        case let .element(label, selector, _, _):
            return "\(label) · \(selector)"
        case let .area(bbox, _, elements, total):
            let areaWord = HtmlAnnotationTool.area.title
            if elements.isEmpty { return "\(areaWord) (\(bbox.w)×\(bbox.h))" }
            let names = elements.prefix(2).map(\.label).joined(separator: ", ")
            return "\(areaWord) (\(total)): \(names)"
        case let .text(quote, _, _, _, selector, _):
            return "“\(quote)” · \(selector)"
        }
    }

    private static func locationLabel(_ entry: TextAttachmentEntry) -> String? {
        var linePart: String?
        if let s = entry.lineStart, s > 0 {
            if let e = entry.lineEnd, e > s { linePart = "L\(s)-L\(e)" }
            else { linePart = "L\(s)" }
        }
        if let side = entry.diffSide, let lp = linePart {
            linePart = "\(side.rawValue) \(lp)"
        }
        switch (entry.heading, linePart) {
        case let (h?, l?): return "\(h), \(l)"
        case let (h?, nil): return h
        case let (nil, l?): return l
        case (nil, nil): return nil
        }
    }
}

private struct AnnotationListRows: View {
    let composer: AnswerComposer
    var prefix = "annotation-row"
    var canReveal = true
    let leave: (AnnotationHost.Departure) -> Void

    var body: some View {
        ForEach(Array(composer.annotationRows.enumerated()), id: \.element.id) { index, row in
            Button { leave(row.number != nil && canReveal ? .reveal(row.id) : .edit(row.id)) } label: { AnnotationRowLabel(row: row) }
                .buttonStyle(.plain)
                .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                    Button(role: .destructive) {
                        composer.removeAnnotation(id: row.id)
                    } label: {
                        Label("Delete", systemImage: "trash")
                    }
                    Button {
                        leave(.edit(row.id))
                    } label: {
                        Label("Edit", systemImage: "pencil")
                    }
                    .tint(.accentColor)
                }
                .accessibilityIdentifier("\(prefix)-\(index)")
        }
    }
}

/// One note of the list: number, passage, and what was written.
private struct AnnotationRowLabel: View {
    let row: AnswerComposer.AnnotationRow

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            AnnotationNumber(number: row.number)
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: "“\(row.quote)”")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                Text(verbatim: row.note)
                    .font(.body)
                    .foregroundStyle(.primary)
                    .lineLimit(6)
                if row.number == nil {
                    Text("Original text not found")
                        .font(.caption)
                        .foregroundStyle(.orange)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.vertical, 2)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

struct RequestAnnotationSection: Identifiable {
    let item: InboxItem
    let composer: AnswerComposer
    let host: AnnotationHost
    var id: String { item.id }
}

struct GroupAnnotationListSheet: View {
    let sections: [RequestAnnotationSection]
    let total: Int
    let close: () -> Void

    var body: some View {
        NavigationStack {
            List {
                ForEach(sections) { section in
                    let item = section.item
                    if !section.composer.annotations.isEmpty {
                        Section {
                            AnnotationListRows(composer: section.composer, prefix: "annotation-row-\(item.requestId)", canReveal: section.host.page != nil) { destination in
                                section.host.leaveTheList(for: destination)
                                close()
                            }
                        } header: {
                            Group {
                                if item.view!.ask!.isNote { Text(verbatim: item.noteTime) }
                                else { Text("Question · \(item.noteTime)") }
                            }
                            .accessibilityIdentifier("annotation-section-\(item.requestId)")
                        }
                    }
                    if !section.composer.attachmentAnnotations.isEmpty {
                        AttachmentAnnotationSections(composer: section.composer)
                    }
                }
            }
            .navigationTitle(Text("Annotations · \(total)"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    ConfirmToolbarButton("Done", systemImage: "checkmark", action: close)
                        .accessibilityIdentifier("annotation-list-done")
                }
            }
            .onChange(of: total) { _, count in if count == 0 { close() } }
        }
        .presentationDetents([.medium, .large])
    }
}
