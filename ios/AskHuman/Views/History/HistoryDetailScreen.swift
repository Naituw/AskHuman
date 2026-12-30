import SwiftUI
import AHCore
import AHProtocol
import AHStore

/// A finished request as it was: what was asked and what this phone answered.
struct HistoryDetailScreen: View {
    let entry: HistoryEntry

    @Environment(AppStore.self) private var store
    /// What the Mac still has of this request's exchange, for its pictures (docs/specs/ios-history-pictures.md HP9). It is
    /// asked for when the page opens and stays `nil` when the Mac cannot say: the page is whole without it, and the
    /// pictures take their places when they come.
    @State private var exchange: SessionExchange?
    /// The picture just tapped: it opens the viewer, or says why there is nothing to open.
    @State private var tapped: AssetRef?
    @State private var showSessionInfo = false
    /// The search of the page (see `Find/`).
    @State private var find = FindSession()

    private var compactModel: String? {
        TaskTexts.compactModel(
            model: entry.request.sessionInfo?.model,
            reasoning: entry.request.sessionInfo?.reasoning
        )
    }
    private var isMaxMode: Bool { entry.request.sessionInfo?.maxMode == true }

    private var readonlyMarksByAssetId: [String: [ImageMark]] {
        var map: [String: [ImageMark]] = [:]
        for group in exchange?.attachmentAnnotations ?? [] where group.kind == "image" {
            if let pid = group.pictureId, !group.marks.isEmpty {
                map[pid] = group.marks
            }
        }
        for group in entry.attachmentAnnotations {
            if case let .image(target, marks, _, _, _, _, _, _) = group, !marks.isEmpty,
               case let .attachment(_, _, assetId?, _) = target {
                map[assetId] = marks
            }
        }
        return map
    }

    private func canOpen(_ picture: AssetRef) -> Bool {
        exchange != nil || store.cachedAssetURL(for: picture) != nil
    }

    var body: some View {
        let files = entry.request.ask?.message.files ?? []
        let cachedIds = Set(files.compactMap { store.cachedAssetURL(for: $0) != nil ? $0.assetId : nil })
        let layout = HistoryAttachmentLayout.resolve(
            requestFiles: files, exchange: exchange, cachedAssetIds: cachedIds
        )
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                header
                if let ask = entry.request.ask {
                    askContent(ask, layout: layout)
                } else if let confirm = entry.request.confirm {
                    confirmContent(confirm)
                }
            }
            .background(InboxDropTarget(.page))
            .readableWidth()
            .pageMargins()
            .padding(.vertical)
        }
        .todoLinks(macId: entry.macId, refs: exchange?.refs ?? entry.request.refs)
        .agentLinks(macId: entry.macId, refs: exchange?.refs ?? entry.request.refs)
        .background(Color(.systemGroupedBackground))
        .findable(find)
        .navigationTitle(entry.request.agent.label)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { ToolbarItem(placement: .primaryAction) { FindToolbarButton(session: find) } }
        .task(id: entry.id) {
            exchange = nil
            let result = await store.historyExchange(for: entry)
            if !Task.isCancelled { exchange = result }
        }
        .task(id: entry.id) {
            for file in files where file.kind == .image {
                _ = await store.cachedAssetFile(for: file)
            }
        }
        .historyPictureOpening(
            macId: entry.macId,
            pictures: layout.usesSavedFallback ? layout.messagePictures.filter(canOpen) : HistoryPictures(exchange).all,
            readonlyMarksByAssetId: readonlyMarksByAssetId,
            tapped: $tapped
        )
        .sessionInfoSheet(isPresented: $showSessionInfo, detail: SessionInfoDetail(entry: entry))
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 12) {
            let showsModelLine = compactModel != nil || isMaxMode
            HStack(spacing: 12) {
                let mark = store.mark(of: entry)
                AgentBadge(agent: entry.request.agent, size: 44, mark: mark, cutout: Color(.systemGroupedBackground))
                VStack(alignment: .leading, spacing: 2) {
                    if let title = entry.sessionTitle {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Text(verbatim: title).font(.headline).lineLimit(2).accessibilityIdentifier("history-title")
                            if let mark { MarkLabelPill(mark: mark) }
                        }
                        HStack(alignment: .center, spacing: 4) {
                            Text(verbatim: [entry.request.agent.label, entry.request.project.name, entry.macName].filter { !$0.isEmpty }.joined(separator: " · "))
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                            if !showsModelLine {
                                SessionInfoDisclosureButton(font: .footnote, accessibilityIdentifier: "history-session-info-button") {
                                    showSessionInfo = true
                                }
                            }
                        }
                    } else {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Text(entry.request.agent.label).font(.headline)
                            if let mark { MarkLabelPill(mark: mark) }
                        }
                        HStack(alignment: .center, spacing: 4) {
                            HStack(spacing: 5) {
                                if !entry.request.project.name.isEmpty {
                                    Image(systemName: "folder.fill").imageScale(.small)
                                    Text(entry.request.project.name)
                                    Text("·")
                                }
                                Image(systemName: store.macIcon(for: entry.macId).sfSymbol).imageScale(.small)
                                Text(entry.macName)
                            }
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            if !showsModelLine {
                                SessionInfoDisclosureButton(font: .footnote, accessibilityIdentifier: "history-session-info-button") {
                                    showSessionInfo = true
                                }
                            }
                        }
                    }
                    if showsModelLine {
                        HStack(alignment: .center, spacing: 4) {
                            if let compactModel {
                                Text(verbatim: compactModel)
                                    .font(.caption)
                                    .foregroundStyle(.tertiary)
                                    .lineLimit(1)
                                    .accessibilityIdentifier("history-model")
                            }
                            if isMaxMode {
                                MaxModeBadge()
                            }
                            SessionInfoDisclosureButton(font: .caption, accessibilityIdentifier: "history-session-info-button") {
                                showSessionInfo = true
                            }
                        }
                    }
                }
                Spacer(minLength: 0)
            }
            .contentShape(.rect)
            .onTapGesture { showSessionInfo = true }
            .sessionMarkMenu(SessionMarkTarget(history: entry))
            Label(entry.outcomeTitle, systemImage: entry.outcomeSymbol)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(entry.outcomeColor)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(entry.outcomeTitle)
                .accessibilityIdentifier("history-outcome")
            Text("Asked \(entry.receivedAt.formatted(.dateTime.month().day().hour().minute())) · Finished \(entry.finishedAt.formatted(.dateTime.month().day().hour().minute()))")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
        .card()
    }

    @ViewBuilder
    private func askContent(_ ask: AskView, layout: HistoryAttachmentLayout) -> some View {
        let message = ask.message.text.trimmingCharacters(in: .whitespacesAndNewlines)
        let pictures = HistoryPictures(exchange)
        if ask.isNote || !message.isEmpty || !ask.message.files.isEmpty || !layout.messagePictures.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                if ask.isNote {
                    ask.noteChip
                }
                if !message.isEmpty {
                    if ask.isMarkdown {
                        WebMarkdownView(text: message)
                            .inlineFiles(macId: entry.macId, refs: exchange?.inlineAssets ?? entry.request.inlineAssets)
                    } else {
                        FindableText(text: message).textSelection(.enabled)
                    }
                }
                if !layout.messagePictures.isEmpty {
                    HistoryPictureGrid(macId: entry.macId, pictures: layout.messagePictures, idPrefix: "history-picture-m", isInteractive: canOpen) {
                        tapped = $0
                    }
                }
                ForEach(layout.remainingFiles, id: \.assetId) { file in FileRow(asset: file).allowsHitTesting(false) }
                if !layout.remainingFiles.isEmpty {
                    Text("Only the file names are kept on this device.").font(.caption).foregroundStyle(.secondary)
                }
            }
            .card(tint: ask.isNote ? ask.noteTint : nil)
        }
        if ask.isNote {
            noteResponse(pictures)
        } else {
            questionCards(ask, pictures: pictures)
        }
        // Message and attachment/image annotations (docs/specs/message-annotations.md D23 & attachment-annotations.md P4).
        let remoteGroups = exchange?.attachmentAnnotations ?? []
        let localGroups = entry.attachmentAnnotations
        let attachmentCount = localGroups.isEmpty
            ? remoteGroups.reduce(0) {
                $0 + ($1.kind == "text" ? $1.entries.count : ($1.kind == "html" ? $1.htmlEntries.count : $1.marks.count))
            }
            : localGroups.reduce(0) { $0 + $1.itemCount }
        let totalNotes = entry.annotations.count + attachmentCount
        if totalNotes > 0 {
            VStack(alignment: .leading, spacing: 12) {
                Text("Annotations · \(totalNotes)").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                ForEach(Array(entry.annotations.enumerated()), id: \.offset) { index, item in
                    HStack(alignment: .top, spacing: 12) {
                        AnnotationNumber(number: index + 1)
                        VStack(alignment: .leading, spacing: 3) {
                            FindableText(text: "“\(item.quote)”").font(.footnote).foregroundStyle(.secondary).lineLimit(3)
                            FindableText(text: item.note).font(.body).textSelection(.enabled)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                if !localGroups.isEmpty {
                    ForEach(Array(localGroups.enumerated()), id: \.offset) { _, group in
                        Divider()
                        Text(verbatim: group.target.displayName)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                        switch group {
                        case let .text(_, entries):
                            ForEach(Array(entries.enumerated()), id: \.offset) { ei, item in
                                HStack(alignment: .top, spacing: 12) {
                                    AnnotationNumber(number: ei + 1)
                                    VStack(alignment: .leading, spacing: 3) {
                                        FindableText(text: "“\(item.quote)”").font(.footnote).foregroundStyle(.secondary).lineLimit(3)
                                        FindableText(text: item.note).font(.body).textSelection(.enabled)
                                    }
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                }
                            }
                        case let .image(_, marks, _, _, _, _, _, _):
                            ForEach(marks, id: \.number) { mark in
                                HStack(alignment: .top, spacing: 12) {
                                    Text("\(mark.number)")
                                        .font(.caption2.weight(.bold))
                                        .foregroundStyle(.white)
                                        .frame(width: 20, height: 20)
                                        .background(Color.purple, in: Circle())
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(mark.geometry.kindName.capitalized).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                                        if let note = mark.note, !note.isEmpty {
                                            FindableText(text: note).font(.body).textSelection(.enabled)
                                        }
                                    }
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                }
                            }
                        case let .html(_, _, entries):
                            ForEach(entries, id: \.number) { item in
                                htmlAnnotationRow(item)
                            }
                        }
                    }
                } else if !remoteGroups.isEmpty {
                    ForEach(Array(remoteGroups.enumerated()), id: \.offset) { _, group in
                        Divider()
                        Text(verbatim: group.name)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                        if group.kind == "text" {
                            ForEach(Array(group.entries.enumerated()), id: \.offset) { ei, item in
                                HStack(alignment: .top, spacing: 12) {
                                    AnnotationNumber(number: ei + 1)
                                    VStack(alignment: .leading, spacing: 3) {
                                        if let loc = item.location {
                                            Text(verbatim: loc).font(.caption.monospaced()).foregroundStyle(.purple)
                                        }
                                        FindableText(text: "“\(item.quote)”").font(.footnote).foregroundStyle(.secondary).lineLimit(3)
                                        FindableText(text: item.note).font(.body).textSelection(.enabled)
                                    }
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                }
                            }
                        } else if group.kind == "html" {
                            ForEach(group.htmlEntries, id: \.number) { item in
                                htmlAnnotationRow(item)
                            }
                        } else {
                            ForEach(group.marks, id: \.number) { mark in
                                HStack(alignment: .top, spacing: 12) {
                                    Text("\(mark.number)")
                                        .font(.caption2.weight(.bold))
                                        .foregroundStyle(.white)
                                        .frame(width: 20, height: 20)
                                        .background(Color.purple, in: Circle())
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(mark.geometry.kindName.capitalized).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                                        if let note = mark.note, !note.isEmpty {
                                            FindableText(text: note).font(.body).textSelection(.enabled)
                                        }
                                    }
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                }
                            }
                        }
                    }
                }
            }
            .card()
        }
    }

    @ViewBuilder
    private func htmlAnnotationRow(_ item: HtmlAnnotationEntry) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Text("\(item.number)")
                .font(.caption2.weight(.bold))
                .foregroundStyle(.white)
                .frame(width: 20, height: 20)
                .background(Color.purple, in: Circle())
            VStack(alignment: .leading, spacing: 2) {
                let summary: String = {
                    switch item.payload {
                    case let .element(label, selector, _, _): return "\(label) · \(selector)"
                    case let .area(bbox, _, els, total):
                        return els.isEmpty ? "Area (\(bbox.w)×\(bbox.h))" : "Area (\(total)): \(els.prefix(2).map(\.label).joined(separator: ", "))"
                    case let .text(quote, _, _, _, selector, _): return "“\(quote)” · \(selector)"
                    }
                }()
                FindableText(text: summary).font(.caption.weight(.semibold)).foregroundStyle(.secondary).lineLimit(2)
                if let note = item.note, !note.isEmpty {
                    FindableText(text: note).font(.body).textSelection(.enabled)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    @ViewBuilder
    private func noteResponse(_ pictures: HistoryPictures) -> some View {
        let answer = entry.answers.first
        let text = answer?.text ?? ""
        if !text.isEmpty || answer?.images.isEmpty == false || answer?.files.isEmpty == false || !entry.annotations.isEmpty {
            HistoryNoteReply(text: text) {
                replyAttachments(answer, pictures: pictures, index: 0)
            }
            .card()
            .accessibilityIdentifier("history-note-reply")
        } else if entry.isNoteReceivedOnly {
            HistoryNoteReceived()
                .accessibilityIdentifier("history-note-received")
        }
    }

    @ViewBuilder
    private func questionCards(_ ask: AskView, pictures: HistoryPictures) -> some View {
        ForEach(Array(ask.questions.enumerated()), id: \.offset) { index, question in
            let answer = entry.answers.first { $0.q == index }
            VStack(alignment: .leading, spacing: 10) {
                if ask.questions.count > 1 { Text("Question \(index + 1)").font(.caption.weight(.semibold)).foregroundStyle(.secondary) }
                if ask.isMarkdown { MarkdownView(text: question.text, baseFont: .body.weight(.semibold)) } else { FindableText(text: question.text).font(.body.weight(.semibold)) }
                ForEach(Array(question.options.enumerated()), id: \.offset) { optionIndex, option in
                    let chosen = answer?.sel.contains(optionIndex) == true
                    HStack(spacing: 8) {
                        Image(systemName: chosen ? "checkmark.circle.fill" : "circle")
                            .foregroundStyle(chosen ? Color.accentColor : Color(.tertiaryLabel))
                        FindableText(text: option.text).fontWeight(chosen ? .semibold : .regular).foregroundStyle(chosen ? .primary : .secondary)
                    }
                    .accessibilityIdentifier("history-question-option-\(index)-\(optionIndex)")
                }
                if let text = answer?.text, !text.isEmpty {
                    Divider()
                    FindableText(text: text).font(.body).textSelection(.enabled)
                }
                replyAttachments(answer, pictures: pictures, index: index)
                if answer == nil, entry.outcome == .answered {
                    Text("Not answered").font(.footnote).foregroundStyle(.tertiary)
                }
            }
            .card()
        }
    }

    @ViewBuilder
    private func replyAttachments(_ answer: AnswerItem?, pictures: HistoryPictures, index: Int) -> some View {
        // The pictures of what this phone answered (the Mac's record of another channel's answer is not shown here).
        let replyPictures = answer == nil ? [] : pictures.replies(of: index)
        if !replyPictures.isEmpty {
            HistoryPictureGrid(macId: entry.macId, pictures: replyPictures, idPrefix: "history-picture-q\(index)") { tapped = $0 }
        }
        let unshownImages = max(0, (answer?.images.count ?? 0) - replyPictures.count)
        if let answer, unshownImages > 0 || !answer.files.isEmpty {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Image(systemName: "paperclip")
                VStack(alignment: .leading, spacing: 2) {
                    if unshownImages > 0 { Text("\(unshownImages) images attached") }
                    if !answer.files.isEmpty { Text("\(answer.files.count) files attached") }
                }
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
        }
    }

    @ViewBuilder
    private func confirmContent(_ confirm: ConfirmView) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            FindableText(text: confirm.title).font(.title3.weight(.semibold))
            let summary = confirm.detail.distinctSummary
            let body = confirm.detail.trimmedBody
            if let summary {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Reason")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                    FindableText(text: summary)
                        .font(.body)
                        .textSelection(.enabled)
                }
            }
            if !body.isEmpty {
                WebMarkdownView(text: body)
                    .inlineFiles(macId: entry.macId, refs: exchange?.inlineAssets ?? entry.request.inlineAssets)
            }
        }
        .card()
        if let choice = entry.confirmChoice {
            VStack(alignment: .leading, spacing: 6) {
                Text("Your response").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                FindableText(text: choice).font(.body.weight(.semibold))
                if let input = entry.confirmInput, !input.isEmpty { FindableText(text: input).font(.body).foregroundStyle(.secondary) }
            }
            .card()
        }
    }
}
