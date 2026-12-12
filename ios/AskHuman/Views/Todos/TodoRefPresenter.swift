import SwiftUI
import UIKit
import AHCore

/// Opens the page of a todo that a message links to, in a sheet over whatever is in front of the person
/// (docs/specs/todo-collaboration.md D7).
///
/// Like the question before a link leaves the message (`LinkPrompt`), it is presented from the controller that is in
/// front, not from the root: a message can be in a sheet of its own, and a sheet cannot be made from a screen that
/// already has one over it. The tabs are hosted apart, and a sheet made here has none of the environment of the screen the
/// link was tapped on, so it is handed the parts of it that the page needs.
@MainActor
enum TodoRefPresenter {
    static func show(macId: String, todoId: String, store: AppStore, links: LinkPresenter, launch: LaunchOptions) {
        guard let host = LinkPrompt.top() else { return }
        // The page of this todo is already in front: a link in it (or a second tap) opens nothing over it.
        if let front = host as? TodoPageController, front.macId == macId, front.todoId == todoId { return }
        let sheet = TodoDetailSheet(macId: macId, todoId: todoId)
            .environment(store)
            .environment(links)
            .environment(\.launchOptions, launch)
        let page = TodoPageController(macId: macId, todoId: todoId, rootView: AnyView(sheet))
        page.modalPresentationStyle = .pageSheet
        host.present(page, animated: true)
    }
}

/// The page of one todo, which knows whose it is.
private final class TodoPageController: UIHostingController<AnyView> {
    let macId: String
    let todoId: String

    init(macId: String, todoId: String, rootView: AnyView) {
        self.macId = macId
        self.todoId = todoId
        super.init(rootView: rootView)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }
}
