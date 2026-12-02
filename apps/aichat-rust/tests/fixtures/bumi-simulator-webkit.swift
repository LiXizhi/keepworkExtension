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
              webkit.messageHandlers.result.postMessage(event.data.bumiSimulator);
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
        webView.load(URLRequest(url: parent))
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
        case "bumi-simulator.html", "bumi-classroom-scene.js", "bumi-simulator-frame.js", "bumi-simulator-frame.css", "bumi-footstep.js":
            guard let raw = try? String(contentsOf: source.appendingPathComponent(file), encoding: .utf8) else {
                fail("Missing simulator fixture asset \(file)")
            }
            if file.hasSuffix(".html") {
                mime = "text/html"
                // Keep the production CSP. Omit remote tags so this test can
                // check the local adapter and its failure signal without a network.
                content = raw.split(separator: "\n").filter { line in
                    let tag = line.trimmingCharacters(in: .whitespaces)
                    return !((tag.hasPrefix("<script") || tag.hasPrefix("<link")) &&
                        tag.contains("https://cdn.keepwork.com"))
                }.joined(separator: "\n")
            } else {
                mime = file.hasSuffix(".js") ? "text/javascript" : "text/css"
                content = raw
            }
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
        let localAssetsLoaded = served.isSuperset(of: ["bumi-classroom-scene.js", "bumi-simulator-frame.js", "bumi-simulator-frame.css", "bumi-footstep.js"])
        guard let result = message.body as? String,
              ["menu-blocked", "greeting-ended", "footstep-ended"].contains(result)
                || (result == "unavailable" && (parent.scheme == "http" || localAssetsLoaded)) else {
            fail("Unexpected simulator result \(message.body). Served \(served.sorted())")
        }
        results.insert(result)
        if results.count == 4 { exit(0) }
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
