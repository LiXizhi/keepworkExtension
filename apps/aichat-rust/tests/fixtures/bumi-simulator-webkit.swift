import Cocoa
import WebKit

@MainActor
final class SimulatorFixture: NSObject, NSApplicationDelegate, WKURLSchemeHandler, WKScriptMessageHandler {
    private let source = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
    private let parent = URL(string: CommandLine.arguments.dropFirst(2).first ?? "tauri://localhost/index.html")!
    private var webView: WKWebView!
    private var window: NSWindow!
    private var served: Set<String> = []
    private var results: Set<String> = []
    private let expected: Set<String> = ["ready", "menu-blocked", "greeting-ended", "footstep-ended"]

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApplication.shared.setActivationPolicy(.prohibited)
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.mediaTypesRequiringUserActionForPlayback = []
        config.setURLSchemeHandler(self, forURLScheme: "tauri")
        config.userContentController.add(self, name: "result")
        config.userContentController.addUserScript(WKUserScript(source: """
        if (window === window.top) {
          window.addEventListener('message', event => {
            if (event.source === document.querySelector('iframe')?.contentWindow && event.origin === 'null') {
              const state = event.data?.bumiSimulator;
              if (state === 'layout-request') {
                event.source.postMessage({ bumiSimulator: 'layout-load', layout: null }, '*');
              } else if (['ready', 'missing-assets', 'unavailable', 'no-webgl'].includes(state)) {
                webkit.messageHandlers.result.postMessage(state);
              }
            }
          });
        } else {
          document.addEventListener('DOMContentLoaded', () => {
            const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, button: 2 });
            document.getElementById('simulator-mount').dispatchEvent(event);
            webkit.messageHandlers.result.postMessage(event.defaultPrevented ? 'menu-blocked' : 'menu-allowed');
            const result = webkit.messageHandlers.result;
            const greeting = document.getElementById('bumi-greeting');
            greeting.muted = true;
            greeting.addEventListener('ended', () => result.postMessage('greeting-ended'));
            greeting.play().catch(error => result.postMessage(error.message));

            const start = AudioBufferSourceNode.prototype.start;
            AudioBufferSourceNode.prototype.start = function(...args) {
              if (!this.buffer?.length) throw new Error('Footstep buffer was not decoded');
              const mute = this.context.createGain();
              mute.gain.value = 0;
              this.disconnect();
              this.connect(mute).connect(this.context.destination);
              this.addEventListener('ended', () => result.postMessage('footstep-ended'), { once: true });
              return start.apply(this, args);
            };
            void (async () => {
              const footstep = window.createBumiFootstepAudio();
              await Promise.all([footstep.ready, footstep.resume()]);
              if (!footstep.play()) throw new Error('Footstep playback did not start');
            })().catch(error => result.postMessage(error.message));
          });
        }
        """, injectionTime: .atDocumentStart, forMainFrameOnly: false))
        webView = WKWebView(frame: NSRect(x: 0, y: 0, width: 680, height: 480), configuration: config)
        window = NSWindow(contentRect: webView.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.contentView = webView
        let rulePath = URL(fileURLWithPath: CommandLine.arguments[0]).deletingLastPathComponent()
        let ruleStore = WKContentRuleListStore(url: rulePath)!
        let blockRemote = #"[{"trigger":{"url-filter":"^https://"},"action":{"type":"block"}}]"#
        ruleStore.compileContentRuleList(forIdentifier: "offline-classroom", encodedContentRuleList: blockRemote) { rule, error in
            guard let rule else { self.fail("Could not disable remote resources: \(String(describing: error))") }
            config.userContentController.add(rule)
            self.webView.load(URLRequest(url: self.parent))
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 10) {
            self.fail("Timed out waiting for simulator. Results \(self.results.sorted()). Served \(self.served.sorted())")
        }
    }

    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        guard let url = task.request.url, url.host == "localhost" else {
            task.didFailWithError(URLError(.badURL))
            return
        }
        let file = url.lastPathComponent
        if file == "bumi-greeting.mp3" {
            guard let audio = try? Data(contentsOf: source.appendingPathComponent(file)) else {
                fail("Missing bundled audio \(file)")
            }
            served.insert(file)
            task.didReceive(URLResponse(url: url, mimeType: "audio/mpeg", expectedContentLength: audio.count, textEncodingName: nil))
            task.didReceive(audio)
            task.didFinish()
            return
        }
        let mime: String
        let content: String
        switch file {
        case "index.html":
            mime = "text/html"
            content = """
            <!doctype html><meta http-equiv="Content-Security-Policy" content="frame-src 'self'">
            <iframe sandbox="allow-scripts" src="./bumi-simulator.html" title="Classroom"></iframe>
            """
        case "bumi-simulator.html", "bumi-classroom-scene.js", "bumi-sandbox.js", "bumi-simulator-frame.js", "bumi-simulator-frame.css", "bumi-footstep.js",
             "bumi-course.css", "bumi-three-r128.min.js", "bumi-orbit-controls-r128.js":
            guard let raw = try? String(contentsOf: source.appendingPathComponent(file), encoding: .utf8) else {
                fail("Missing simulator fixture asset \(file)")
            }
            switch url.pathExtension {
            case "html": mime = "text/html"
            case "js": mime = "text/javascript"
            default: mime = "text/css"
            }
            content = raw
        default:
            task.didFailWithError(URLError(.fileDoesNotExist))
            return
        }
        served.insert(file)
        let response = HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: [
            "Content-Type": "\(mime); charset=utf-8", "Access-Control-Allow-Origin": "*",
        ])!
        task.didReceive(response)
        task.didReceive(Data(content.utf8))
        task.didFinish()
    }

    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}

    func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let result = message.body as? String, expected.contains(result) else {
            fail("Unexpected simulator result \(message.body). Served \(served.sorted())")
        }
        results.insert(result)
        if results == expected { exit(0) }
    }

    private func fail(_ reason: String) -> Never {
        FileHandle.standardError.write(Data("\(reason)\n".utf8))
        exit(1)
    }
}

@main struct Main {
    static func main() {
        let delegate = SimulatorFixture()
        NSApplication.shared.delegate = delegate
        NSApplication.shared.run()
    }
}
