import Foundation

/// Central brand configuration loaded from bundled `brand.config.json`
/// (copied at Xcode build time from repo root), with Info.plist and Baifan defaults.
struct BrandConfig: Sendable {
    static let shared: BrandConfig = BrandConfig.load()

    let displayName: String
    let displayNameEn: String
    let hideOriginInUi: Bool
    let urlScheme: String
    let chatURL: URL
    let chatOrigin: String
    let chatHost: String
    let chatPort: Int
    let chatNormalizedPath: String
    let authPopupHosts: [String]
    let authPopupPaths: [String]
    let apiBaseURL: String
    let apiDefaultModel: String
    let apiModelProtocol: String
    let speechEndpoint: String
    let realtimeProvider: String
    let realtimeProtocol: String
    let realtimeTicketBaseURL: String
    let realtimeStartPath: String
    let realtimeStopPath: String
    let realtimeWSURL: String
    let realtimeDefaultVoice: String
    let realtimeIdleSilenceWarnSecs: Int
    let realtimeIdleSilencePauseSecs: Int
    let realtimeMaxSessionMins: Int
    let appIconConfigURL: String
    let mdnsServiceType: String
    let mcpPort: Int
    let mcpServiceName: String
    let mcpRuntimeProduct: String
    let iosKeychainService: String

    private struct RawRoot: Decodable {
        struct Brand: Decodable {
            let displayName: String?
            let displayNameEn: String?
            let hideOriginInUi: Bool?
            let urlScheme: String?
        }
        struct Web: Decodable {
            let chatEntryUrl: String?
            let authPopupHosts: [String]?
            let authPopupPaths: [String]?
        }
        struct Api: Decodable {
            let defaultBaseUrl: String?
            let defaultModel: String?
            let modelProtocol: String?
        }
        struct RealtimeSpeech: Decodable {
            let provider: String?
            let `protocol`: String?
            let ticketBaseUrl: String?
            let startPath: String?
            let stopPath: String?
            let wsUrl: String?
            let defaultVoice: String?
            let idleSilenceWarnSecs: Int?
            let idleSilencePauseSecs: Int?
            let maxSessionMins: Int?
        }
        struct Speech: Decodable {
            let endpoint: String?
            let realtime: RealtimeSpeech?
        }
        struct Cdn: Decodable {
            let appIconConfigUrl: String?
        }
        struct Local: Decodable {
            let mcpPort: Int?
            let mcpServiceName: String?
            let mcpRuntimeProduct: String?
            let mdnsServiceType: String?
            let iosKeychainService: String?
        }
        let brand: Brand?
        let web: Web?
        let api: Api?
        let speech: Speech?
        let cdn: Cdn?
        let local: Local?
    }

    private static func load() -> BrandConfig {
        var raw: RawRoot?
        if let url = Bundle.main.url(forResource: "brand.config", withExtension: "json"),
           let data = try? Data(contentsOf: url) {
            raw = try? JSONDecoder().decode(RawRoot.self, from: data)
        }
        let info = Bundle.main.infoDictionary ?? [:]

        let displayName = raw?.brand?.displayName
            ?? (info["CFBundleDisplayName"] as? String)
            ?? "白饭军团"
        let displayNameEn = raw?.brand?.displayNameEn
            ?? "Baifan"
        let hideOriginInUi = raw?.brand?.hideOriginInUi
            ?? true
        let urlScheme = raw?.brand?.urlScheme
            ?? "baifan"
        let chatEntryRaw = raw?.web?.chatEntryUrl
            ?? (info["BaifanChatURL"] as? String)
            ?? "https://chat.baifan.app"
        let chatURL = URL(string: chatEntryRaw) ?? URL(string: "https://chat.baifan.app")!
        let comps = URLComponents(url: chatURL, resolvingAgainstBaseURL: false)
        let scheme = comps?.scheme ?? "https"
        let host = comps?.host ?? "chat.baifan.app"
        let defaultPort = (scheme == "http") ? 80 : 443
        let port = comps?.port ?? defaultPort
        let portSuffix = (port == defaultPort) ? "" : ":\(port)"
        let chatOrigin = "\(scheme)://\(host)\(portSuffix)"
        let rawPath = comps?.percentEncodedPath ?? ""
        let trimmedPath = rawPath.hasSuffix("/") ? String(rawPath.dropLast()) : rawPath
        let appIconConfigURL = raw?.cdn?.appIconConfigUrl
            ?? (info["BaifanAppIconConfigURL"] as? String)
            ?? "https://cdn.baifan.app/baifan/app-icon.json"
        let mdnsServiceType = raw?.local?.mdnsServiceType
            ?? (info["BaifanMdnsServiceType"] as? String)
            ?? "_baifan-relay._tcp"
        let mcpPort = raw?.local?.mcpPort
            ?? (info["BaifanMcpPort"] as? Int)
            ?? 8089
        let mcpServiceName = raw?.local?.mcpServiceName
            ?? (info["BaifanMcpServiceName"] as? String)
            ?? "keepwork-mcp"
        let mcpRuntimeProduct = raw?.local?.mcpRuntimeProduct
            ?? (info["BaifanMcpRuntimeProduct"] as? String)
            ?? "keepwork-mcp-runtime"
        let iosKeychainService = raw?.local?.iosKeychainService
            ?? (info["BaifanKeychainService"] as? String)
            ?? "com.baifan.mobile.relay-token"
        let authPopupHosts = raw?.web?.authPopupHosts
            ?? ["accounts.google.com", "open.weixin.qq.com", "appleid.apple.com"]
        let authPopupPaths = raw?.web?.authPopupPaths
            ?? ["/login", "/auth", "/oauth", "/sso", "/chat"]
        let apiBaseURL = raw?.api?.defaultBaseUrl
            ?? "https://api.baifan.app/v1"
        let apiDefaultModel = raw?.api?.defaultModel
            ?? "deepseek/deepseek-chat"
        let apiModelProtocol = raw?.api?.modelProtocol
            ?? "openai"
        let speechEndpoint = raw?.speech?.endpoint
            ?? "wss://rtc.baifan.app/speech?asr_format=pcm&asr_rate=16000"
        let rt = raw?.speech?.realtime
        let realtimeProvider = rt?.provider
            ?? "baifan-realtime-v1"
        let realtimeProtocol = rt?.protocol
            ?? "doubao-s2s3"
        let realtimeTicketBaseURL = rt?.ticketBaseUrl
            ?? apiBaseURL
        let realtimeStartPath = rt?.startPath
            ?? "/voice/realtime/start"
        let realtimeStopPath = rt?.stopPath
            ?? "/voice/realtime/stop"
        let realtimeWSURL = rt?.wsUrl
            ?? "wss://rtc.baifan.app/voice/v1/realtime"
        let realtimeDefaultVoice = rt?.defaultVoice
            ?? "zh_female_vv_jupiter_bigtts"
        let realtimeIdleSilenceWarnSecs = max(10, rt?.idleSilenceWarnSecs ?? 120)
        let realtimeIdleSilencePauseSecs = max(realtimeIdleSilenceWarnSecs + 1, rt?.idleSilencePauseSecs ?? 180)
        let realtimeMaxSessionMins = max(1, rt?.maxSessionMins ?? 30)

        return BrandConfig(
            displayName: displayName,
            displayNameEn: displayNameEn,
            hideOriginInUi: hideOriginInUi,
            urlScheme: urlScheme,
            chatURL: chatURL,
            chatOrigin: chatOrigin,
            chatHost: host,
            chatPort: port,
            chatNormalizedPath: trimmedPath,
            authPopupHosts: authPopupHosts,
            authPopupPaths: authPopupPaths,
            apiBaseURL: apiBaseURL,
            apiDefaultModel: apiDefaultModel,
            apiModelProtocol: apiModelProtocol,
            speechEndpoint: speechEndpoint,
            realtimeProvider: realtimeProvider,
            realtimeProtocol: realtimeProtocol,
            realtimeTicketBaseURL: realtimeTicketBaseURL,
            realtimeStartPath: realtimeStartPath,
            realtimeStopPath: realtimeStopPath,
            realtimeWSURL: realtimeWSURL,
            realtimeDefaultVoice: realtimeDefaultVoice,
            realtimeIdleSilenceWarnSecs: realtimeIdleSilenceWarnSecs,
            realtimeIdleSilencePauseSecs: realtimeIdleSilencePauseSecs,
            realtimeMaxSessionMins: realtimeMaxSessionMins,
            appIconConfigURL: appIconConfigURL,
            mdnsServiceType: mdnsServiceType,
            mcpPort: mcpPort,
            mcpServiceName: mcpServiceName,
            mcpRuntimeProduct: mcpRuntimeProduct,
            iosKeychainService: iosKeychainService
        )
    }

    func normalizedPath(_ raw: String) -> String {
        raw.hasSuffix("/") ? String(raw.dropLast()) : raw
    }

    func isAllowedAuthPopup(_ url: URL) -> Bool {
        guard let comps = URLComponents(url: url, resolvingAgainstBaseURL: false),
              comps.scheme?.lowercased() == "https",
              let host = comps.host?.lowercased(), !host.isEmpty else {
            return false
        }
        if authPopupHosts.contains(where: { $0.lowercased() == host }) {
            return true
        }
        if host == chatHost.lowercased() {
            let path = comps.path
            return authPopupPaths.contains(where: { path == $0 || path.hasPrefix($0 + "/") })
        }
        return false
    }

    var mobileBridgeConfigJS: String {
        let dict: [String: Any] = [
            "origin": chatOrigin,
            "pathname": chatNormalizedPath,
            "mcpPort": mcpPort,
            "serviceName": mcpServiceName,
            "runtimeProduct": mcpRuntimeProduct,
            "displayName": displayName,
            "displayNameEn": displayNameEn,
            "hideOriginInUi": hideOriginInUi,
        ]
        guard let data = try? JSONSerialization.data(withJSONObject: dict),
              let json = String(data: data, encoding: .utf8) else {
            return "window.__BAIFAN_MOBILE_BRIDGE__={};"
        }
        return "window.__BAIFAN_MOBILE_BRIDGE__=\(json);"
    }
}
