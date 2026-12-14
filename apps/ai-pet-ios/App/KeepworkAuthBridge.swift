import Foundation
import Security
import WebKit

/// Pluggable authentication & ticket issuer for native realtime voice sessions.
/// Selected dynamically from `BrandConfig.shared.realtimeProvider` so transition
/// builds (Keepwork cookies) and standalone Baifan builds (Keychain JWT) share
/// one engine without hardcoded domains.
protocol RealtimeAuthProvider: Sendable {
    var providerID: String { get }
    func resolveAccessToken() async -> String
    func startSession(
        token: String,
        taskID: String,
        roomID: String,
        voice: String,
        instructions: String
    ) async throws -> KeepworkAuthBridge.VoiceTicket
    func stopSession(token: String, taskID: String, roomID: String) async
}

/// Bridges brand-configured account authentication (Keychain JWT or WebView cookies)
/// to the configured realtime voice ticket API (`speech.realtime.startPath|stopPath`).
enum KeepworkAuthBridge {
    private static var keychainService: String {
        BrandConfig.shared.iosKeychainService + ".keepwork-jwt"
    }
    private static var baifanKeychainService: String {
        BrandConfig.shared.iosKeychainService + ".baifan-jwt"
    }
    private static let accountKey = "active-keepwork-token"
    private static let baifanAccountKey = "active-baifan-token"

    struct VoiceTicket: Sendable {
        let ticket: String
        let wsURL: URL
        let taskID: String
        let roomID: String
    }

    enum AuthError: LocalizedError {
        case missingToken
        case invalidEndpoint
        case serverRejected(String)

        var errorDescription: String? {
            switch self {
            case .missingToken:
                return "尚未检测到账号登录态，请先切到「聊天」页登录后再开启实时语音。"
            case .invalidEndpoint:
                return "无效的实时语音网关地址。"
            case .serverRejected(let msg):
                return msg
            }
        }
    }

    static func activeRealtimeProvider() -> any RealtimeAuthProvider {
        let provider = BrandConfig.shared.realtimeProvider.lowercased()
        if provider.hasPrefix("baifan") {
            return BaifanJwtAuthProvider()
        }
        return KeepworkCookieAuthProvider()
    }

    static func saveToken(_ token: String) {
        saveKeychainSecret(token, service: keychainService, account: accountKey)
    }

    static func readToken() -> String {
        readKeychainSecret(service: keychainService, account: accountKey)
    }

    static func clearToken() {
        deleteKeychainSecret(service: keychainService, account: accountKey)
    }

    static func saveBaifanToken(_ token: String) {
        saveKeychainSecret(token, service: baifanKeychainService, account: baifanAccountKey)
    }

    static func readBaifanToken() -> String {
        let dedicated = readKeychainSecret(service: baifanKeychainService, account: baifanAccountKey)
        return dedicated.isEmpty ? readToken() : dedicated
    }

    static func clearBaifanToken() {
        deleteKeychainSecret(service: baifanKeychainService, account: baifanAccountKey)
    }

    private static func saveKeychainSecret(_ token: String, service: String, account: String) {
        let trimmed = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let data = trimmed.data(using: .utf8) else { return }
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        SecItemDelete(query as CFDictionary)
        var add = query
        add[kSecValueData as String] = data
        add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        SecItemAdd(add as CFDictionary, nil)
    }

    private static func readKeychainSecret(service: String, account: String) -> String {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var out: AnyObject?
        guard SecItemCopyMatching(query as CFDictionary, &out) == errSecSuccess,
              let data = out as? Data,
              let value = String(data: data, encoding: .utf8) else {
            return ""
        }
        return value.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func deleteKeychainSecret(service: String, account: String) {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        SecItemDelete(query as CFDictionary)
    }

    /// Reads the active session JWT from WKWebsiteDataStore cookies scoped strictly
    /// to `BrandConfig.shared.chatHost` and caches it in Keychain.
    @MainActor
    static func syncTokenFromWebCookies() async -> String {
        let expectedHost = BrandConfig.shared.chatHost.lowercased()
        let cookies = await WKWebsiteDataStore.default().httpCookieStore.allCookies()
        for cookie in cookies {
            let domain = cookie.domain.trimmingCharacters(in: CharacterSet(charactersIn: ".")).lowercased()
            let name = cookie.name.lowercased()
            let hostMatches = !expectedHost.isEmpty
                && (expectedHost == domain || expectedHost.hasSuffix("." + domain))
            if hostMatches && (name == "token" || name == "keepwork_token" || name == "access_token") {
                let val = cookie.value.trimmingCharacters(in: .whitespacesAndNewlines)
                if val.count >= 16 {
                    saveToken(val)
                    return val
                }
            }
        }
        return readToken()
    }

    static func startDoubaoS2S3Session(
        token: String,
        taskID: String,
        roomID: String,
        voice: String,
        instructions: String
    ) async throws -> VoiceTicket {
        try await activeRealtimeProvider().startSession(
            token: token,
            taskID: taskID,
            roomID: roomID,
            voice: voice,
            instructions: instructions
        )
    }

    static func stopDoubaoS2S3Session(token: String, taskID: String, roomID: String) async {
        await activeRealtimeProvider().stopSession(token: token, taskID: taskID, roomID: roomID)
    }

    fileprivate static func requestTicket(
        token: String,
        taskID: String,
        roomID: String,
        voice: String,
        instructions: String
    ) async throws -> VoiceTicket {
        let cleanToken = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanToken.isEmpty else { throw AuthError.missingToken }

        let cfg = BrandConfig.shared
        let base = cfg.realtimeTicketBaseURL.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        let startPath = cfg.realtimeStartPath.hasPrefix("/") ? cfg.realtimeStartPath : "/" + cfg.realtimeStartPath
        guard let url = URL(string: base + startPath), url.scheme?.lowercased() == "https" else {
            throw AuthError.invalidEndpoint
        }

        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.timeoutInterval = 20
        req.setValue("Bearer \(cleanToken)", forHTTPHeaderField: "Authorization")
        req.setValue("application/json; charset=utf-8", forHTTPHeaderField: "Content-Type")
        req.setValue("no-store", forHTTPHeaderField: "Cache-Control")

        let payload: [String: Any] = [
            "mode": "s2s3",
            "protocol": cfg.realtimeProtocol,
            "taskId": taskID,
            "roomId": roomID,
            "config": [
                "voice": voice,
                "instructions": instructions,
            ],
        ]
        req.httpBody = try JSONSerialization.data(withJSONObject: payload)

        let (data, response) = try await URLSession.shared.data(for: req)
        guard let http = response as? HTTPURLResponse else {
            throw AuthError.serverRejected("实时语音开麦响应无效")
        }
        let jsonObj = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
        guard (200..<300).contains(http.statusCode) else {
            let errDict = jsonObj["error"] as? [String: Any]
            let msg = (errDict?["message"] as? String)
                ?? (jsonObj["message"] as? String)
                ?? "开启实时语音失败（HTTP \(http.statusCode)）"
            throw AuthError.serverRejected(msg)
        }
        let dataDict = (jsonObj["data"] as? [String: Any]) ?? jsonObj
        let ticket = (dataDict["ticket"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !ticket.isEmpty else {
            throw AuthError.serverRejected("服务端未签发有效的实时语音连接凭证（Ticket）")
        }
        let rawWS = (dataDict["wsUrl"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let fallbackWS = cfg.realtimeWSURL
        let wsBase = normalizeRealtimeWSURL(rawWS.isEmpty ? fallbackWS : rawWS)
        guard var comps = URLComponents(string: wsBase), comps.scheme == "wss" || comps.scheme == "ws" else {
            throw AuthError.invalidEndpoint
        }
        var items = comps.queryItems ?? []
        items.append(URLQueryItem(name: "ticket", value: ticket))
        items.append(URLQueryItem(name: "task_id", value: taskID))
        items.append(URLQueryItem(name: "session_init", value: "client"))
        if !voice.isEmpty {
            items.append(URLQueryItem(name: "voice", value: voice))
        }
        comps.queryItems = items
        guard let wsURL = comps.url else { throw AuthError.invalidEndpoint }
        return VoiceTicket(ticket: ticket, wsURL: wsURL, taskID: taskID, roomID: roomID)
    }

    fileprivate static func releaseTicket(token: String, taskID: String, roomID: String) async {
        let cleanToken = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanToken.isEmpty else { return }
        let cfg = BrandConfig.shared
        let base = cfg.realtimeTicketBaseURL.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        let stopPath = cfg.realtimeStopPath.hasPrefix("/") ? cfg.realtimeStopPath : "/" + cfg.realtimeStopPath
        guard let url = URL(string: base + stopPath), url.scheme?.lowercased() == "https" else { return }
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.timeoutInterval = 10
        req.setValue("Bearer \(cleanToken)", forHTTPHeaderField: "Authorization")
        req.setValue("application/json; charset=utf-8", forHTTPHeaderField: "Content-Type")
        req.httpBody = try? JSONSerialization.data(withJSONObject: [
            "roomId": roomID,
            "taskId": taskID,
            "mode": "s2s3",
        ])
        _ = try? await URLSession.shared.data(for: req)
    }

    static func normalizeRealtimeWSURL(_ raw: String) -> String {
        var s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if s.isEmpty {
            s = BrandConfig.shared.realtimeWSURL
        }
        if s.hasPrefix("https://") {
            s = "wss://" + s.dropFirst("https://".count)
        } else if s.hasPrefix("http://") {
            s = "ws://" + s.dropFirst("http://".count)
        }
        if !s.contains("/v1/realtime") && !s.hasSuffix("/s2s") && !s.hasSuffix("/dialogue") {
            while s.hasSuffix("/") { s.removeLast() }
            s += "/v1/realtime"
        }
        return s
    }
}

/// v0.1 transition provider: syncs session token from WebView cookies or Keychain.
struct KeepworkCookieAuthProvider: RealtimeAuthProvider {
    let providerID = "keepwork-doubao-s2s3"

    func resolveAccessToken() async -> String {
        await KeepworkAuthBridge.syncTokenFromWebCookies()
    }

    func startSession(
        token: String,
        taskID: String,
        roomID: String,
        voice: String,
        instructions: String
    ) async throws -> KeepworkAuthBridge.VoiceTicket {
        try await KeepworkAuthBridge.requestTicket(
            token: token,
            taskID: taskID,
            roomID: roomID,
            voice: voice,
            instructions: instructions
        )
    }

    func stopSession(token: String, taskID: String, roomID: String) async {
        await KeepworkAuthBridge.releaseTicket(token: token, taskID: taskID, roomID: roomID)
    }
}

/// Standalone Baifan provider: uses Keychain-stored Baifan JWT directly without cookie scraping.
struct BaifanJwtAuthProvider: RealtimeAuthProvider {
    let providerID = "baifan-realtime-v1"

    func resolveAccessToken() async -> String {
        KeepworkAuthBridge.readBaifanToken()
    }

    func startSession(
        token: String,
        taskID: String,
        roomID: String,
        voice: String,
        instructions: String
    ) async throws -> KeepworkAuthBridge.VoiceTicket {
        try await KeepworkAuthBridge.requestTicket(
            token: token,
            taskID: taskID,
            roomID: roomID,
            voice: voice,
            instructions: instructions
        )
    }

    func stopSession(token: String, taskID: String, roomID: String) async {
        await KeepworkAuthBridge.releaseTicket(token: token, taskID: taskID, roomID: roomID)
    }
}
