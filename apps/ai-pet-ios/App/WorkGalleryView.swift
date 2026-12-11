import SwiftUI
import WebKit

struct WorkGalleryView: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Group {
                if let page = Bundle.main.url(forResource: "work-actions", withExtension: "html", subdirectory: "CloudWorkGallery/docs") {
                    CloudGalleryPage(page: page)
                } else {
                    ContentUnavailableView("图册资源缺失", systemImage: "photo.on.rectangle.angled")
                }
            }
            .navigationTitle("工作动作图册")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("完成") { dismiss() } } }
        }
    }
}

private struct CloudGalleryPage: UIViewRepresentable {
    let page: URL

    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.setURLSchemeHandler(SceneSchemeHandler(), forURLScheme: "kwpet")
        let view = WKWebView(frame: .zero, configuration: config)
        view.loadFileURL(page, allowingReadAccessTo: page.deletingLastPathComponent())
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {}
}

@MainActor
private final class SceneSchemeHandler: NSObject, WKURLSchemeHandler {
    private var running: [ObjectIdentifier: Task<Void, Never>] = [:]

    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        let key = ObjectIdentifier(task)
        guard let url = task.request.url, url.host == "cache", url.pathComponents.count == 3,
              url.pathComponents[1] == "scenes", url.pathExtension == "webp" else {
            task.didFailWithError(URLError(.unsupportedURL))
            return
        }
        let digest = url.deletingPathExtension().lastPathComponent
        running[key] = Task {
            defer { running.removeValue(forKey: key) }
            do {
                let data = try await SceneCache.shared.read(digest)
                try Task.checkCancellation()
                task.didReceive(URLResponse(url: url, mimeType: "image/webp", expectedContentLength: data.count, textEncodingName: nil))
                task.didReceive(data)
                task.didFinish()
            } catch {
                if !Task.isCancelled { task.didFailWithError(error) }
            }
        }
    }

    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {
        running.removeValue(forKey: ObjectIdentifier(task))?.cancel()
    }
}

private final class SceneRedirectPolicy: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        let source = task.originalRequest?.url?.host
        let destination = request.url?.host
        let approved = source == destination || (source == "github.com" && destination == "release-assets.githubusercontent.com")
        completionHandler(approved && request.url?.scheme == "https" ? request : nil)
    }
}

private actor SceneCache {
    static let shared = SceneCache()
    private let directory = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("KeepworkWorkScenes", isDirectory: true)
    private let quota = 64 * 1024 * 1024
    private let sources: [String: String]
    private var pending: [String: Task<Data, Error>] = [:]
    private let session: URLSession

    init() {
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.httpCookieStorage = nil
        config.timeoutIntervalForRequest = 30
        config.timeoutIntervalForResource = 60
        session = URLSession(configuration: config, delegate: SceneRedirectPolicy(), delegateQueue: nil)
        if let manifest = Bundle.main.url(forResource: "scene-cloud", withExtension: "json", subdirectory: "CloudWorkGallery/docs"),
           let data = try? Data(contentsOf: manifest), let map = try? JSONDecoder().decode([String: String].self, from: data) {
            sources = map
        } else { sources = [:] }
    }

    func read(_ digest: String) async throws -> Data {
        guard digest.utf8.count == 64, digest.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }),
              let source = sources[digest].flatMap(URL.init(string:)), source.scheme == "https" else {
            throw URLError(.unsupportedURL)
        }
        let file = directory.appendingPathComponent(digest + ".webp")
        if kw_scene_verify(file.path, digest) == 1, let data = try? Data(contentsOf: file) {
            try? FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: file.path)
            return data
        }
        if let task = pending[digest] { return try await task.value }
        let task = Task { try await download(source, digest: digest, file: file) }
        pending[digest] = task
        defer { pending.removeValue(forKey: digest) }
        return try await task.value
    }

    private func download(_ source: URL, digest: String, file: URL) async throws -> Data {
        let (temp, response) = try await session.download(from: source)
        defer { try? FileManager.default.removeItem(at: temp) }
        guard let http = response as? HTTPURLResponse, http.url?.scheme == "https", http.statusCode == 200,
              let size = try temp.resourceValues(forKeys: [.fileSizeKey]).fileSize, size > 0, size <= 8 * 1024 * 1024,
              kw_scene_verify(temp.path, digest) == 1 else { throw URLError(.cannotDecodeContentData) }
        let data = try Data(contentsOf: temp)
        let fm = FileManager.default
        try fm.createDirectory(at: directory, withIntermediateDirectories: true)
        try data.write(to: file, options: .atomic)
        try trim(protecting: file)
        return data
    }

    private func trim(protecting file: URL) throws {
        let fm = FileManager.default
        let urls = try fm.contentsOfDirectory(at: directory, includingPropertiesForKeys: [.fileSizeKey, .contentModificationDateKey], options: [.skipsHiddenFiles])
        let entries = try urls.map { url in
            let values = try url.resourceValues(forKeys: [.fileSizeKey, .contentModificationDateKey])
            return (url, values.fileSize ?? 0, values.contentModificationDate ?? .distantPast)
        }
        var used = entries.reduce(0) { $0 + $1.1 }
        for entry in entries.sorted(by: { $0.2 < $1.2 }) where used > quota && entry.0 != file {
            try fm.removeItem(at: entry.0)
            used -= entry.1
        }
    }
}
