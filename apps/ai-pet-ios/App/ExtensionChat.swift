import SwiftUI
import WebKit
import AIPetCore

struct ExtensionChatView: View {
    var visible = true
    @Environment(\.scenePhase) private var phase
    @State private var retry = UUID()
    @State private var error: String?
    @State private var hasDocument = false
    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                if let error {
                    HStack { Text(error).font(.footnote); Spacer(); Button("重试") { self.error = nil; hasDocument = false; retry = UUID() } }.padding()
                }
                // Keep a committed document for its draft. Closing an initial load cancels that attempt.
                if visible || hasDocument {
                    ExtensionChatWebView(visible: visible && phase != .background, error: $error,
                                         committed: { hasDocument = true }).id(retry)
                }
            }.onChange(of: visible) { _, shown in
                if !shown && !hasDocument { error = nil }
            }.navigationTitle(BrandConfig.shared.displayName).navigationBarTitleDisplayMode(.inline)
        }
    }
}

private struct ExtensionChatWebView: UIViewRepresentable {
    private static let authWorld = WKContentWorld.world(name: "BaifanAuth")
    let visible: Bool
    @Binding var error: String?
    let committed: () -> Void
    func makeCoordinator() -> Coordinator { Coordinator(error: $error, visible: visible, committed: committed) }
    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        let controller = config.userContentController
        let bridgeURL = Bundle.main.url(forResource: "mobileMcpBridge", withExtension: "js")
        guard let bridgeURL, let script = try? String(contentsOf: bridgeURL, encoding: .utf8) else {
            let view = WKWebView(); view.loadHTMLString("缺少聊天连接脚本。",baseURL:nil); return view
        }
        let surfaceFilterURL = Bundle.main.url(forResource: "chatSurfaceFilter", withExtension: "js")
        guard let surfaceFilterURL, let surfaceFilterScript = try? String(contentsOf: surfaceFilterURL, encoding: .utf8) else {
            let view = WKWebView(); view.loadHTMLString("缺少聊天界面过滤脚本。",baseURL:nil); return view
        }
        controller.add(context.coordinator, contentWorld: Self.authWorld, name: "keepworkAuthSync")
        let authSyncScript = """
        (function(){
          var last = null;
          var epoch = '';
          var serial = 0;
          var observation = '';
          function sync(){
            try {
              var t = (window.localStorage && window.localStorage.getItem('token')) || '';
              if (epoch && (t.length >= 16 || !t) && t !== last) {
                last = t;
                observation = epoch + '-' + (++serial);
                window.webkit.messageHandlers.keepworkAuthSync.postMessage({epoch: epoch, token: t, observation: observation});
              }
            } catch (e) {}
          }
          window.addEventListener('load', sync);
          window.addEventListener('focus', sync);
          document.addEventListener('visibilitychange', sync);
          setInterval(sync, 2500);
          window.beginTrustedSync = function(id, once) {
            epoch = id;
            last = null;
            sync();
            if (once) epoch = '';
          };
          window.clearTrustedLogin = function(expected) {
            if (expected === observation && last && window.localStorage.getItem('token') === last) {
              window.localStorage.removeItem('token');
              window.location.reload();
            }
          };
        })();
        """
        controller.addUserScript(WKUserScript(source: authSyncScript, injectionTime: .atDocumentEnd, forMainFrameOnly: true, in: Self.authWorld))
        controller.addUserScript(WKUserScript(source: BrandConfig.shared.mobileBridgeConfigJS, injectionTime: .atDocumentStart, forMainFrameOnly: true))
        controller.addUserScript(WKUserScript(source: surfaceFilterScript, injectionTime: .atDocumentStart, forMainFrameOnly: true))
        controller.addUserScript(WKUserScript(source: script, injectionTime: .atDocumentStart, forMainFrameOnly: true))
        controller.addScriptMessageHandler(context.coordinator, contentWorld: .page, name: "keepworkMobileRpc")
        let view = WKWebView(frame: .zero, configuration: config)
        NotificationCenter.default.addObserver(context.coordinator, selector: #selector(Coordinator.loggedOut),
                                               name: .init("baifan.auth.logout"), object: nil)
        view.navigationDelegate = context.coordinator
        view.uiDelegate = context.coordinator
        context.coordinator.webView = view
        view.configuration.websiteDataStore.httpCookieStore.add(context.coordinator)
        view.allowsBackForwardNavigationGestures = true
        view.load(URLRequest(url: BrandConfig.shared.chatURL))
        return view
    }
    func updateUIView(_ uiView: WKWebView, context: Context) {
        context.coordinator.setVisible(visible)
    }
    static func dismantleUIView(_ view: WKWebView, coordinator: Coordinator) {
        view.configuration.userContentController.removeScriptMessageHandler(forName: "keepworkMobileRpc", contentWorld: .page)
        view.configuration.userContentController.removeScriptMessageHandler(forName: "keepworkAuthSync", contentWorld: Self.authWorld)
        view.configuration.websiteDataStore.httpCookieStore.remove(coordinator)
        coordinator.invalidateDocument()
        coordinator.releaseCapture()
        NotificationCenter.default.removeObserver(coordinator)
        coordinator.webView = nil
        view.navigationDelegate = nil
        view.uiDelegate = nil
        view.stopLoading()
    }

    @MainActor final class Coordinator: NSObject, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler, WKScriptMessageHandlerWithReply, WKHTTPCookieStoreObserver {
        @Binding var error: String?
        weak var webView: WKWebView?
        private var documentID: String?
        private var documentRevision: UUID?
        private var storageObservation: String?
        private var cookieRead: Task<Void, Never>?
        private var departureTimeout: Task<Void, Never>?
        private var visible: Bool
        private var loaded = false
        private var currentNavigation: WKNavigation?
        private let webOwner = UUID().uuidString
        private let committed: () -> Void
        init(error: Binding<String?>, visible: Bool, committed: @escaping () -> Void = {}) {
            self.committed = committed
            _error = error
            self.visible = visible
        }

        func setVisible(_ value: Bool) {
            guard visible != value else { return }
            visible = value
            if value { synchronizeDocument() }
            else {
                documentID = nil
                releaseCapture()
                // A logout may precede the next 2.5 s poll. Read once on departure.
                synchronizeDocument(departing: true)
            }
        }

        func invalidateDocument() {
            cookieRead?.cancel()
            departureTimeout?.cancel()
            KeepworkAuthBridge.abandonDocumentCheck(documentRevision)
            documentRevision = nil
            documentID = nil
            storageObservation = nil
        }

        func cookiesDidChange(in cookieStore: WKHTTPCookieStore) {
            guard visible, loaded, documentRevision == KeepworkAuthBridge.revision,
                  cookieStore === webView?.configuration.websiteDataStore.httpCookieStore,
                  KeepworkAuthBridge.needsCookieCheck else { return }
            synchronizeDocument()
        }

        @objc func loggedOut() {
            releaseCapture()
            let observation = storageObservation
            invalidateDocument()
            guard let observation, let webView, loaded, Self.trusted(webView.url) else { return }
            webView.callAsyncJavaScript("window.clearTrustedLogin(expected)", arguments: ["expected": observation],
                                        in: nil, in: ExtensionChatWebView.authWorld, completionHandler: nil)
        }
        func releaseCapture() {
            webView?.setMicrophoneCaptureState(.none, completionHandler: nil)
            webView?.setCameraCaptureState(.none, completionHandler: nil)
            VoiceArbiter.shared.release(mode: .dictation, ownerID: webOwner)
        }
        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            guard message.name == "keepworkAuthSync" else { return }
            let brand = BrandConfig.shared
            let origin = message.frameInfo.securityOrigin
            let originPortMatches = origin.port == brand.chatPort || (origin.port == 0 && brand.chatPort == 443)
            guard message.frameInfo.isMainFrame, let webView, message.webView === webView,
                  Self.trusted(webView.url), Self.trusted(message.frameInfo.request.url),
                  origin.protocol == "https", origin.host == brand.chatHost, originPortMatches,
                  let payload = message.body as? [String: String],
                  let documentID, payload["epoch"] == documentID,
                  let token = payload["token"], let observation = payload["observation"] else { return }
            guard let expected = documentRevision, expected == KeepworkAuthBridge.revision else { return }
            storageObservation = observation
            cookieRead?.cancel()
            if token.isEmpty && KeepworkAuthBridge.needsCookieCheck {
                cookieRead = Task { [weak self, weak webView] in
                    let cookie = await KeepworkAuthBridge.chatCookie()
                    guard !Task.isCancelled, let self, let webView, self.webView === webView,
                          self.documentID == documentID, Self.trusted(webView.url) else { return }
                    self.reconcile(cookie, fromStorage: false, expected: expected)
                }
            } else {
                reconcile(token, fromStorage: true, expected: expected)
            }
        }
        private func reconcile(_ token: String, fromStorage: Bool, expected: UUID) {
            guard expected == KeepworkAuthBridge.revision else { return }
            departureTimeout?.cancel()
            if !visible { documentID = nil }
            KeepworkAuthBridge.reconcileWebLogin(token, fromStorage: fromStorage, visible: visible, expected: expected)
            documentRevision = KeepworkAuthBridge.revision
            if visible && fromStorage && KeepworkAuthBridge.isRevoked(token) { loggedOut() }
        }

        static func trusted(_ url: URL?) -> Bool {
            let brand = BrandConfig.shared
            guard let url, let parts = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return false }
            let portMatches = (parts.port ?? 443) == brand.chatPort
            return parts.scheme == "https" && parts.host == brand.chatHost && portMatches
                && parts.user == nil && parts.password == nil
                && brand.normalizedPath(parts.percentEncodedPath) == brand.chatNormalizedPath
                && kw_chat_navigation_allowed(url.absoluteString) == 1
        }
        func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage,
                                   replyHandler: @escaping @MainActor @Sendable (Any?, String?) -> Void) {
            let brand = BrandConfig.shared
            let origin = message.frameInfo.securityOrigin
            let originPortMatches = origin.port == brand.chatPort || (origin.port == 0 && brand.chatPort == 443)
            guard visible, let webView, webView === message.webView, message.frameInfo.isMainFrame, Self.trusted(webView.url), Self.trusted(message.frameInfo.request.url),
                  origin.protocol == "https", origin.host == brand.chatHost, originPortMatches,
                  let input = message.body as? String else { replyHandler(nil, "Untrusted frame"); return }
            Task {
                guard visible, self.webView === webView, Self.trusted(webView.url) else {
                    replyHandler(nil, "Inactive document")
                    return
                }
                do { replyHandler(try await ExtensionRPC.shared.exchange(input), nil) }
                catch { replyHandler(nil, error.localizedDescription) }
            }
        }
        func webView(_ webView: WKWebView, decidePolicyFor navigationResponse: WKNavigationResponse,
                     decisionHandler: @escaping @MainActor @Sendable (WKNavigationResponsePolicy) -> Void) {
            if webView === self.webView, navigationResponse.isForMainFrame,
               let response = navigationResponse.response as? HTTPURLResponse,
               Self.trusted(response.url), (500...599).contains(response.statusCode) {
                currentNavigation = nil
                loaded = false
                invalidateDocument()
                releaseCapture()
                error = "网页暂不可用，请稍后重试。"
                decisionHandler(.cancel)
                return
            }
            decisionHandler(.allow)
        }
        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                     decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void) {
            if action.targetFrame?.isMainFrame == true || action.targetFrame == nil {
                guard let url = action.request.url,
                      kw_chat_navigation_allowed(url.absoluteString) == 1 || BrandConfig.shared.isAllowedAuthPopup(url) else {
                    decisionHandler(.cancel)
                    return
                }
            }
            decisionHandler(.allow)
        }
        func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                     for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
            if navigationAction.targetFrame == nil, let url = navigationAction.request.url,
               kw_chat_navigation_allowed(url.absoluteString) == 1 || BrandConfig.shared.isAllowedAuthPopup(url) {
                webView.load(navigationAction.request)
            }
            return nil
        }
        func webView(_ webView: WKWebView,
                     requestMediaCapturePermissionFor origin: WKSecurityOrigin,
                     initiatedByFrame frame: WKFrameInfo,
                     type: WKMediaCaptureType,
                     decisionHandler: @escaping @MainActor @Sendable (WKPermissionDecision) -> Void) {
            let brand = BrandConfig.shared
            let originPortMatches = origin.port == brand.chatPort || (origin.port == 0 && brand.chatPort == 443)
            let allowed = visible && webView === self.webView && UIApplication.shared.applicationState == .active
                && frame.isMainFrame && Self.trusted(frame.request.url) && origin.protocol == "https"
                && origin.host == brand.chatHost && originPortMatches
                && Self.trusted(webView.url)
            guard allowed else { decisionHandler(.deny); return }
            if type == .microphone || type == .cameraAndMicrophone {
                // A pending or cancelled main-frame navigation may still expose the previous URL.
                guard loaded else { decisionHandler(.deny); return }
                guard VoiceArbiter.shared.acquireDictation(ownerID: webOwner, pauseRealtimeIfActive: false,
                    onStopForRealtimeCall: { [weak self] in self?.releaseCapture() }) != .blockedByRealtimeCall else {
                    decisionHandler(.deny)
                    return
                }
            }
            decisionHandler(.grant)
        }
        private static func userFacingError(_ failure: Error) -> String {
            let brand = BrandConfig.shared
            let raw = failure.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            guard brand.hideOriginInUi else { return raw.isEmpty ? "暂时无法连接\(brand.displayName)，请检查网络后重试。" : raw }
            let lower = raw.lowercased()
            let host = brand.chatHost.lowercased()
            if raw.isEmpty || (!host.isEmpty && lower.contains(host)) || lower.contains("://") {
                return "暂时无法连接\(brand.displayName)，请检查网络后重试。"
            }
            return raw
        }
        func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
            currentNavigation = navigation
            loaded = false
            invalidateDocument()
            releaseCapture()
        }

        func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
            guard webView === self.webView, navigation === currentNavigation else { return }
            committed()
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            guard webView === self.webView, navigation === currentNavigation, Self.trusted(webView.url) else { return }
            error = nil
            loaded = true
            synchronizeDocument()
        }
        private func synchronizeDocument(departing: Bool = false) {
            guard visible || departing, loaded, let webView, Self.trusted(webView.url) else { return }
            if departing && documentRevision != KeepworkAuthBridge.revision { return }
            cookieRead?.cancel()
            departureTimeout?.cancel()
            let id = UUID().uuidString
            documentRevision = KeepworkAuthBridge.beginDocumentCheck(departing: departing)
            documentID = id
            if departing {
                // Do not keep sending as the prior user if the web process stops answering.
                departureTimeout = Task { [weak self] in
                    do { try await Task.sleep(for: .seconds(3)) } catch { return }
                    guard let self, self.documentID == id else { return }
                    self.invalidateDocument()
                }
            }
            // Initial read and later changes use the same isolated-world, main-frame gate.
            webView.evaluateJavaScript("window.beginTrustedSync('\(id)', \(departing))", in: nil,
                                       in: ExtensionChatWebView.authWorld, completionHandler: nil)
        }
        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError failure: Error) {
            guard webView === self.webView, navigation === currentNavigation else { return }
            if (failure as NSError).code != NSURLErrorCancelled { error = Self.userFacingError(failure) }
        }
        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError failure: Error) {
            guard webView === self.webView, navigation === currentNavigation else { return }
            if (failure as NSError).code != NSURLErrorCancelled { error = Self.userFacingError(failure) }
        }
    }
}
