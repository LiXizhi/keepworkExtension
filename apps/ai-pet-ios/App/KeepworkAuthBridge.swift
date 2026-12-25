import Foundation
import AIPetCore
import CryptoKit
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

    @MainActor private(set) static var revision = UUID()
    @MainActor private static var pendingDeparture: UUID?
    private static var baifan: Bool { BrandConfig.shared.realtimeProvider.lowercased().hasPrefix("baifan") }
    private static var service: String { baifan ? baifanKeychainService : keychainService }
    private static var storageSourceKey: String { service + ".fromWebStorage" }
    private static var revokedKey: String { service + ".revoked" }
    private static var stored: String { baifan ? readBaifanToken() : readToken() }
    private static func fingerprint(_ token: String) -> String {
        Data(SHA256.hash(data: Data(token.utf8))).base64EncodedString()
    }
    static var currentToken: String {
        let token = stored
        return CompanionSessionPolicy.usable(token) && !isRevoked(token) ? token : ""
    }
    static func isRevoked(_ token: String) -> Bool {
        !token.isEmpty && UserDefaults.standard.string(forKey: revokedKey) == fingerprint(token)
    }

    /// A new trusted document supersedes all earlier document and cookie reads.
    @MainActor static func beginDocumentCheck(departing: Bool) -> UUID {
        revision = UUID()
        pendingDeparture = departing ? revision : nil
        return revision
    }

    @MainActor static func abandonDocumentCheck(_ expected: UUID?) {
        guard let expected, revision == expected else { return }
        let unverified = pendingDeparture == expected
        pendingDeparture = nil
        revision = UUID()
        if unverified { retireCredential(revoke: false) }
    }

    @MainActor static var needsCookieCheck: Bool {
        !baifan && !UserDefaults.standard.bool(forKey: storageSourceKey)
    }

    /// A hidden document may invalidate a stale identity, never install a new one.
    @MainActor static func reconcileWebLogin(_ token: String, fromStorage: Bool, visible: Bool, expected: UUID) {
        guard revision == expected, visible == (pendingDeparture == nil) else { return }
        pendingDeparture = nil
        let clean = token.trimmingCharacters(in: .whitespacesAndNewlines)
        // Standalone JWTs can be issued outside the web view. An empty page
        // must not revoke one unless that page previously supplied the login.
        if baifan && (!fromStorage || (clean.isEmpty && !UserDefaults.standard.bool(forKey: storageSourceKey))) { return }
        let previous = stored
        let valid = CompanionSessionPolicy.usable(clean) && !isRevoked(clean)
        if clean == previous && valid {
            if visible && fromStorage { UserDefaults.standard.set(true, forKey: storageSourceKey) }
            return
        }
        guard visible, valid else {
            // Never erase the replacement login from the website on a passive change.
            if !previous.isEmpty { retireCredential() }
            return
        }
        if baifan { saveBaifanToken(clean) } else { saveToken(clean) }
        guard stored == clean else { retireCredential(); return }
        UserDefaults.standard.set(fromStorage, forKey: storageSourceKey)
        revision = UUID()
        NotificationCenter.default.post(name: .init("baifan.auth.changed"), object: nil)
    }

    @MainActor private static func retireCredential(revoke: Bool = true) {
        let previous = stored
        revision = UUID()
        pendingDeparture = nil
        guard !previous.isEmpty else { return }
        if revoke { UserDefaults.standard.set(fingerprint(previous), forKey: revokedKey) }
        UserDefaults.standard.removeObject(forKey: storageSourceKey)
        if baifan { clearBaifanToken() } else { clearToken() }
        NotificationCenter.default.post(name: .init("baifan.auth.changed"), object: nil)
    }

    @MainActor static func signOut() {
        let previous = stored
        retireCredential()
        guard !previous.isEmpty else { return }
        NotificationCenter.default.post(name: .init("baifan.auth.logout"), object: nil)
        let epoch = revision
        Task {
            let store = WKWebsiteDataStore.default().httpCookieStore
            for cookie in await store.allCookies() where matchesChatCookie(cookie) && cookie.value == previous {
                guard epoch == revision else { return }
                await store.deleteCookie(cookie)
            }
        }
    }

    private static func matchesChatCookie(_ cookie: HTTPCookie) -> Bool {
        let domain = cookie.domain.trimmingCharacters(in: CharacterSet(charactersIn: ".")).lowercased()
        return domain == BrandConfig.shared.chatHost.lowercased() &&
            ["token", "keepwork_token", "access_token"].contains(cookie.name.lowercased())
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
        readKeychainSecret(service: baifanKeychainService, account: baifanAccountKey)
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
        let attributes: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        ]
        if SecItemUpdate(query as CFDictionary, attributes as CFDictionary) == errSecItemNotFound {
            SecItemAdd(query.merging(attributes) { _, new in new } as CFDictionary, nil)
        }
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

    @MainActor static func chatCookie() async -> String {
        guard !baifan else { return "" }
        let cookies = await WKWebsiteDataStore.default().httpCookieStore.allCookies()
        let tokens = Set(cookies.filter(matchesChatCookie).map(\.value).filter { CompanionSessionPolicy.usable($0) })
        return tokens.count == 1 ? tokens.first ?? "" : ""
    }

    /// Native requests may verify a saved cookie but cannot adopt a different
    /// identity. Only a visible, verified chat document can authorize that change.
    @MainActor static func syncTokenFromWebCookies() async -> String {
        guard pendingDeparture == nil else { return "" }
        let previous = currentToken
        guard needsCookieCheck, !previous.isEmpty else { return previous }
        let epoch = revision
        let cookie = await chatCookie()
        guard revision == epoch, !Task.isCancelled else { return "" }
        if cookie != previous {
            retireCredential()
            return ""
        }
        return currentToken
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
