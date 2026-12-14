import SwiftUI
import WebKit

struct ExtensionChatView: View {
    @State private var retry = UUID()
    @State private var error: String?
    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                if let error {
                    HStack { Text(error).font(.footnote); Spacer(); Button("重试") { self.error = nil; retry = UUID() } }.padding()
                }
                ExtensionChatWebView(error: $error).id(retry)
            }.navigationTitle(BrandConfig.shared.displayName).navigationBarTitleDisplayMode(.inline)
        }
    }
}

private struct ExtensionChatWebView: UIViewRepresentable {
    @Binding var error: String?
    func makeCoordinator() -> Coordinator { Coordinator(error: $error) }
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
        let inputWorld = WKContentWorld.world(name: "BaifanStandby")
        controller.add(context.coordinator, contentWorld: inputWorld, name: "standbyInput")
        controller.add(context.coordinator, contentWorld: inputWorld, name: "keepworkAuthSync")
        let inputScript = "document.addEventListener('input', e => { if (e.isTrusted) window.webkit.messageHandlers.standbyInput.postMessage(null) }, true)"
        let authSyncScript = """
        (function(){
          var last = '';
          function sync(){
            try {
              var t = (window.localStorage && window.localStorage.getItem('token')) || '';
              if (t && t.length >= 16 && t !== last) {
                last = t;
                window.webkit.messageHandlers.keepworkAuthSync.postMessage(t);
              }
            } catch (e) {}
          }
          window.addEventListener('load', sync);
          window.addEventListener('focus', sync);
          document.addEventListener('visibilitychange', sync);
          setInterval(sync, 2500);
          sync();
        })();
        """
        controller.addUserScript(WKUserScript(source: inputScript, injectionTime: .atDocumentStart, forMainFrameOnly: false, in: inputWorld))
        controller.addUserScript(WKUserScript(source: authSyncScript, injectionTime: .atDocumentEnd, forMainFrameOnly: true, in: inputWorld))
        controller.addUserScript(WKUserScript(source: BrandConfig.shared.mobileBridgeConfigJS, injectionTime: .atDocumentStart, forMainFrameOnly: true))
        controller.addUserScript(WKUserScript(source: surfaceFilterScript, injectionTime: .atDocumentStart, forMainFrameOnly: true))
        controller.addUserScript(WKUserScript(source: script, injectionTime: .atDocumentStart, forMainFrameOnly: true))
        controller.addScriptMessageHandler(context.coordinator, contentWorld: .page, name: "keepworkMobileRpc")
        let view = WKWebView(frame: .zero, configuration: config)
        view.navigationDelegate = context.coordinator
        view.uiDelegate = context.coordinator
        view.allowsBackForwardNavigationGestures = true
        view.load(URLRequest(url: BrandConfig.shared.chatURL))
        return view
    }
    func updateUIView(_ uiView: WKWebView, context: Context) {}
    static func dismantleUIView(_ view: WKWebView, coordinator: Coordinator) {
        view.configuration.userContentController.removeScriptMessageHandler(forName: "keepworkMobileRpc", contentWorld: .page)
        view.configuration.userContentController.removeScriptMessageHandler(forName: "standbyInput", contentWorld: .world(name: "BaifanStandby"))
        view.configuration.userContentController.removeScriptMessageHandler(forName: "keepworkAuthSync", contentWorld: .world(name: "BaifanStandby"))
        view.navigationDelegate = nil
        view.uiDelegate = nil
    }

    @MainActor final class Coordinator: NSObject, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler, WKScriptMessageHandlerWithReply {
        @Binding var error: String?
        init(error: Binding<String?>) { _error = error }
        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            if message.name == "keepworkAuthSync" {
                let brand = BrandConfig.shared
                let origin = message.frameInfo.securityOrigin
                let originPortMatches = origin.port == brand.chatPort || (origin.port == 0 && brand.chatPort == 443)
                guard message.frameInfo.isMainFrame,
                      Self.trusted(message.webView?.url),
                      origin.protocol == "https",
                      origin.host == brand.chatHost,
                      originPortMatches,
                      let token = message.body as? String else { return }
                let clean = token.trimmingCharacters(in: .whitespacesAndNewlines)
                if clean.count >= 16 {
                    KeepworkAuthBridge.saveToken(clean)
                }
                return
            }
            NotificationCenter.default.post(name: PetStandby.webInput, object: nil)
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
            guard message.frameInfo.isMainFrame, Self.trusted(message.webView?.url), Self.trusted(message.frameInfo.request.url),
                  origin.protocol == "https", origin.host == brand.chatHost, originPortMatches,
                  let input = message.body as? String else { replyHandler(nil, "Untrusted frame"); return }
            Task {
                do { replyHandler(try await ExtensionRPC.shared.exchange(input), nil) }
                catch { replyHandler(nil, error.localizedDescription) }
            }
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
            let allowed = frame.isMainFrame && origin.protocol == "https"
                && origin.host == brand.chatHost && originPortMatches
                && Self.trusted(webView.url)
            decisionHandler(allowed ? .grant : .deny)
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
        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            guard Self.trusted(webView.url) else { return }
            webView.evaluateJavaScript("(function(){try{return window.localStorage.getItem('token')||'';}catch(e){return '';}})()") { value, _ in
                if let token = value as? String {
                    let clean = token.trimmingCharacters(in: .whitespacesAndNewlines)
                    if clean.count >= 16 {
                        KeepworkAuthBridge.saveToken(clean)
                    }
                }
            }
        }
        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError failure: Error) {
            if (failure as NSError).code != NSURLErrorCancelled { error = Self.userFacingError(failure) }
        }
        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError failure: Error) {
            if (failure as NSError).code != NSURLErrorCancelled { error = Self.userFacingError(failure) }
        }
    }
}
