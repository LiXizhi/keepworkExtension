import Foundation
import Security
import WebKit

/// Bridges Keepwork account authentication (synced from Chat WKWebView cookies or Keychain)
/// to Keepwork's Doubao S2S 3.0 Pro realtime voice ticket API (`/gpt/voiceChat/start|stop`).
enum KeepworkAuthBridge {
    private static var keychainService: String {
        BrandConfig.shared.iosKeychainService + ".keepwork-jwt"
    }
    private static let accountKey = "active-keepwork-token"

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
                return "尚未检测到 Keepwork 登录态，请先切到「聊天」页登录账号后再开启豆包实时语音。"
            case .invalidEndpoint:
                return "无效的实时语音网关地址。"
            case .serverRejected(let msg):
                return msg
            }
        }
    }

    static func saveToken(_ token: String) {
        let trimmed = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let data = trimmed.data(using: .utf8) else { return }
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: keychainService,
            kSecAttrAccount as String: accountKey,
        ]
        SecItemDelete(query as CFDictionary)
        var add = query
        add[kSecValueData as String] = data
        add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        SecItemAdd(add as CFDictionary, nil)
    }

    static func readToken() -> String {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: keychainService,
            kSecAttrAccount as String: accountKey,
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

    static func clearToken() {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: keychainService,
            kSecAttrAccount as String: accountKey,
        ]
        SecItemDelete(query as CFDictionary)
    }

    /// Reads the active Keepwork JWT from WKWebsiteDataStore cookies if present and caches it in Keychain.
    @MainActor
    static func syncTokenFromWebCookies() async -> String {
        let cookies = await WKWebsiteDataStore.default().httpCookieStore.allCookies()
        for cookie in cookies {
            let domain = cookie.domain.lowercased()
            let name = cookie.name.lowercased()
            if (domain.contains("keepwork.com") || domain.contains("baifan.app"))
                && (name == "token" || name == "keepwork_token" || name == "access_token") {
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
        let cleanToken = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanToken.isEmpty else { throw AuthError.missingToken }

        let base = BrandConfig.shared.apiBaseURL.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard let url = URL(string: base + "/gpt/voiceChat/start"), url.scheme?.lowercased() == "https" else {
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
            throw AuthError.serverRejected("豆包实时语音开麦响应无效")
        }
        let jsonObj = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
        guard (200..<300).contains(http.statusCode) else {
            let errDict = jsonObj["error"] as? [String: Any]
            let msg = (errDict?["message"] as? String)
                ?? (jsonObj["message"] as? String)
                ?? "开启豆包实时语音 3.0 Pro 失败（HTTP \(http.statusCode)）"
            throw AuthError.serverRejected(msg)
        }
        let dataDict = (jsonObj["data"] as? [String: Any]) ?? jsonObj
        let ticket = (dataDict["ticket"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !ticket.isEmpty else {
            throw AuthError.serverRejected("服务端未签发有效的 S2S 3.0 连接凭证（Ticket）")
        }
        let rawWS = (dataDict["wsUrl"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let wsBase = normalizeRealtimeWSURL(rawWS.isEmpty ? "wss://speechrtc.keepwork.com/voice/v1/realtime" : rawWS)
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

    static func stopDoubaoS2S3Session(token: String, taskID: String, roomID: String) async {
        let cleanToken = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanToken.isEmpty else { return }
        let base = BrandConfig.shared.apiBaseURL.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard let url = URL(string: base + "/gpt/voiceChat/stop"), url.scheme?.lowercased() == "https" else { return }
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

    private static func normalizeRealtimeWSURL(_ raw: String) -> String {
        var s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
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
