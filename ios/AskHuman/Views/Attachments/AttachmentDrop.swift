import SwiftUI
import UIKit
import UniformTypeIdentifiers
import OSLog
import AHCore
import AHProtocol

private let dropLog = Logger(subsystem: "com.naituw.humaninloop.ios", category: "attachment-drop")

extension NSItemProvider {
    /// Extracts synchronous, non-loading metadata used to classify a drop or paste item.
    var attachmentTransferDescriptor: AttachmentTransferDescriptor {
        let identifiers = registeredTypeIdentifiers
        let openInPlace = registeredTypeIdentifiers(fileOptions: .openInPlace)
        return AttachmentTransferDescriptor(
            typeIdentifiers: identifiers,
            suggestedName: suggestedName,
            hasFileURL: hasItemConformingToTypeIdentifier(UTType.fileURL.identifier),
            hasOpenInPlaceFile: !openInPlace.isEmpty,
            canLoadUIImage: canLoadObject(ofClass: UIImage.self)
        )
    }
}

/// Coordinates visual drop highlights across nested zones (e.g. a card and its `CaretTextView`)
/// without flickering when a drag moves between them.
@MainActor
@Observable
final class DropHighlightState {
    private var activeZones: Set<String> = []

    var isTargeted: Bool { !activeZones.isEmpty }

    func setTargeted(_ active: Bool, zone: String) {
        if active { activeZones.insert(zone) } else { activeZones.remove(zone) }
    }

    func clearAll() {
        activeZones.removeAll()
    }
}

/// Bridge handed to `CaretTextView` so `InlineTextView` can route attachment drops and pastes
/// without coupling to any specific composer or SwiftUI container.
@MainActor
struct CaretAttachmentBridge {
    let intake: AttachmentIntake
    let highlight: DropHighlightState
    let limitReachedMessage: String

    func classifyDrop(_ providers: [NSItemProvider]) -> AttachmentTransferBatch {
        AttachmentTransferClassifier.classifyBatch(
            providers.map(\.attachmentTransferDescriptor),
            source: .drop
        )
    }

    func classifyPaste(_ providers: [NSItemProvider]) -> AttachmentTransferBatch {
        AttachmentTransferClassifier.classifyBatch(
            providers.map(\.attachmentTransferDescriptor),
            source: .paste
        )
    }

    var isEnabled: Bool { intake.isEnabled() }
    func canAcceptDrop(_ providers: [NSItemProvider]) -> Bool {
        intake.canAcceptDrop && intake.acceptsSource(providers)
    }
    var canAcceptPaste: Bool { intake.isEnabled() }

    func setEditorTargeted(_ active: Bool) {
        highlight.setTargeted(active, zone: "editor")
    }

    @discardableResult
    func performDrop(_ providers: [NSItemProvider]) -> Bool {
        highlight.setTargeted(false, zone: "editor")
        return intake.importItemProviders(providers, source: .drop, limitReachedMessage: limitReachedMessage)
    }

    @discardableResult
    func performPaste(_ providers: [NSItemProvider]) -> Bool {
        intake.importItemProviders(providers, source: .paste, limitReachedMessage: limitReachedMessage)
    }
}

/// Shared importer for dropped and pasted `NSItemProvider`s. Reuses the composer's retained
/// `AttachmentPreparationState`, downscaling, video compression, and size/count limits.
@MainActor
struct AttachmentIntake {
    var requestID: String? = nil
    let state: AttachmentPreparationState
    let remaining: () -> Int
    let isEnabled: () -> Bool
    let preparationChanged: (UUID, Bool) -> Void
    var onBeforeImport: (() -> Void)? = nil
    let add: (_ name: String, _ mime: String, _ data: Data, _ isImage: Bool) throws -> Void

    static func reply(_ composer: AnswerComposer, question: Int, enabled: @escaping () -> Bool,
                      beforeImport: (() -> Void)? = nil) -> Self {
        Self(
            requestID: composer.key,
            state: composer.attachmentPreparation(for: question),
            remaining: { Wire.maxReplyAttachments - composer.attachmentCount },
            isEnabled: { enabled() && !composer.selectOnly && !composer.isSending },
            preparationChanged: { id, active in composer.setAttachmentPreparation(id, active: active) },
            onBeforeImport: beforeImport
        ) { name, mime, data, isImage in
            try composer.addAttachment(name: name, mime: mime, data: data, isImage: isImage, question: question)
        }
    }

    var canAcceptDrop: Bool { isEnabled() && remaining() > 0 && !state.working }

    func acceptsSource(_ providers: [NSItemProvider]) -> Bool {
        guard let requestID else { return true }
        return !providers.contains { AttachmentDrag.origin(of: $0)?.requestID == requestID }
    }

    /// Starts importing any attachment items from `providers`. Returns `true` when the batch was
    /// handled as attachments (including showing a limit error on explicit paste), or `false` if
    /// the caller should treat the batch as non-attachment content.
    @discardableResult
    func importItemProviders(
        _ providers: [NSItemProvider],
        source: AttachmentTransferSource,
        limitReachedMessage: String
    ) -> Bool {
        guard isEnabled(), source != .drop || acceptsSource(providers) else { return false }
        let descriptors = providers.map(\.attachmentTransferDescriptor)
        let batch = AttachmentTransferClassifier.classifyBatch(descriptors, source: source)
        guard case .attachments(let items) = batch,
              !items.isEmpty else {
            return false
        }
        let allowance = remaining()
        guard allowance > 0 else {
            if source == .paste { state.problem = limitReachedMessage }
            return source == .paste
        }
        guard !state.working else {
            return source == .paste
        }

        onBeforeImport?()
        let overflow = items.count > allowance
        let selected = items.prefix(allowance).map { (provider: providers[$0.index], kind: $0.kind) }
        // Start every NSItemProvider transfer synchronously before `performDrop` returns; UIKit
        // invalidates the drop session's XPC endpoint once `performDrop` unwinds.
        let loads = selected.map { StartedLoad(provider: $0.provider, kind: $0.kind) }

        let id = UUID()
        state.working = true
        state.status = String(localized: "Loading attachment…")
        state.fraction = nil
        preparationChanged(id, true)
        state.operation = Task {
            defer {
                for load in loads { load.cancel() }
                state.working = false
                state.operation = nil
                state.fraction = nil
                preparationChanged(id, false)
            }
            for load in loads {
                do {
                    try Task.checkCancellation()
                    state.status = String(localized: "Loading attachment…")
                    state.fraction = nil
                    let loaded = try await load.value()
                    try Task.checkCancellation()
                    switch loaded {
                    case .image(let data, let name):
                        guard let output = ImageDownscaler.jpeg(from: data) else {
                            state.problem = String(localized: "That image could not be processed.")
                            continue
                        }
                        try add(name, "image/jpeg", output.data, true)
                    case .video(let movie, let name):
                        defer { movie.remove() }
                        let output = try await VideoAttachmentPreparer.prepare(url: movie.url, name: name) { stage in
                            switch stage {
                            case .inspecting:
                                state.status = String(localized: "Checking video size…")
                                state.fraction = nil
                            case .compressing(let value):
                                state.status = String(localized: "Compressing video…")
                                state.fraction = min(1, max(0, value))
                            }
                        }
                        try Task.checkCancellation()
                        try add(output.name, output.mime, output.data, false)
                    case .file(let data, let name, let mime):
                        try add(name, mime, data, false)
                    }
                } catch {
                    if Task.isCancelled || error is CancellationError { break }
                    dropLog.error("importItemProviders failed: \(String(describing: error), privacy: .public)")
                    state.problem = error.attachmentLoadMessage
                }
            }
            if overflow, state.problem == nil {
                state.problem = String(localized: "Some files were not added because the attachment limit was reached.")
            }
        }
        return true
    }

    // MARK: provider loading

    private enum LoadedItem: Sendable {
        case image(Data, name: String)
        case video(PickedMovieFile, name: String)
        case file(Data, name: String, mime: String)
    }

    fileprivate enum LoadError: Error {
        case unreadableImage
        case unreadableFile
    }

    /// Begins an `NSItemProvider` transfer synchronously on the main actor so UIKit keeps the
    /// drag session's XPC endpoint alive until the transfer completes or is cancelled.
    private final class StartedLoad: @unchecked Sendable {
        private let cancellation = PickerTransferCancellation()
        private let stream: AsyncThrowingStream<LoadedItem, Error>

        @MainActor
        init(provider: NSItemProvider, kind: AttachmentTransferKind) {
            let (stream, continuation) = AsyncThrowingStream<LoadedItem, Error>.makeStream()
            self.stream = stream
            let progress = Self.start(provider: provider, kind: kind) { result in
                switch result {
                case .success(let item):
                    continuation.yield(item)
                    continuation.finish()
                case .failure(let error):
                    continuation.finish(throwing: error)
                }
            }
            if let progress { cancellation.register(progress) }
        }

        func value() async throws -> LoadedItem {
            try await withTaskCancellationHandler {
                for try await item in stream { return item }
                throw LoadError.unreadableFile
            } onCancel: {
                cancellation.cancel()
            }
        }

        func cancel() {
            cancellation.cancel()
        }

        @MainActor
        private static func start(
            provider: NSItemProvider,
            kind: AttachmentTransferKind,
            completion: @escaping @Sendable (Result<LoadedItem, Error>) -> Void
        ) -> Progress? {
            let suggested = provider.suggestedName
            switch kind {
            case .image(let typeIdentifier):
                let name = AttachmentTransferClassifier.resolvedImageFilename(suggestedName: suggested)
                if typeIdentifier == "com.apple.uikit.image", provider.canLoadObject(ofClass: UIImage.self) {
                    return startUIImage(provider: provider, name: name, completion: completion)
                }
                if provider.hasItemConformingToTypeIdentifier(typeIdentifier) {
                    return provider.loadFileRepresentation(forTypeIdentifier: typeIdentifier) { url, error in
                        if let url, let item = try? AttachmentIntake.materializeFile(at: url, typeIdentifier: typeIdentifier, suggestedName: suggested, forceImage: true) {
                            completion(.success(item))
                        } else {
                            completion(.failure(error ?? LoadError.unreadableImage))
                        }
                    }
                }
                if provider.canLoadObject(ofClass: UIImage.self) {
                    return startUIImage(provider: provider, name: name, completion: completion)
                }
                completion(.failure(LoadError.unreadableImage))
                return nil

            case .video(let typeIdentifier):
                return provider.loadFileRepresentation(forTypeIdentifier: typeIdentifier) { url, error in
                    guard let url else {
                        completion(.failure(error ?? VideoAttachmentError.unreadable))
                        return
                    }
                    do {
                        let item = try AttachmentIntake.materializeFile(at: url, typeIdentifier: typeIdentifier, suggestedName: suggested, forceImage: false)
                        completion(.success(item))
                    } catch {
                        completion(.failure(error))
                    }
                }

            case .file(let typeIdentifier):
                if typeIdentifier == UTType.fileURL.identifier {
                    return provider.loadObject(ofClass: URL.self) { url, error in
                        guard let url, url.isFileURL else {
                            completion(.failure(error ?? LoadError.unreadableFile))
                            return
                        }
                        let scoped = url.startAccessingSecurityScopedResource()
                        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                        do {
                            let extType = UTType(filenameExtension: url.pathExtension)?.identifier ?? UTType.data.identifier
                            let item = try AttachmentIntake.materializeFile(at: url, typeIdentifier: extType, suggestedName: suggested, forceImage: false)
                            completion(.success(item))
                        } catch {
                            completion(.failure(error))
                        }
                    }
                }
                return provider.loadFileRepresentation(forTypeIdentifier: typeIdentifier) { url, error in
                    guard let url else {
                        completion(.failure(error ?? LoadError.unreadableFile))
                        return
                    }
                    do {
                        let item = try AttachmentIntake.materializeFile(at: url, typeIdentifier: typeIdentifier, suggestedName: suggested, forceImage: false)
                        completion(.success(item))
                    } catch {
                        completion(.failure(error))
                    }
                }

            case .text, .unsupported:
                completion(.failure(LoadError.unreadableFile))
                return nil
            }
        }

        @MainActor
        private static func startUIImage(
            provider: NSItemProvider,
            name: String,
            completion: @escaping @Sendable (Result<LoadedItem, Error>) -> Void
        ) -> Progress {
            provider.loadObject(ofClass: UIImage.self) { object, error in
                if let image = object as? UIImage,
                   let data = image.pngData() ?? image.jpegData(compressionQuality: 0.92) {
                    completion(.success(.image(data, name: name)))
                } else {
                    completion(.failure(error ?? LoadError.unreadableImage))
                }
            }
        }
    }

    /// Reads or copies the transient URL synchronously before `loadFileRepresentation` deletes it.
    private nonisolated static func materializeFile(
        at url: URL,
        typeIdentifier: String,
        suggestedName: String?,
        forceImage: Bool
    ) throws -> LoadedItem {
        try Task.checkCancellation()
        let extType = UTType(filenameExtension: url.pathExtension)
        let declaredType = UTType(typeIdentifier)
        let resolvedType = extType ?? declaredType

        if !forceImage, resolvedType?.conforms(to: .movie) == true || resolvedType?.conforms(to: .video) == true {
            let name = AttachmentTransferClassifier.resolvedFileFilename(url: url, suggestedName: suggestedName, typeIdentifier: typeIdentifier)
            return .video(try PickedMovieFile(copying: url), name: name)
        }

        if forceImage || resolvedType?.conforms(to: .image) == true {
            guard let data = try? Data(contentsOf: url), !data.isEmpty else { throw LoadError.unreadableImage }
            let rawName = suggestedName ?? url.lastPathComponent
            let name = AttachmentTransferClassifier.resolvedImageFilename(suggestedName: rawName)
            return .image(data, name: name)
        }

        let size = (try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0
        guard size <= Wire.maxAssetBytes else { throw BackendError.tooLarge }
        guard let data = try? Data(contentsOf: url) else { throw LoadError.unreadableFile }
        let name = AttachmentTransferClassifier.resolvedFileFilename(url: url, suggestedName: suggestedName, typeIdentifier: typeIdentifier)
        let mime = resolvedType?.preferredMIMEType ?? "application/octet-stream"
        return .file(data, name: name, mime: mime)
    }
}

private extension AttachmentIntake.LoadError {
    var localizedMessage: String {
        switch self {
        case .unreadableImage: String(localized: "A photo could not be read.")
        case .unreadableFile: String(localized: "The file could not be read.")
        }
    }
}

extension Error {
    var attachmentLoadMessage: String {
        if let load = self as? AttachmentIntake.LoadError { return load.localizedMessage }
        return userMessage
    }
}

// MARK: SwiftUI drop surface

/// SwiftUI `DropDelegate` that accepts images, videos, and files while letting plain text drops pass
/// untouched to native text editors.
struct AttachmentSurfaceDropDelegate: DropDelegate {
    let intake: AttachmentIntake
    let highlight: DropHighlightState
    let zone: String
    let limitReachedMessage: String

    func validateDrop(info: DropInfo) -> Bool {
        guard intake.isEnabled() else { return false }
        let providers = info.itemProviders(for: [.item])
        guard intake.acceptsSource(providers), case .attachments = AttachmentTransferClassifier.classifyBatch(
            providers.map(\.attachmentTransferDescriptor),
            source: .drop
        ) else {
            return false
        }
        return true
    }

    func dropEntered(info: DropInfo) {
        guard intake.canAcceptDrop else {
            highlight.setTargeted(false, zone: zone)
            return
        }
        highlight.setTargeted(true, zone: zone)
    }

    func dropUpdated(info: DropInfo) -> DropProposal? {
        guard intake.isEnabled() else {
            highlight.setTargeted(false, zone: zone)
            return DropProposal(operation: .cancel)
        }
        guard intake.remaining() > 0, !intake.state.working else {
            highlight.setTargeted(false, zone: zone)
            return DropProposal(operation: .forbidden)
        }
        highlight.setTargeted(true, zone: zone)
        return DropProposal(operation: .copy)
    }

    func dropExited(info: DropInfo) {
        highlight.setTargeted(false, zone: zone)
    }

    func performDrop(info: DropInfo) -> Bool {
        highlight.setTargeted(false, zone: zone)
        guard intake.canAcceptDrop else { return false }
        let providers = info.itemProviders(for: [.item])
        return intake.importItemProviders(providers, source: .drop, limitReachedMessage: limitReachedMessage)
    }
}

/// Visual ring drawn over a card, bar, or section while an accepted attachment drag hovers above it.
struct AttachmentDropHighlight: View {
    let active: Bool
    var cornerRadius: CGFloat = 16

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        ZStack {
            shape.fill(Color.accentColor.opacity(active ? 0.08 : 0))
            shape.strokeBorder(Color.accentColor.opacity(active ? 0.85 : 0), lineWidth: 2)
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
        .animation(.easeOut(duration: 0.14), value: active)
    }
}

extension View {
    /// Attaches a drop surface for images, videos, and files, driving `highlight` under `zone`.
    func attachmentDropSurface(
        intake: AttachmentIntake,
        highlight: DropHighlightState,
        zone: String = "surface",
        limitReachedMessage: String = BackendError.invalid("At most \(Wire.maxReplyAttachments) attachments per reply.").userMessage
    ) -> some View {
        onDrop(
            of: [.item],
            delegate: AttachmentSurfaceDropDelegate(
                intake: intake,
                highlight: highlight,
                zone: zone,
                limitReachedMessage: limitReachedMessage
            )
        )
        .background {
            if intake.requestID != nil { InboxDropTarget(.card(intake, highlight)) }
        }
    }

    /// Presents the shared "Could not attach" alert backed by an `AttachmentPreparationState`.
    func attachmentProblemAlert(for state: AttachmentPreparationState) -> some View {
        alert("Could not attach", isPresented: Binding(get: { state.problem != nil }, set: { if !$0 { state.problem = nil } })) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(state.problem ?? "")
        }
    }
}
