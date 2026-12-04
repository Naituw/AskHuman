/// Each composer and its selection bridge belong to the same request for the life of its card.
@MainActor
final class RequestAnnotationHosts {
    private var hosts: [String: AnnotationHost] = [:]
    var presentedEditor: AnnotationHost?

    subscript(id: String) -> AnnotationHost {
        if let host = hosts[id] { return host }
        let host = AnnotationHost()
        hosts[id] = host
        return host
    }

    func keep(_ ids: Set<String>) { hosts = hosts.filter { ids.contains($0.key) } }
}
