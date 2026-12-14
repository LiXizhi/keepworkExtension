import ActivityKit
import CryptoKit
import Foundation
import Security
import SwiftUI
import UIKit
import AIPetCore

struct RelayHostProfile: Identifiable, Codable, Equatable, Sendable {
    let id: String
    var label: String
    var baseURLString: String
    var certSha256: String?
    var deviceId: String?
    var fallbackURLString: String?
    var tunnelURLString: String?

    init(id: String, label: String, baseURLString: String,
         certSha256: String? = nil, deviceId: String? = nil,
         fallbackURLString: String? = nil, tunnelURLString: String? = nil) {
        self.id = id
        self.label = label
        self.baseURLString = baseURLString
        let cleanPin = RelayURLValidator.normalizeSHA256(certSha256)
        self.certSha256 = cleanPin.isEmpty ? nil : cleanPin
        let cleanDev = deviceId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.deviceId = cleanDev.isEmpty ? nil : cleanDev
        if let rawFallback = fallbackURLString, let normalized = RelayURLValidator.normalizeHTTPS(rawFallback) {
            self.fallbackURLString = normalized.absoluteString
        } else {
            self.fallbackURLString = nil
        }
        if let rawTunnel = tunnelURLString, let normalized = RelayURLValidator.normalizeHTTPS(rawTunnel) {
            self.tunnelURLString = normalized.absoluteString
        } else {
            self.tunnelURLString = nil
        }
    }

    var normalizedPin: String {
        RelayURLValidator.normalizeSHA256(certSha256)
    }

    var isPinnedLan: Bool {
        normalizedPin.count == 64
    }

    var shortPin: String {
        let pin = normalizedPin
        guard pin.count == 64 else { return "" }
        return "\(pin.prefix(8))…\(pin.suffix(6))"
    }
}

struct RelayError: LocalizedError, Sendable {
    let message: String
    let statusCode: Int
    let code: String
    let acceptanceUnknown: Bool

    var errorDescription: String? { message }
}

private enum RelayKeychain {
    private static var service: String { BrandConfig.shared.iosKeychainService }

    static func read(account: String) -> String {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var result: AnyObject?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        guard status == errSecSuccess, let data = result as? Data,
              let value = String(data: data, encoding: .utf8) else {
            return ""
        }
        return value
    }

    static func save(_ token: String, account: String) {
        let data = Data(token.utf8)
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        let attributes: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        let status = SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
        if status == errSecItemNotFound {
            var add = query
            add[kSecValueData as String] = data
            add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            _ = SecItemAdd(add as CFDictionary, nil)
        }
    }

    static func delete(account: String) {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        _ = SecItemDelete(query as CFDictionary)
    }
}

@MainActor
final class RelayHostStore {
    private let defaults = UserDefaults.standard
    private let hostsKey = "kw.mobileRelay.hosts.v1"
    private let activeHostKey = "kw.mobileRelay.activeHost.v1"
    private let roleKey = "kw.mobileRelay.role.v1"
    private let islandSyncKey = "kw.mobileRelay.islandSync.v1"

    func loadHosts() -> [RelayHostProfile] {
        guard let data = defaults.data(forKey: hostsKey),
              let decoded = try? JSONDecoder().decode([RelayHostProfile].self, from: data) else {
            return []
        }
        return decoded
    }

    func activeHost() -> RelayHostProfile? {
        let all = loadHosts()
        guard !all.isEmpty else { return nil }
        let wanted = defaults.string(forKey: activeHostKey) ?? ""
        return all.first { $0.id == wanted } ?? all.first
    }

    func token(for hostID: String) -> String {
        RelayKeychain.read(account: hostID)
    }

    @discardableResult
    func saveHost(existingID: String?, label: String, baseURL: String, token: String) throws -> RelayHostProfile {
        guard let normalized = RelayURLValidator.normalizeHTTPS(baseURL) else {
            throw RelayError(message: "请输入合法的 https:// 中继地址（不允许明文 http 或内嵌凭据）", statusCode: 0, code: "INVALID_URL", acceptanceUnknown: false)
        }
        var preservedPin: String?
        var preservedDeviceId: String?
        var preservedFallback: String?
        var preservedTunnel: String?
        if let existingID, !existingID.isEmpty,
           let existing = loadHosts().first(where: { $0.id == existingID }),
           existing.baseURLString == normalized.absoluteString {
            preservedPin = existing.certSha256
            preservedDeviceId = existing.deviceId
            preservedFallback = existing.fallbackURLString
            preservedTunnel = existing.tunnelURLString
        }
        return try saveHostWithPin(
            existingID: existingID,
            label: label,
            baseURL: normalized.absoluteString,
            token: token,
            certSha256: preservedPin,
            deviceId: preservedDeviceId,
            fallbackURLString: preservedFallback,
            tunnelURLString: preservedTunnel
        )
    }

    @discardableResult
    func saveHostWithPin(existingID: String?, label: String, baseURL: String, token: String,
                         certSha256: String?, deviceId: String?, fallbackURLString: String?,
                         tunnelURLString: String? = nil) throws -> RelayHostProfile {
        guard let normalized = RelayURLValidator.normalizeHTTPS(baseURL) else {
            throw RelayError(message: "请输入合法的 https:// 中继地址（不允许明文 http 或内嵌凭据）", statusCode: 0, code: "INVALID_URL", acceptanceUnknown: false)
        }
        let cleanToken = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard cleanToken.count >= 24 else {
            throw RelayError(message: "配对 Token 长度至少 24 位", statusCode: 0, code: "INVALID_TOKEN", acceptanceUnknown: false)
        }
        let cleanLabel = label.trimmingCharacters(in: .whitespacesAndNewlines)
        let id = (existingID?.isEmpty == false) ? existingID! : "host-" + UUID().uuidString.prefix(8).lowercased()
        let profile = RelayHostProfile(
            id: id,
            label: cleanLabel.isEmpty ? (normalized.host ?? "远程电脑") : cleanLabel,
            baseURLString: normalized.absoluteString,
            certSha256: certSha256,
            deviceId: deviceId,
            fallbackURLString: fallbackURLString,
            tunnelURLString: tunnelURLString
        )
        var all = loadHosts()
        if let idx = all.firstIndex(where: { $0.id == id }) {
            all[idx] = profile
        } else {
            all.append(profile)
        }
        persistHosts(all, activeID: id)
        RelayKeychain.save(cleanToken, account: id)
        return profile
    }

    func findByDeviceId(_ deviceId: String) -> RelayHostProfile? {
        let clean = deviceId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return nil }
        return loadHosts().first { $0.deviceId == clean }
    }

    @discardableResult
    func savePairedHost(label: String, baseURL: String, token: String,
                        certSha256: String, deviceId: String, fallbackURLString: String?,
                        tunnelURLString: String? = nil) throws -> RelayHostProfile {
        let cleanPin = RelayURLValidator.normalizeSHA256(certSha256)
        guard !cleanPin.isEmpty else {
            throw RelayError(message: "缺少合法的 Mac 证书指纹", statusCode: 0, code: "INVALID_CERT_PIN", acceptanceUnknown: false)
        }
        let existingID = findByDeviceId(deviceId)?.id
        return try saveHostWithPin(
            existingID: existingID,
            label: label,
            baseURL: baseURL,
            token: token,
            certSha256: cleanPin,
            deviceId: deviceId,
            fallbackURLString: fallbackURLString,
            tunnelURLString: tunnelURLString
        )
    }

    @discardableResult
    func updateHostEndpoints(hostID: String, fallbackURLString: String?, tunnelURLString: String?) -> RelayHostProfile? {
        var all = loadHosts()
        guard let idx = all.firstIndex(where: { $0.id == hostID }) else { return nil }
        var updated = all[idx]
        var changed = false
        if let rawFallback = fallbackURLString, let norm = RelayURLValidator.normalizeHTTPS(rawFallback),
           updated.fallbackURLString != norm.absoluteString {
            updated.fallbackURLString = norm.absoluteString
            changed = true
        }
        if let rawTunnel = tunnelURLString, let norm = RelayURLValidator.normalizeHTTPS(rawTunnel),
           updated.tunnelURLString != norm.absoluteString {
            updated.tunnelURLString = norm.absoluteString
            changed = true
        }
        guard changed else { return updated }
        all[idx] = updated
        let currentActive = defaults.string(forKey: activeHostKey) ?? ""
        persistHosts(all, activeID: currentActive.isEmpty ? updated.id : currentActive)
        return updated
    }

    /// Refreshes a paired Mac's DHCP LAN IP only when both deviceId and pinned certSha256 match.
    @discardableResult
    func updateLanURL(deviceId: String, newBaseURL: String, certSha256: String) -> RelayHostProfile? {
        let cleanDev = deviceId.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanPin = RelayURLValidator.normalizeSHA256(certSha256)
        guard !cleanDev.isEmpty, !cleanPin.isEmpty,
              let normalized = RelayURLValidator.normalizeHTTPS(newBaseURL) else {
            return nil
        }
        var all = loadHosts()
        guard let idx = all.firstIndex(where: { $0.deviceId == cleanDev && $0.normalizedPin == cleanPin }) else {
            return nil
        }
        if all[idx].baseURLString == normalized.absoluteString {
            return all[idx]
        }
        var updated = all[idx]
        updated.baseURLString = normalized.absoluteString
        all[idx] = updated
        let currentActive = defaults.string(forKey: activeHostKey) ?? ""
        persistHosts(all, activeID: currentActive.isEmpty ? updated.id : currentActive)
        return updated
    }

    func removeHost(id: String) {
        let remaining = loadHosts().filter { $0.id != id }
        RelayKeychain.delete(account: id)
        persistHosts(remaining, activeID: remaining.first?.id ?? "")
    }

    func setActiveHost(id: String) {
        defaults.set(id, forKey: activeHostKey)
    }

    private func persistHosts(_ hosts: [RelayHostProfile], activeID: String) {
        if let data = try? JSONEncoder().encode(hosts) {
            defaults.set(data, forKey: hostsKey)
        }
        defaults.set(activeID, forKey: activeHostKey)
    }

    var roleID: String {
        get {
            let stored = defaults.string(forKey: roleKey) ?? "gpt"
            return FeiyuRole.find(stored) != nil ? stored : "gpt"
        }
        set { defaults.set(newValue, forKey: roleKey) }
    }

    var islandSyncEnabled: Bool {
        get { defaults.bool(forKey: islandSyncKey) }
        set { defaults.set(newValue, forKey: islandSyncKey) }
    }

    func workspaceID(for hostID: String) -> String {
        defaults.string(forKey: "kw.mobileRelay.ws.\(hostID)") ?? ""
    }

    func setWorkspaceID(_ ws: String, for hostID: String) {
        defaults.set(ws, forKey: "kw.mobileRelay.ws.\(hostID)")
    }

    func backendOverride(hostID: String, roleID: String) -> String {
        defaults.string(forKey: "kw.mobileRelay.be.\(hostID).\(roleID)") ?? ""
    }

    func setBackendOverride(_ backend: String, hostID: String, roleID: String) {
        let key = "kw.mobileRelay.be.\(hostID).\(roleID)"
        if backend.isEmpty { defaults.removeObject(forKey: key) }
        else { defaults.set(backend, forKey: key) }
    }

    struct SessionBinding: Codable {
        var conversationID: String
        var sessionID: String
    }

    func sessionBinding(hostID: String, roleID: String, backend: String, workspaceID: String) -> SessionBinding {
        let key = "kw.mobileRelay.sess.\(hostID).\(roleID).\(backend).\(workspaceID)"
        if let data = defaults.data(forKey: key),
           let decoded = try? JSONDecoder().decode(SessionBinding.self, from: data),
           !decoded.conversationID.isEmpty {
            return decoded
        }
        let fresh = SessionBinding(conversationID: newConversationID(roleID: roleID), sessionID: "")
        saveSessionBinding(fresh, hostID: hostID, roleID: roleID, backend: backend, workspaceID: workspaceID)
        return fresh
    }

    func saveSessionBinding(_ binding: SessionBinding, hostID: String, roleID: String, backend: String, workspaceID: String) {
        let key = "kw.mobileRelay.sess.\(hostID).\(roleID).\(backend).\(workspaceID)"
        if let data = try? JSONEncoder().encode(binding) {
            defaults.set(data, forKey: key)
        }
    }

    func resetSession(hostID: String, roleID: String, backend: String, workspaceID: String) -> SessionBinding {
        let fresh = SessionBinding(conversationID: newConversationID(roleID: roleID), sessionID: "")
        saveSessionBinding(fresh, hostID: hostID, roleID: roleID, backend: backend, workspaceID: workspaceID)
        return fresh
    }

    private func newConversationID(roleID: String) -> String {
        let clean = roleID.filter { $0.isASCII && ($0.isLetter || $0.isNumber) }
        let suffix = UUID().uuidString.replacingOccurrences(of: "-", with: "").prefix(12).lowercased()
        return "mobile-\(clean.isEmpty ? "pet" : clean)-\(suffix)"
    }
}

private final class RelayNoRedirectDelegate: NSObject, URLSessionTaskDelegate, Sendable {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        // Never forward Bearer pairing tokens across HTTP redirects.
        completionHandler(nil)
    }
}

/// Strict leaf-certificate SHA-256 pinning delegate for same-Wi-Fi self-signed LAN TLS.
/// Validates certificate validity dates + constant-time SHA-256 match and never falls back to TrustAll.
private final class PinnedLanSessionDelegate: NSObject, URLSessionDelegate, URLSessionTaskDelegate, Sendable {
    let expectedPin: String

    init(expectedPin: String) {
        self.expectedPin = RelayURLValidator.normalizeSHA256(expectedPin)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }

    func urlSession(_ session: URLSession, didReceive challenge: URLAuthenticationChallenge,
                    completionHandler: @escaping @Sendable (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        guard challenge.protectionSpace.authenticationMethod == NSURLAuthenticationMethodServerTrust,
              let serverTrust = challenge.protectionSpace.serverTrust,
              expectedPin.count == 64 else {
            completionHandler(.cancelAuthenticationChallenge, nil)
            return
        }
        guard let chain = SecTrustCopyCertificateChain(serverTrust) as? [SecCertificate],
              let leaf = chain.first else {
            completionHandler(.cancelAuthenticationChallenge, nil)
            return
        }
        // Validate X.509 structure and expiration dates using the leaf as the sole trusted anchor.
        let basicPolicy = SecPolicyCreateBasicX509()
        SecTrustSetPolicies(serverTrust, basicPolicy)
        SecTrustSetAnchorCertificates(serverTrust, [leaf] as CFArray)
        SecTrustSetAnchorCertificatesOnly(serverTrust, true)
        var trustError: CFError?
        guard SecTrustEvaluateWithError(serverTrust, &trustError) else {
            completionHandler(.cancelAuthenticationChallenge, nil)
            return
        }
        let derData = SecCertificateCopyData(leaf) as Data
        let digest = SHA256.hash(data: derData)
        let actualHex = digest.map { String(format: "%02x", $0) }.joined()
        guard RelayURLValidator.constantTimeEquals(actualHex, expectedPin) else {
            completionHandler(.cancelAuthenticationChallenge, nil)
            return
        }
        completionHandler(.useCredential, URLCredential(trust: serverTrust))
    }
}

private final class PinnedSessionPool: @unchecked Sendable {
    private let lock = NSLock()
    private var normal: [String: URLSession] = [:]
    private var streaming: [String: URLSession] = [:]

    func session(for pin: String, isStream: Bool) -> URLSession {
        lock.lock()
        defer { lock.unlock() }
        if isStream, let existing = streaming[pin] { return existing }
        if !isStream, let existing = normal[pin] { return existing }
        let cfg = URLSessionConfiguration.ephemeral
        cfg.urlCache = nil
        cfg.httpCookieStorage = nil
        cfg.timeoutIntervalForRequest = isStream ? 45 : 35
        cfg.timeoutIntervalForResource = isStream ? 60 * 60 : 300
        let created = URLSession(configuration: cfg, delegate: PinnedLanSessionDelegate(expectedPin: pin), delegateQueue: nil)
        if isStream {
            streaming[pin] = created
        } else {
            normal[pin] = created
        }
        return created
    }
}

struct PairRequestResult: Sendable {
    let requestId: String
    let claimSecret: String
    let verifyCode: String
    let expiresInSeconds: Int
    let deviceId: String
    let hostName: String

    var formattedVerifyCode: String {
        guard verifyCode.count == 6 else { return verifyCode }
        return "\(verifyCode.prefix(3)) \(verifyCode.suffix(3))"
    }
}

struct PairApprovedResult: Sendable {
    let deviceId: String
    let hostName: String
    let pairingToken: String
    let certSha256: String
    let lanURL: String
    let tailscaleURL: String
    let cloudTunnelURL: String
}

struct PairPollResult: Sendable {
    let status: String
    let remainingSeconds: Int
    let error: String
    let approved: PairApprovedResult?
}

private struct PairRequestPayload: Decodable {
    let requestId: String?
    let claimSecret: String?
    let verifyCode: String?
    let expiresInSeconds: Int?
    let deviceId: String?
    let hostName: String?
}

private struct PairOutcomePayload: Decodable {
    let status: String?
    let remainingSeconds: Int?
    let error: String?
    let ok: Bool?
    let deviceId: String?
    let hostName: String?
    let pairingToken: String?
    let certSha256: String?
    let lanUrl: String?
    let tailscaleUrl: String?
    let cloudTunnelUrl: String?
}

private struct RelayErrorPayload: Decodable {
    let error: String?
    let code: String?
    let acceptanceUnknown: Bool?
}

private struct TurnReplyPayload: Decodable {
    let session: RelaySessionSnapshot?
}

private struct SessionEventEnvelope: Decodable {
    let session: RelaySessionSnapshot?
    let error: String?
}

private struct LiveSummaryEnvelope: Decodable {
    let summary: RelayLiveSummary?
    let error: String?
}

private struct SessionsListPayload: Decodable {
    let sessions: [RelaySessionSummary]?
}

private final class RouteHintStore: @unchecked Sendable {
    private let lock = NSLock()
    private var map: [String: RelayRouteKind] = [:]

    func get(_ hostID: String) -> RelayRouteKind? {
        lock.lock()
        defer { lock.unlock() }
        return map[hostID]
    }

    func set(_ kind: RelayRouteKind, for hostID: String) {
        lock.lock()
        map[hostID] = kind
        lock.unlock()
    }

    func remove(_ hostID: String) {
        lock.lock()
        map.removeValue(forKey: hostID)
        lock.unlock()
    }
}

enum RelayHTTPClient {
    private static let session: URLSession = {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.urlCache = nil
        cfg.httpCookieStorage = nil
        cfg.timeoutIntervalForRequest = 35
        cfg.timeoutIntervalForResource = 300
        return URLSession(configuration: cfg, delegate: RelayNoRedirectDelegate(), delegateQueue: nil)
    }()

    private static let streamSession: URLSession = {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.urlCache = nil
        cfg.httpCookieStorage = nil
        cfg.timeoutIntervalForRequest = 45
        cfg.timeoutIntervalForResource = 60 * 60
        return URLSession(configuration: cfg, delegate: RelayNoRedirectDelegate(), delegateQueue: nil)
    }()

    private static let pinnedPool = PinnedSessionPool()
    private static let routeHints = RouteHintStore()

    static func currentPreferredRoute(for hostID: String) -> RelayRouteKind? {
        routeHints.get(hostID)
    }

    static func recordPreferredRoute(_ kind: RelayRouteKind, for hostID: String) {
        routeHints.set(kind, for: hostID)
    }

    static func resetPreferredRoute(for hostID: String) {
        routeHints.remove(hostID)
    }

    private static func urlSession(for candidate: RelayEndpointCandidate, streaming: Bool) -> URLSession {
        if candidate.usesPinnedTLS, let pin = candidate.pinnedCertSha256 {
            return pinnedPool.session(for: pin, isStream: streaming)
        }
        return streaming ? streamSession : session
    }

    private static func isRetryableTransportError(_ error: Error) -> Bool {
        guard let urlErr = error as? URLError else { return false }
        switch urlErr.code {
        case .cannotConnectToHost, .cannotFindHost, .dnsLookupFailed, .timedOut,
             .networkConnectionLost, .notConnectedToInternet, .internationalRoamingOff,
             .dataNotAllowed, .callIsActive:
            return true
        default:
            return false
        }
    }

    private static func candidates(for host: RelayHostProfile, preferPrimary: Bool = false) -> [RelayEndpointCandidate] {
        let hint = preferPrimary ? nil : currentPreferredRoute(for: host.id)
        return RelayRouteResolver.candidates(
            baseURLString: host.baseURLString,
            certSha256: host.certSha256,
            fallbackURLString: host.fallbackURLString,
            tunnelURLString: host.tunnelURLString,
            preferredKind: hint
        )
    }

    private struct DerivedTunnelKeys: Decodable {
        let authKeyHex: String
        let e2eeKeyHex: String
    }

    private static func hexToData(_ hex: String) -> Data? {
        let chars = Array(hex)
        guard chars.count % 2 == 0 else { return nil }
        var out = Data(capacity: chars.count / 2)
        for idx in stride(from: 0, to: chars.count, by: 2) {
            guard let byte = UInt8(String(chars[idx...idx+1]), radix: 16) else { return nil }
            out.append(byte)
        }
        return out
    }

    private static func deriveTunnelKeys(token: String, deviceId: String) -> (authKeyHex: String, e2eeKey: SymmetricKey)? {
        guard let ptr = kw_tunnel_derive_keys(token, deviceId) else { return nil }
        defer { kw_extension_free(ptr) }
        let json = String(cString: ptr)
        guard let data = json.data(using: .utf8),
              let parsed = try? JSONDecoder().decode(DerivedTunnelKeys.self, from: data),
              let rawE2EE = hexToData(parsed.e2eeKeyHex), rawE2EE.count == 32 else {
            return nil
        }
        return (parsed.authKeyHex, SymmetricKey(data: rawE2EE))
    }

    private static func executeCloudTunnelRequest(
        candidate: RelayEndpointCandidate,
        host: RelayHostProfile,
        token: String,
        method: String,
        path: String,
        body: [String: Any]?
    ) async throws -> (statusCode: Int, data: Data) {
        let deviceId = (host.deviceId ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !deviceId.isEmpty,
              let keys = deriveTunnelKeys(token: token, deviceId: deviceId),
              let base = RelayURLValidator.normalizeHTTPS(candidate.baseURLString),
              let encodedDev = deviceId.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed),
              let rpcURL = URL(string: "\(base.absoluteString)/v1/tunnel/rpc/\(encodedDev)") else {
            throw RelayError(message: "云端加密隧道缺少设备 ID 或密钥派生失败", statusCode: 0, code: "TUNNEL_CONFIG_INVALID", acceptanceUnknown: false)
        }

        var inner: [String: Any] = [
            "method": method.uppercased(),
            "path": path,
            "headers": [
                "Authorization": "Bearer \(token)",
                "Content-Type": "application/json; charset=utf-8",
                "Cache-Control": "no-store",
            ],
        ]
        if let body {
            let rawBody = try JSONSerialization.data(withJSONObject: body)
            inner["bodyBase64"] = rawBody.base64EncodedString()
        }
        let plainData = try JSONSerialization.data(withJSONObject: inner)
        let sealed = try AES.GCM.seal(plainData, using: keys.e2eeKey)
        let envelope: [String: Any] = [
            "v": 1,
            "nonce": Data(sealed.nonce).base64EncodedString(),
            "ciphertext": sealed.ciphertext.base64EncodedString(),
            "tag": sealed.tag.base64EncodedString(),
        ]
        var req = URLRequest(url: rpcURL)
        req.httpMethod = "POST"
        req.setValue("Bearer \(keys.authKeyHex)", forHTTPHeaderField: "Authorization")
        req.setValue("application/json; charset=utf-8", forHTTPHeaderField: "Content-Type")
        req.setValue("no-store", forHTTPHeaderField: "Cache-Control")
        req.httpBody = try JSONSerialization.data(withJSONObject: envelope)

        let (respData, response) = try await session.data(for: req)
        guard let http = response as? HTTPURLResponse else {
            throw RelayError(message: "云端隧道响应无效", statusCode: 0, code: "BAD_RESPONSE", acceptanceUnknown: false)
        }
        guard (200..<300).contains(http.statusCode) else {
            let errObj = try? JSONDecoder().decode(RelayErrorPayload.self, from: respData)
            throw RelayError(
                message: errObj?.error ?? "云端隧道错误 HTTP \(http.statusCode)",
                statusCode: http.statusCode,
                code: errObj?.code ?? "TUNNEL_ERROR",
                acceptanceUnknown: false
            )
        }
        guard let respEnv = try JSONSerialization.jsonObject(with: respData) as? [String: Any],
              let nonceB64 = respEnv["nonce"] as? String,
              let cipherB64 = respEnv["ciphertext"] as? String,
              let tagB64 = respEnv["tag"] as? String,
              let nonceData = Data(base64Encoded: nonceB64),
              let cipherData = Data(base64Encoded: cipherB64),
              let tagData = Data(base64Encoded: tagB64) else {
            throw RelayError(message: "云端隧道加密响应格式无效", statusCode: 502, code: "TUNNEL_ENVELOPE_INVALID", acceptanceUnknown: false)
        }
        let box = try AES.GCM.SealedBox(nonce: AES.GCM.Nonce(data: nonceData), ciphertext: cipherData, tag: tagData)
        let decrypted = try AES.GCM.open(box, using: keys.e2eeKey)
        guard let innerResp = try JSONSerialization.jsonObject(with: decrypted) as? [String: Any] else {
            throw RelayError(message: "云端隧道解密负载无效", statusCode: 502, code: "TUNNEL_DECRYPT_INVALID", acceptanceUnknown: false)
        }
        let innerStatus = (innerResp["status"] as? Int) ?? 502
        let bodyData = (innerResp["bodyBase64"] as? String).flatMap { Data(base64Encoded: $0) } ?? Data()
        return (innerStatus, bodyData)
    }

    static func requestInteractivePairing(lanURL: String, expectedCertSha256: String,
                                          clientName: String) async throws -> PairRequestResult {
        let data = try await postPinnedJSON(
            lanURL: lanURL,
            expectedCertSha256: expectedCertSha256,
            path: "/v1/pair/request",
            body: ["clientName": clientName]
        )
        let parsed = try JSONDecoder().decode(PairRequestPayload.self, from: data)
        let reqID = (parsed.requestId ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let secret = (parsed.claimSecret ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let code = (parsed.verifyCode ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !reqID.isEmpty, !secret.isEmpty, code.count == 6, code.allSatisfy(\.isNumber) else {
            throw RelayError(message: "Mac 返回的弹窗配对信息无效", statusCode: 200, code: "INVALID_RESPONSE", acceptanceUnknown: false)
        }
        return PairRequestResult(
            requestId: reqID,
            claimSecret: secret,
            verifyCode: code,
            expiresInSeconds: parsed.expiresInSeconds ?? 60,
            deviceId: (parsed.deviceId ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
            hostName: (parsed.hostName ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        )
    }

    static func pollInteractivePairing(lanURL: String, expectedCertSha256: String,
                                       requestID: String, claimSecret: String) async throws -> PairPollResult {
        let pin = RelayURLValidator.normalizeSHA256(expectedCertSha256)
        let data = try await postPinnedJSON(
            lanURL: lanURL,
            expectedCertSha256: pin,
            path: "/v1/pair/poll",
            body: ["requestId": requestID, "claimSecret": claimSecret]
        )
        let parsed = try JSONDecoder().decode(PairOutcomePayload.self, from: data)
        let status = (parsed.status ?? "pending").trimmingCharacters(in: .whitespacesAndNewlines)
        if status == "approved" {
            let approved = try parseApprovedResult(parsed, fallbackLanURL: lanURL, expectedPin: pin)
            return PairPollResult(status: "approved", remainingSeconds: 0, error: "", approved: approved)
        }
        return PairPollResult(
            status: status,
            remainingSeconds: parsed.remainingSeconds ?? 0,
            error: parsed.error ?? "",
            approved: nil
        )
    }

    static func cancelInteractivePairing(lanURL: String, expectedCertSha256: String,
                                         requestID: String, claimSecret: String) async {
        guard !requestID.isEmpty, !claimSecret.isEmpty else { return }
        _ = try? await postPinnedJSON(
            lanURL: lanURL,
            expectedCertSha256: expectedCertSha256,
            path: "/v1/pair/cancel",
            body: ["requestId": requestID, "claimSecret": claimSecret]
        )
    }

    static func claimPairing(lanURL: String, expectedCertSha256: String,
                             code: String, clientName: String) async throws -> PairApprovedResult {
        let pin = RelayURLValidator.normalizeSHA256(expectedCertSha256)
        let cleanCode = code.filter(\.isNumber)
        guard cleanCode.count == 6 else {
            throw RelayError(message: "请输入 6 位数字配对码", statusCode: 0, code: "INVALID_PAIRING_CODE", acceptanceUnknown: false)
        }
        let data = try await postPinnedJSON(
            lanURL: lanURL,
            expectedCertSha256: pin,
            path: "/v1/pair/claim",
            body: ["code": cleanCode, "clientName": clientName]
        )
        let parsed = try JSONDecoder().decode(PairOutcomePayload.self, from: data)
        return try parseApprovedResult(parsed, fallbackLanURL: lanURL, expectedPin: pin)
    }

    private static func parseApprovedResult(_ parsed: PairOutcomePayload, fallbackLanURL: String, expectedPin: String) throws -> PairApprovedResult {
        let token = (parsed.pairingToken ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard token.count >= 24 else {
            throw RelayError(message: "Mac 返回的配对凭证无效", statusCode: 200, code: "INVALID_RESPONSE", acceptanceUnknown: false)
        }
        let returnedPin = RelayURLValidator.normalizeSHA256(parsed.certSha256)
        if !returnedPin.isEmpty && !RelayURLValidator.constantTimeEquals(returnedPin, expectedPin) {
            throw RelayError(message: "Mac 证书指纹不一致，已中止配对", statusCode: 200, code: "CERT_PIN_MISMATCH", acceptanceUnknown: false)
        }
        let finalLan = RelayURLValidator.normalizeHTTPS(parsed.lanUrl ?? "")?.absoluteString ?? fallbackLanURL
        let tsURL = RelayURLValidator.normalizeHTTPS(parsed.tailscaleUrl ?? "")?.absoluteString ?? ""
        let tunnelURL = RelayURLValidator.normalizeHTTPS(parsed.cloudTunnelUrl ?? "")?.absoluteString ?? ""
        return PairApprovedResult(
            deviceId: (parsed.deviceId ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
            hostName: (parsed.hostName ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
            pairingToken: token,
            certSha256: expectedPin,
            lanURL: finalLan,
            tailscaleURL: tsURL,
            cloudTunnelURL: tunnelURL
        )
    }

    private static func postPinnedJSON(lanURL: String, expectedCertSha256: String,
                                       path: String, body: [String: Any]) async throws -> Data {
        guard let base = RelayURLValidator.normalizeHTTPS(lanURL),
              let fullURL = URL(string: base.absoluteString + path),
              fullURL.scheme?.lowercased() == "https" else {
            throw RelayError(message: "仅支持 https:// 局域网地址", statusCode: 0, code: "INVALID_URL", acceptanceUnknown: false)
        }
        let pin = RelayURLValidator.normalizeSHA256(expectedCertSha256)
        guard pin.count == 64 else {
            throw RelayError(message: "缺少合法的 Mac 证书指纹，拒绝不安全连接", statusCode: 0, code: "INVALID_CERT_PIN", acceptanceUnknown: false)
        }
        var req = URLRequest(url: fullURL)
        req.httpMethod = "POST"
        req.setValue("application/json; charset=utf-8", forHTTPHeaderField: "Content-Type")
        req.setValue("no-store", forHTTPHeaderField: "Cache-Control")
        req.httpBody = try JSONSerialization.data(withJSONObject: body)
        let client = pinnedPool.session(for: pin, isStream: false)
        let (data, response) = try await client.data(for: req)
        guard let http = response as? HTTPURLResponse else {
            throw RelayError(message: "无效响应", statusCode: 0, code: "BAD_RESPONSE", acceptanceUnknown: false)
        }
        guard (200..<300).contains(http.statusCode) else {
            let errObj = try? JSONDecoder().decode(RelayErrorPayload.self, from: data)
            throw RelayError(
                message: errObj?.error ?? "配对失败 HTTP \(http.statusCode)",
                statusCode: http.statusCode,
                code: errObj?.code ?? "",
                acceptanceUnknown: false
            )
        }
        return data
    }

    static func handshake(host: RelayHostProfile, token: String) async throws -> RelayHandshake {
        // Probe LAN first on explicit handshake so returning home switches back from Tailscale.
        let data = try await request(host: host, token: token, method: "GET", path: "/v1/handshake?probe=executable", body: nil, preferPrimary: true)
        return try JSONDecoder().decode(RelayHandshake.self, from: data)
    }

    static func liveSummary(host: RelayHostProfile, token: String) async throws -> RelayLiveSummary {
        let data = try await request(host: host, token: token, method: "GET", path: "/v1/live-summary", body: nil)
        return try JSONDecoder().decode(RelayLiveSummary.self, from: data)
    }

    static func listSessions(host: RelayHostProfile, token: String, limit: Int = 30) async throws -> [RelaySessionSummary] {
        let clamped = max(1, min(50, limit))
        let data = try await request(
            host: host,
            token: token,
            method: "GET",
            path: "/v1/sessions?limit=\(clamped)&includeNative=1",
            body: nil
        )
        let parsed = try JSONDecoder().decode(SessionsListPayload.self, from: data)
        return parsed.sessions ?? []
    }

    static func attachSession(host: RelayHostProfile, token: String, sessionID: String,
                              nativeThreadID: String, backend: String, roleID: String) async throws -> RelaySessionSnapshot {
        var body: [String: Any] = ["roleId": roleID]
        if !sessionID.isEmpty && !sessionID.hasPrefix("native:") {
            body["sessionId"] = sessionID
        }
        if !nativeThreadID.isEmpty {
            body["nativeThreadId"] = nativeThreadID
        }
        if !backend.isEmpty {
            body["backend"] = backend
        }
        let data = try await request(host: host, token: token, method: "POST", path: "/v1/sessions/attach", body: body)
        return try JSONDecoder().decode(RelaySessionSnapshot.self, from: data)
    }

    static func fetchPetManifest(host: RelayHostProfile, token: String, role: String) async throws -> PetManifestV2 {
        let encRole = role.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? role
        let data = try await request(host: host, token: token, method: "GET", path: "/v1/pet-assets/manifest?role=\(encRole)", body: nil)
        return try JSONDecoder().decode(PetManifestV2.self, from: data)
    }

    static func fetchPetAssetData(host: RelayHostProfile, token: String, path: String) async throws -> Data {
        guard path.hasPrefix("/v1/pet-assets/") else {
            throw RelayError(message: "非法资源路径", statusCode: 0, code: "INVALID_PATH", acceptanceUnknown: false)
        }
        let routeList = candidates(for: host, preferPrimary: false)
        guard !routeList.isEmpty else {
            throw RelayError(message: "仅支持 https:// 中继地址", statusCode: 0, code: "INVALID_URL", acceptanceUnknown: false)
        }
        var lastError: Error?
        for (idx, candidate) in routeList.enumerated() {
            do {
                let data: Data
                let expectedHash: String?
                if candidate.kind == .cloudTunnel {
                    let result = try await executeCloudTunnelRequest(
                        candidate: candidate, host: host, token: token, method: "GET", path: path, body: nil
                    )
                    guard (200..<300).contains(result.statusCode) else {
                        throw RelayError(message: "资源加载失败 HTTP \(result.statusCode)", statusCode: result.statusCode, code: "ASSET_ERROR", acceptanceUnknown: false)
                    }
                    data = result.data
                    expectedHash = nil
                } else {
                    let req = try buildRequest(baseURLString: candidate.baseURLString, token: token, method: "GET", path: path, body: nil)
                    let (respData, response) = try await urlSession(for: candidate, streaming: false).data(for: req)
                    guard let http = response as? HTTPURLResponse else {
                        throw RelayError(message: "无效响应", statusCode: 0, code: "BAD_RESPONSE", acceptanceUnknown: false)
                    }
                    guard (200..<300).contains(http.statusCode) else {
                        throw RelayError(message: "资源加载失败 HTTP \(http.statusCode)", statusCode: http.statusCode, code: "ASSET_ERROR", acceptanceUnknown: false)
                    }
                    data = respData
                    expectedHash = http.value(forHTTPHeaderField: "X-Asset-Sha256")
                }
                guard !data.isEmpty, data.count <= 6 * 1024 * 1024 else {
                    throw RelayError(message: "资源大小超出限制", statusCode: 200, code: "ASSET_TOO_LARGE", acceptanceUnknown: false)
                }
                if let expectedHash {
                    let cleanExpected = RelayURLValidator.normalizeSHA256(expectedHash)
                    if cleanExpected.count == 64 {
                        let actual = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
                        guard RelayURLValidator.constantTimeEquals(actual, cleanExpected) else {
                            throw RelayError(message: "动画资源校验失败", statusCode: 200, code: "ASSET_HASH_MISMATCH", acceptanceUnknown: false)
                        }
                    }
                }
                routeHints.set(candidate.kind, for: host.id)
                return data
            } catch {
                lastError = error
                let canFailover = idx + 1 < routeList.count && isRetryableTransportError(error)
                if !canFailover { throw error }
            }
        }
        throw lastError ?? RelayError(message: "动画资源加载失败", statusCode: 0, code: "NETWORK_ERROR", acceptanceUnknown: false)
    }

    static func getSession(host: RelayHostProfile, token: String, sessionID: String) async throws -> RelaySessionSnapshot {
        let encodedID = sessionID.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? sessionID
        let data = try await request(host: host, token: token, method: "GET", path: "/v1/sessions/\(encodedID)", body: nil)
        return try JSONDecoder().decode(RelaySessionSnapshot.self, from: data)
    }
    static func createSession(host: RelayHostProfile, token: String, conversationID: String,
                              roleID: String, backend: String, workspaceID: String,
                              accountID: String? = nil, approvalMode: String? = nil) async throws -> RelaySessionSnapshot {
        var body: [String: Any] = [
            "conversationId": conversationID,
            "roleId": roleID,
            "backend": backend,
            "workspaceId": workspaceID,
            "mode": "craft",
        ]
        if let accountID, !accountID.isEmpty, accountID != "default" {
            body["accountId"] = accountID
        }
        if let approvalMode, !approvalMode.isEmpty, approvalMode != "default" {
            body["approvalMode"] = approvalMode
        }
        let data = try await request(host: host, token: token, method: "POST", path: "/v1/sessions", body: body)
        return try JSONDecoder().decode(RelaySessionSnapshot.self, from: data)
    }

    static func sendTurn(host: RelayHostProfile, token: String, sessionID: String,
                         requestID: String, text: String, inputMode: String,
                         accountID: String? = nil, approvalMode: String? = nil) async throws -> RelaySessionSnapshot {
        let encodedID = sessionID.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? sessionID
        var body: [String: Any] = [
            "requestId": requestID,
            "text": text,
            "inputMode": inputMode == "voice" ? "voice" : "text",
        ]
        if let accountID, !accountID.isEmpty, accountID != "default" {
            body["accountId"] = accountID
        }
        if let approvalMode, !approvalMode.isEmpty, approvalMode != "default" {
            body["approvalMode"] = approvalMode
        }
        let data = try await request(host: host, token: token, method: "POST", path: "/v1/sessions/\(encodedID)/turns", body: body)
        if let wrapped = try? JSONDecoder().decode(TurnReplyPayload.self, from: data), let sess = wrapped.session {
            return sess
        }
        return try JSONDecoder().decode(RelaySessionSnapshot.self, from: data)
    }

    private struct CodexAccountsResponse: Decodable {
        let accounts: [RelayCodexAccount]?
    }

    static func listCodexAccounts(host: RelayHostProfile, token: String) async throws -> [RelayCodexAccount] {
        let data = try await request(host: host, token: token, method: "GET", path: "/v1/agents/codex/accounts", body: nil)
        let decoded = try JSONDecoder().decode(CodexAccountsResponse.self, from: data)
        return decoded.accounts ?? []
    }

    static func fetchVaultContext(host: RelayHostProfile, token: String) async throws -> String {
        let data = try await request(host: host, token: token, method: "GET", path: "/v1/vault/context", body: nil)
        guard let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              (obj["found"] as? Bool) == true,
              let summary = obj["instructionsSummary"] as? String else {
            return ""
        }
        return summary
    }

    static func postVaultReceipt(host: RelayHostProfile, token: String, title: String, summary: String, poseHint: String = "happy") async {
        let body: [String: Any] = [
            "sourceApp": "ios-realtime-voice",
            "title": title,
            "summary": summary,
            "poseHint": poseHint,
        ]
        _ = try? await request(host: host, token: token, method: "POST", path: "/v1/vault/receipts", body: body)
    }

    static func interrupt(host: RelayHostProfile, token: String, sessionID: String) async throws -> RelaySessionSnapshot {
        let encodedID = sessionID.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? sessionID
        let data = try await request(host: host, token: token, method: "POST", path: "/v1/sessions/\(encodedID)/interrupt", body: [:])
        return try JSONDecoder().decode(RelaySessionSnapshot.self, from: data)
    }

    static func respond(host: RelayHostProfile, token: String, sessionID: String,
                        pendingID: String, decision: String) async throws -> RelaySessionSnapshot {
        let encodedID = sessionID.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? sessionID
        let body: [String: Any] = ["id": pendingID, "decision": decision]
        let data = try await request(host: host, token: token, method: "POST", path: "/v1/sessions/\(encodedID)/respond", body: body)
        return try JSONDecoder().decode(RelaySessionSnapshot.self, from: data)
    }

    static func respondAnswers(host: RelayHostProfile, token: String, sessionID: String,
                               pendingID: String, answers: [String: String]) async throws -> RelaySessionSnapshot {
        let encodedID = sessionID.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? sessionID
        let body: [String: Any] = ["id": pendingID, "answers": answers]
        let data = try await request(host: host, token: token, method: "POST", path: "/v1/sessions/\(encodedID)/respond", body: body)
        return try JSONDecoder().decode(RelaySessionSnapshot.self, from: data)
    }

    static func macStatus(host: RelayHostProfile, token: String) async throws -> Data {
        try await request(host: host, token: token, method: "GET", path: "/v1/mac/status", body: nil)
    }

    static func macScreenshot(host: RelayHostProfile, token: String, maxWidth: Int = 960, quality: Double = 0.62) async throws -> MacScreenshotPayload {
        let body: [String: Any] = ["maxWidth": maxWidth, "quality": quality, "maxBytes": 250 * 1024]
        let data = try await request(host: host, token: token, method: "POST", path: "/v1/mac/screenshot", body: body)
        return try JSONDecoder().decode(MacScreenshotPayload.self, from: data)
    }

    static func macAction(host: RelayHostProfile, token: String, tool: String, action: String, params: [String: Any]) async throws -> Data {
        var payload = params
        payload["tool"] = tool
        payload["action"] = action
        payload["params"] = params
        return try await request(host: host, token: token, method: "POST", path: "/v1/mac/actions", body: payload)
    }

    static func macRespondApproval(host: RelayHostProfile, token: String, approvalID: String, decision: String) async throws -> Data {
        let encoded = approvalID.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? approvalID
        return try await request(host: host, token: token, method: "POST", path: "/v1/mac/approvals/\(encoded)/respond", body: ["decision": decision])
    }

    static func macStop(host: RelayHostProfile, token: String, reason: String = "ios_emergency_stop") async throws -> Data {
        try await request(host: host, token: token, method: "POST", path: "/v1/mac/stop", body: ["reason": reason])
    }

    static func macResume(host: RelayHostProfile, token: String) async throws -> Data {
        try await request(host: host, token: token, method: "POST", path: "/v1/mac/resume", body: [:])
    }

    static func registerApnsPushToken(host: RelayHostProfile, token: String, activityID: String, pushTokenHex: String) async {
        let bundleID = Bundle.main.bundleIdentifier ?? ""
        _ = try? await request(
            host: host,
            token: token,
            method: "POST",
            path: "/v1/push/apns/register",
            body: ["activityId": activityID, "pushToken": pushTokenHex, "bundleId": bundleID]
        )
    }

    static func streamSessionEvents(
        host: RelayHostProfile,
        token: String,
        sessionID: String,
        onSnapshot: @escaping @MainActor (RelaySessionSnapshot) -> Void,
        onRouteChanged: (@MainActor (RelayRouteKind) -> Void)? = nil,
        onSessionMissing: (@MainActor () -> Void)? = nil,
        onError: @escaping @MainActor (String) -> Void
    ) async {
        let encodedID = sessionID.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? sessionID
        var backoff: UInt64 = 2
        while !Task.isCancelled {
            let routeList = candidates(for: host)
            var connected = false
            for candidate in routeList {
                if Task.isCancelled { return }
                do {
                    let req = try buildRequest(baseURLString: candidate.baseURLString, token: token, method: "GET", path: "/v1/sessions/\(encodedID)/events", body: nil, acceptNDJSON: true)
                    let (bytes, response) = try await urlSession(for: candidate, streaming: true).bytes(for: req)
                    guard let http = response as? HTTPURLResponse else { throw URLError(.badServerResponse) }
                    if http.statusCode == 404 {
                        await onSessionMissing?()
                        await onError("会话已过期，下一次发送将自动重建")
                        return
                    }
                    if !(200..<300).contains(http.statusCode) {
                        await onError("状态流 HTTP \(http.statusCode)")
                        if http.statusCode == 401 || http.statusCode == 403 { return }
                        connected = true
                        break
                    } else {
                        connected = true
                        recordPreferredRoute(candidate.kind, for: host.id)
                        await onRouteChanged?(candidate.kind)
                        backoff = 2
                        for try await line in bytes.lines {
                            if Task.isCancelled { return }
                            let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
                            guard !trimmed.isEmpty, let lineData = trimmed.data(using: .utf8),
                                  let frame = try? JSONDecoder().decode(SessionEventEnvelope.self, from: lineData) else { continue }
                            if let err = frame.error, !err.isEmpty {
                                await onError(err)
                                break
                            }
                            if let snap = frame.session {
                                await onSnapshot(snap)
                            }
                        }
                        break
                    }
                } catch {
                    if Task.isCancelled { return }
                    if isRetryableTransportError(error) {
                        continue
                    }
                    await onError("状态流重连中…")
                    break
                }
            }
            if Task.isCancelled { return }
            if !connected {
                await onError("状态流重连中…")
            }
            try? await Task.sleep(for: .seconds(backoff))
            backoff = min(15, backoff * 2)
        }
    }

    static func streamLiveSummary(
        host: RelayHostProfile,
        token: String,
        onSummary: @escaping @MainActor (RelayLiveSummary) -> Void,
        onRouteChanged: (@MainActor (RelayRouteKind) -> Void)? = nil,
        onUnsupported: @escaping @MainActor () -> Void,
        onError: @escaping @MainActor (String) -> Void
    ) async {
        var backoff: UInt64 = 2
        while !Task.isCancelled {
            let routeList = candidates(for: host)
            var connected = false
            for candidate in routeList {
                if Task.isCancelled { return }
                do {
                    let req = try buildRequest(baseURLString: candidate.baseURLString, token: token, method: "GET", path: "/v1/live-summary/events", body: nil, acceptNDJSON: true)
                    let (bytes, response) = try await urlSession(for: candidate, streaming: true).bytes(for: req)
                    guard let http = response as? HTTPURLResponse else { throw URLError(.badServerResponse) }
                    if http.statusCode == 404 {
                        // Graceful cross-version downgrade when talking to a Phase 1 relay (v0.1.0).
                        await onUnsupported()
                        return
                    }
                    if !(200..<300).contains(http.statusCode) {
                        await onError("灵动岛同步流 HTTP \(http.statusCode)")
                        if http.statusCode == 401 || http.statusCode == 403 { return }
                        connected = true
                        break
                    } else {
                        connected = true
                        recordPreferredRoute(candidate.kind, for: host.id)
                        await onRouteChanged?(candidate.kind)
                        backoff = 2
                        for try await line in bytes.lines {
                            if Task.isCancelled { return }
                            let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
                            guard !trimmed.isEmpty, let lineData = trimmed.data(using: .utf8),
                                  let frame = try? JSONDecoder().decode(LiveSummaryEnvelope.self, from: lineData) else { continue }
                            if let err = frame.error, !err.isEmpty {
                                await onError(err)
                                break
                            }
                            if let summary = frame.summary {
                                await onSummary(summary)
                            }
                        }
                        break
                    }
                } catch {
                    if Task.isCancelled { return }
                    if isRetryableTransportError(error) {
                        continue
                    }
                    await onError("灵动岛同步重连中…")
                    break
                }
            }
            if Task.isCancelled { return }
            if !connected {
                await onError("灵动岛同步重连中…")
            }
            try? await Task.sleep(for: .seconds(backoff))
            backoff = min(15, backoff * 2)
        }
    }

    private static func buildRequest(baseURLString: String, token: String, method: String,
                                     path: String, body: [String: Any]?, acceptNDJSON: Bool = false) throws -> URLRequest {
        guard let base = RelayURLValidator.normalizeHTTPS(baseURLString),
              let fullURL = URL(string: base.absoluteString + path),
              fullURL.scheme?.lowercased() == "https" else {
            throw RelayError(message: "仅支持 https:// 中继地址", statusCode: 0, code: "INVALID_URL", acceptanceUnknown: false)
        }
        var req = URLRequest(url: fullURL)
        req.httpMethod = method
        req.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        req.setValue("no-store", forHTTPHeaderField: "Cache-Control")
        if acceptNDJSON {
            req.setValue("application/x-ndjson", forHTTPHeaderField: "Accept")
        }
        if let body {
            req.setValue("application/json; charset=utf-8", forHTTPHeaderField: "Content-Type")
            req.httpBody = try JSONSerialization.data(withJSONObject: body)
        }
        return req
    }

    private static func request(host: RelayHostProfile, token: String, method: String,
                                path: String, body: [String: Any]?, preferPrimary: Bool = false) async throws -> Data {
        let routeList = candidates(for: host, preferPrimary: preferPrimary)
        guard !routeList.isEmpty else {
            throw RelayError(message: "仅支持 https:// 中继地址", statusCode: 0, code: "INVALID_URL", acceptanceUnknown: false)
        }
        var lastError: Error?
        for (idx, candidate) in routeList.enumerated() {
            do {
                let statusCode: Int
                let data: Data
                if candidate.kind == .cloudTunnel {
                    let result = try await executeCloudTunnelRequest(
                        candidate: candidate,
                        host: host,
                        token: token,
                        method: method,
                        path: path,
                        body: body
                    )
                    statusCode = result.statusCode
                    data = result.data
                } else {
                    let req = try buildRequest(baseURLString: candidate.baseURLString, token: token, method: method, path: path, body: body)
                    let (respData, response) = try await urlSession(for: candidate, streaming: false).data(for: req)
                    guard let http = response as? HTTPURLResponse else {
                        throw RelayError(message: "无效响应", statusCode: 0, code: "BAD_RESPONSE", acceptanceUnknown: false)
                    }
                    statusCode = http.statusCode
                    data = respData
                }
                guard (200..<300).contains(statusCode) else {
                    let errObj = try? JSONDecoder().decode(RelayErrorPayload.self, from: data)
                    throw RelayError(
                        message: errObj?.error ?? "请求失败 HTTP \(statusCode)",
                        statusCode: statusCode,
                        code: errObj?.code ?? "",
                        acceptanceUnknown: errObj?.acceptanceUnknown ?? false
                    )
                }
                recordPreferredRoute(candidate.kind, for: host.id)
                return data
            } catch let relayErr as RelayError {
                // If cloud tunnel says Mac is offline or unreachable, allow moving only on transport errors.
                throw relayErr
            } catch {
                lastError = error
                let isPostMutation = method.uppercased() == "POST" && path.contains("/turns")
                let urlCode = (error as? URLError)?.code
                // On POST /turns, only failover when the peer was clearly unreachable before request acceptance.
                let preConnectFailure = urlCode == .cannotConnectToHost || urlCode == .cannotFindHost
                    || urlCode == .dnsLookupFailed || urlCode == .notConnectedToInternet
                let transportUnreachable = isPostMutation ? preConnectFailure : isRetryableTransportError(error)
                let canFallback = (idx + 1) < routeList.count
                    && RelayRouteResolver.shouldFailover(
                        httpStatus: nil,
                        isTransportUnreachable: transportUnreachable,
                        acceptanceUnknown: isPostMutation && !preConnectFailure
                    )
                if canFallback {
                    continue
                }
                if isPostMutation && !preConnectFailure && isRetryableTransportError(error) {
                    throw RelayError(
                        message: "网络连接中断，任务是否提交未知",
                        statusCode: 0,
                        code: "ACCEPTANCE_UNKNOWN",
                        acceptanceUnknown: true
                    )
                }
                throw error
            }
        }
        throw lastError ?? RelayError(message: "连接失败", statusCode: 0, code: "UNREACHABLE", acceptanceUnknown: false)
    }
}

@MainActor
private enum RemoteLiveActivityBridge {
    private static var tokenObserverTask: Task<Void, Never>?

    static func push(
        _ projection: RemoteActivityProjection,
        onPushToken: (@Sendable (String, String) async -> Void)? = nil
    ) async -> (active: Bool, error: String?) {
        guard ActivityAuthorizationInfo().areActivitiesEnabled else {
            return (false, "系统「实时活动」权限已关闭。")
        }
        let contentState = PetActivityAttributes.ContentState.from(projection)
        let content = ActivityContent(state: contentState, staleDate: projection.endsAt)
        let activeRemote = Activity<PetActivityAttributes>.activities.first {
            $0.attributes.isRemoteTask && $0.activityState == .active
        }
        if let existing = activeRemote {
            await existing.update(content)
            return (true, nil)
        }
        let attrs = PetActivityAttributes(petID: projection.roleID, sessionID: UUID().uuidString, kind: .remoteTask)
        do {
            let activity: Activity<PetActivityAttributes>
            do {
                activity = try Activity.request(attributes: attrs, content: content, pushType: .token)
            } catch {
                // Simulator or builds without push-notification entitlement fall back gracefully to local updates.
                activity = try Activity.request(attributes: attrs, content: content, pushType: nil)
            }
            if let onPushToken {
                tokenObserverTask?.cancel()
                let activityID = activity.id
                tokenObserverTask = Task.detached(priority: .utility) {
                    for await tokenData in activity.pushTokenUpdates {
                        let hex = tokenData.map { String(format: "%02x", $0) }.joined()
                        if !hex.isEmpty {
                            await onPushToken(activityID, hex)
                        }
                    }
                }
            }
            return (true, nil)
        } catch {
            return (false, "无法开启灵动岛同步：\(error.localizedDescription)")
        }
    }

    static func endAll() async {
        tokenObserverTask?.cancel()
        tokenObserverTask = nil
        for item in Activity<PetActivityAttributes>.activities where item.attributes.isRemoteTask {
            var finalState = item.content.state
            finalState.ended = true
            await item.end(ActivityContent(state: finalState, staleDate: nil), dismissalPolicy: .immediate)
        }
    }

    static func hasActiveRemote() -> Bool {
        Activity<PetActivityAttributes>.activities.contains {
            $0.attributes.isRemoteTask && $0.activityState == .active
        }
    }

    static func hasAnyRemote() -> Bool {
        Activity<PetActivityAttributes>.activities.contains { $0.attributes.isRemoteTask }
    }
}

/// Shared coordinator managing Tailscale HTTPS relay connectivity, active session streaming,
/// and ActivityKit Dynamic Island / Lock Screen synchronization.
@MainActor
final class RemoteRelayCoordinator: ObservableObject {
    let store = RelayHostStore()

    @Published var hosts: [RelayHostProfile] = []
    @Published var activeHost: RelayHostProfile?
    @Published var handshake: RelayHandshake?
    @Published var roleID: String = "gpt"
    @Published var activeBackend: String = "codex"
    @Published var activeWorkspaceID: String = ""
    @Published var snapshot: RelaySessionSnapshot?
    @Published var liveSummary: RelayLiveSummary?
    @Published var sessions: [RelaySessionSummary] = []
    @Published var petManifest: PetManifestV2?
    @Published var statusMessage: String = "未配置远程电脑"
    @Published var isSubmitting: Bool = false
    @Published var liveActivityEnabled: Bool = false
    @Published var liveActivityActive: Bool = false
    @Published var liveActivityNote: String = ""
    @Published var voiceListening: Bool = false
    @Published var toastMessage: String = ""
    @Published var toastIsError: Bool = false
    @Published var activeRouteKind: RelayRouteKind = .lan
    @Published var macPendingApprovals: [MacControlPendingApproval] = []
    @Published var latestMacScreenshotData: Data?
    @Published var macControlPaused: Bool = false
    @Published var selectedApprovalMode: AgentApprovalMode = .ask
    @Published var codexAccounts: [RelayCodexAccount] = []
    @Published var selectedCodexAccountID: String = ""

    private var toastDismissTask: Task<Void, Never>?

    func showToast(_ message: String, isError: Bool = false) {
        toastDismissTask?.cancel()
        toastMessage = message
        toastIsError = isError
        toastDismissTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(3.2))
            guard !Task.isCancelled else { return }
            self?.toastMessage = ""
        }
    }

    private var sessionStreamTask: Task<Void, Never>?
    private var liveSummaryTask: Task<Void, Never>?
    private var lastProjection: RemoteActivityProjection?
    private var lastTurnStartedAt: Date?
    private var backgroundGraceID: UIBackgroundTaskIdentifier = .invalid

    init() {
        reloadStoredState()
        reconcileExistingLiveActivity()
    }

    func reloadStoredState() {
        hosts = store.loadHosts()
        activeHost = store.activeHost()
        roleID = store.roleID
        liveActivityEnabled = store.islandSyncEnabled
        resolveRouting()
    }

    func tokenForActiveHost() -> String {
        guard let activeHost else { return "" }
        return store.token(for: activeHost.id)
    }

    var currentWorkspaceName: String {
        if let found = handshake?.workspaces.first(where: { $0.id == activeWorkspaceID }) {
            return found.name
        }
        return activeWorkspaceID
    }

    func isBackendReady(_ backendID: String) -> Bool {
        guard let handshake, handshake.daemonOnline, !backendID.isEmpty else { return false }
        return handshake.backends[backendID]?.isReady ?? false
    }

    var canDispatchNow: Bool {
        activeHost != nil && !tokenForActiveHost().isEmpty && (handshake?.daemonOnline ?? false)
            && isBackendReady(activeBackend) && !activeWorkspaceID.isEmpty && !isSubmitting
            && !(snapshot?.isActive ?? false)
    }

    func selectRole(_ next: String) {
        guard FeiyuRole.find(next) != nil else { return }
        roleID = next
        store.roleID = next
        resolveRouting()
        reconnectActiveSession()
        syncCurrentProjection()
        Task { await refreshPetManifest(for: next) }
    }

    func selectHost(_ hostID: String) {
        store.setActiveHost(id: hostID)
        activeHost = store.activeHost()
        handshake = nil
        snapshot = nil
        liveSummary = nil
        sessions = []
        petManifest = nil
        stopStreams()
        Task { await refreshHandshake() }
    }

    func selectBackend(_ backendID: String) {
        if let host = activeHost {
            store.setBackendOverride(backendID, hostID: host.id, roleID: roleID)
        }
        activeBackend = backendID
        statusMessage = "已切换为 \(FeiyuRole.backendDisplayName(backendID))"
        reconnectActiveSession()
    }

    func selectWorkspace(_ workspaceID: String) {
        if let host = activeHost {
            store.setWorkspaceID(workspaceID, for: host.id)
        }
        activeWorkspaceID = workspaceID
        reconnectActiveSession()
    }

    func saveHost(existingID: String?, label: String, baseURL: String, token: String) async throws -> RelayHandshake {
        let profile = try store.saveHost(existingID: existingID, label: label, baseURL: baseURL, token: token)
        hosts = store.loadHosts()
        activeHost = profile
        let hs = try await RelayHTTPClient.handshake(host: profile, token: token)
        applyHandshake(hs)
        return hs
    }

    func savePairedHost(label: String, baseURL: String, token: String,
                        certSha256: String, deviceId: String, fallbackURLString: String?,
                        tunnelURLString: String? = nil) async throws -> RelayHandshake {
        let profile = try store.savePairedHost(
            label: label,
            baseURL: baseURL,
            token: token,
            certSha256: certSha256,
            deviceId: deviceId,
            fallbackURLString: fallbackURLString,
            tunnelURLString: tunnelURLString
        )
        hosts = store.loadHosts()
        activeHost = profile
        let hs = try await RelayHTTPClient.handshake(host: profile, token: token)
        applyHandshake(hs)
        return hs
    }

    @discardableResult
    func refreshPairedLanURLIfMatched(_ mac: LanDiscoveryIOS.DiscoveredMac) -> RelayHostProfile? {
        guard let updated = store.updateLanURL(deviceId: mac.deviceId, newBaseURL: mac.httpsURLString, certSha256: mac.certSha256) else {
            return nil
        }
        hosts = store.loadHosts()
        if activeHost?.id == updated.id {
            activeHost = updated
        }
        return updated
    }

    func removeHost(id: String) {
        store.removeHost(id: id)
        hosts = store.loadHosts()
        activeHost = store.activeHost()
        handshake = nil
        snapshot = nil
        liveSummary = nil
        sessions = []
        petManifest = nil
        stopStreams()
        if activeHost != nil {
            Task { await refreshHandshake() }
        } else {
            statusMessage = "未配置远程电脑"
        }
    }

    func refreshHandshake() async {
        guard let host = activeHost else {
            statusMessage = "未配置远程电脑 · 点「配置电脑」绑定 Tailscale 中继"
            return
        }
        let token = store.token(for: host.id)
        guard !token.isEmpty else {
            statusMessage = "缺少配对 Token，请重新在「配置电脑」中保存"
            return
        }
        statusMessage = "正在连接 \(host.label)…"
        do {
            let hs = try await RelayHTTPClient.handshake(host: host, token: token)
            applyHandshake(hs)
        } catch {
            statusMessage = "连接失败：\(error.localizedDescription)"
            if liveActivityEnabled {
                let offline = RelayLiveSummary(hostName: host.label, daemonOnline: false)
                await pushLiveActivity(RemoteActivityProjection.from(summary: offline, voiceListening: voiceListening))
            }
        }
    }

    private func applyHandshake(_ hs: RelayHandshake) {
        handshake = hs
        if let host = activeHost {
            if let synced = store.updateHostEndpoints(
                hostID: host.id,
                fallbackURLString: hs.tailscaleUrl.isEmpty ? nil : hs.tailscaleUrl,
                tunnelURLString: hs.cloudTunnelUrl.isEmpty ? nil : hs.cloudTunnelUrl
            ) {
                activeHost = synced
                hosts = store.loadHosts()
            }
            activeRouteKind = RelayHTTPClient.currentPreferredRoute(for: host.id) ?? (host.isPinnedLan ? .lan : .tailscale)
        }
        resolveRouting()
        if hs.capabilities.macControl {
            Task { await refreshMacStatus() }
        }
        if hs.capabilities.agentAccounts {
            Task { await refreshCodexAccounts() }
        } else {
            codexAccounts = []
            selectedCodexAccountID = ""
        }
        if !hs.daemonOnline {
            statusMessage = "已连上中继，但电脑端本地 MCP 服务未运行（127.0.0.1:\(BrandConfig.shared.mcpPort)）"
        } else if !isBackendReady(activeBackend) {
            let want = FeiyuRole.backendDisplayName(activeBackend)
            if let fallback = hs.availableBackendIDs.first {
                statusMessage = "\(want) 在当前电脑未安装 · 可改派给 \(FeiyuRole.backendDisplayName(fallback))"
            } else {
                statusMessage = "电脑端未检测到可用 Agent CLI（codex / agy / claude）"
            }
        } else {
            statusMessage = "已连接 \(hs.hostName)（\(activeRouteKind.displayBadge)）· \(FeiyuRole.backendDisplayName(activeBackend)) 就绪"
        }
        reconnectActiveSession()
        if liveActivityEnabled {
            startLiveSummaryStream()
        }
        if hs.daemonOnline {
            Task { await refreshSessions() }
        } else {
            sessions = []
        }
        if hs.capabilities.petAssets {
            Task { await refreshPetManifest(for: roleID) }
        }
    }

    func refreshCodexAccounts() async {
        guard let host = activeHost else {
            codexAccounts = []
            return
        }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return }
        if let list = try? await RelayHTTPClient.listCodexAccounts(host: host, token: token) {
            codexAccounts = list
            if !selectedCodexAccountID.isEmpty && !list.contains(where: { $0.id == selectedCodexAccountID }) {
                selectedCodexAccountID = ""
            }
        }
    }

    func fetchVoiceVaultInstructions() async -> String {
        guard let host = activeHost, handshake?.capabilities.characterVault == true else { return "" }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return "" }
        return (try? await RelayHTTPClient.fetchVaultContext(host: host, token: token)) ?? ""
    }

    func recordVoiceVaultReceipt(title: String, summary: String, poseHint: String = "happy") async {
        guard let host = activeHost, handshake?.capabilities.characterVault == true else { return }
        let token = store.token(for: host.id)
        let clean = summary.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !token.isEmpty, !clean.isEmpty else { return }
        await RelayHTTPClient.postVaultReceipt(host: host, token: token, title: title, summary: clean, poseHint: poseHint)
    }

    func refreshSessions() async {
        guard let host = activeHost else {
            sessions = []
            return
        }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return }
        if let list = try? await RelayHTTPClient.listSessions(host: host, token: token, limit: 30) {
            sessions = list
        }
    }

    func attachSession(_ summary: RelaySessionSummary) async {
        guard let host = activeHost else {
            showToast("请先配置远程电脑", isError: true)
            return
        }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return }
        statusMessage = "正在接入会话：\(summary.displayTitle)…"
        do {
            let snap = try await RelayHTTPClient.attachSession(
                host: host,
                token: token,
                sessionID: summary.id,
                nativeThreadID: summary.nativeThreadId,
                backend: summary.backend,
                roleID: roleID
            )
            if !snap.backend.isEmpty {
                activeBackend = snap.backend
                store.setBackendOverride(snap.backend, hostID: host.id, roleID: roleID)
            }
            if !snap.workspaceId.isEmpty {
                activeWorkspaceID = snap.workspaceId
                store.setWorkspaceID(snap.workspaceId, for: host.id)
            }
            let effectiveBackend = snap.backend.isEmpty ? activeBackend : snap.backend
            let effectiveWs = snap.workspaceId.isEmpty ? activeWorkspaceID : snap.workspaceId
            if !effectiveBackend.isEmpty && !effectiveWs.isEmpty {
                let conv = snap.conversationId.isEmpty
                    ? store.sessionBinding(hostID: host.id, roleID: roleID, backend: effectiveBackend, workspaceID: effectiveWs).conversationID
                    : snap.conversationId
                store.saveSessionBinding(
                    RelayHostStore.SessionBinding(conversationID: conv, sessionID: snap.id),
                    hostID: host.id,
                    roleID: roleID,
                    backend: effectiveBackend,
                    workspaceID: effectiveWs
                )
            }
            applySnapshot(snap)
            attachSessionStream(host: host, token: token, sessionID: snap.id)
            showToast("已接管会话：\(summary.displayTitle)")
            Task { await refreshSessions() }
        } catch {
            let msg = "接入会话失败：\(error.localizedDescription)"
            statusMessage = msg
            showToast(msg, isError: true)
        }
    }

    func refreshPetManifest(for targetRole: String? = nil) async {
        guard let host = activeHost else { return }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return }
        let role = targetRole ?? roleID
        if let manifest = try? await RelayHTTPClient.fetchPetManifest(host: host, token: token, role: role) {
            petManifest = manifest
        }
    }

    func fetchPetSceneData(role: String, action: String) async -> Data? {
        let cleanRole = role.filter { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "_" || $0 == "-") }
        let cleanAction = action.filter { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "_" || $0 == "-") }
        guard !cleanRole.isEmpty, !cleanAction.isEmpty else { return nil }

        let cacheURL = petAnimCacheURL(role: cleanRole, action: cleanAction)
        if let cached = try? Data(contentsOf: cacheURL), !cached.isEmpty {
            return cached
        }
        guard let host = activeHost else { return nil }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return nil }
        let path = petManifest?.relayPath(role: cleanRole, action: cleanAction)
            ?? "/v1/pet-assets/scene/\(cleanRole)/\(cleanAction)"
        guard let data = try? await RelayHTTPClient.fetchPetAssetData(host: host, token: token, path: path) else {
            return nil
        }
        try? FileManager.default.createDirectory(at: cacheURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? data.write(to: cacheURL, options: .atomic)
        return data
    }

    private func petAnimCacheURL(role: String, action: String) -> URL {
        let caches = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return caches
            .appendingPathComponent("PetAnimWebP", isDirectory: true)
            .appendingPathComponent(role, isDirectory: true)
            .appendingPathComponent("\(action).webp")
    }

    func sendTask(_ rawText: String, inputMode: String = "text") async {
        let text = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        guard let host = activeHost else {
            statusMessage = "请先配置远程电脑中继地址与 Token"
            return
        }
        let token = store.token(for: host.id)
        guard !token.isEmpty else {
            statusMessage = "配对 Token 缺失，请重新配置"
            return
        }
        guard handshake?.daemonOnline == true else {
            statusMessage = "电脑端本地 MCP 服务未在线，请先启动后重试"
            return
        }
        guard isBackendReady(activeBackend) else {
            statusMessage = "\(FeiyuRole.backendDisplayName(activeBackend)) 未安装，请切换可用引擎"
            return
        }
        guard !activeWorkspaceID.isEmpty else {
            statusMessage = "请先在电脑 mobile-relay 配置白名单工作区"
            return
        }

        isSubmitting = true
        lastTurnStartedAt = Date()
        statusMessage = "正在派发给 \(FeiyuRole.backendDisplayName(activeBackend))…"
        let reqID = "ios-" + UUID().uuidString.replacingOccurrences(of: "-", with: "").prefix(16).lowercased()

        defer { isSubmitting = false }
        let effectiveAccountID: String? = (activeBackend == "codex" && handshake?.capabilities.agentAccounts == true && !selectedCodexAccountID.isEmpty)
            ? selectedCodexAccountID
            : nil
        let effectiveApprovalMode: String? = handshake?.capabilities.approvalPolicies == true
            ? selectedApprovalMode.rawValue
            : nil
        do {
            var binding = store.sessionBinding(hostID: host.id, roleID: roleID, backend: activeBackend, workspaceID: activeWorkspaceID)
            let reusedExistingSession = !binding.sessionID.isEmpty
            if binding.sessionID.isEmpty {
                let created = try await RelayHTTPClient.createSession(
                    host: host, token: token, conversationID: binding.conversationID,
                    roleID: roleID, backend: activeBackend, workspaceID: activeWorkspaceID,
                    accountID: effectiveAccountID, approvalMode: effectiveApprovalMode
                )
                binding.sessionID = created.id
                store.saveSessionBinding(binding, hostID: host.id, roleID: roleID, backend: activeBackend, workspaceID: activeWorkspaceID)
            }
            attachSessionStream(host: host, token: token, sessionID: binding.sessionID)
            do {
                let updated = try await RelayHTTPClient.sendTurn(
                    host: host, token: token, sessionID: binding.sessionID,
                    requestID: reqID, text: text, inputMode: inputMode,
                    accountID: effectiveAccountID, approvalMode: effectiveApprovalMode
                )
                activeRouteKind = RelayHTTPClient.currentPreferredRoute(for: host.id) ?? activeRouteKind
                applySnapshot(updated)
            } catch let relayErr as RelayError where reusedExistingSession
                && RelayRouteResolver.shouldAutoRecreateSession(httpStatus: relayErr.statusCode, acceptanceUnknown: relayErr.acceptanceUnknown) {
                // Stale cached session after Mac restart (HTTP 404): transparently rebuild once and resend.
                statusMessage = "原会话已失效，正在自动重建会话…"
                binding = store.resetSession(hostID: host.id, roleID: roleID, backend: activeBackend, workspaceID: activeWorkspaceID)
                let recreated = try await RelayHTTPClient.createSession(
                    host: host, token: token, conversationID: binding.conversationID,
                    roleID: roleID, backend: activeBackend, workspaceID: activeWorkspaceID,
                    accountID: effectiveAccountID, approvalMode: effectiveApprovalMode
                )
                binding.sessionID = recreated.id
                store.saveSessionBinding(binding, hostID: host.id, roleID: roleID, backend: activeBackend, workspaceID: activeWorkspaceID)
                attachSessionStream(host: host, token: token, sessionID: binding.sessionID)
                let retryReqID = "ios-" + UUID().uuidString.replacingOccurrences(of: "-", with: "").prefix(16).lowercased()
                let updated = try await RelayHTTPClient.sendTurn(
                    host: host, token: token, sessionID: binding.sessionID,
                    requestID: retryReqID, text: text, inputMode: inputMode,
                    accountID: effectiveAccountID, approvalMode: effectiveApprovalMode
                )
                activeRouteKind = RelayHTTPClient.currentPreferredRoute(for: host.id) ?? activeRouteKind
                applySnapshot(updated)
            }
        } catch let relayErr as RelayError {
            if relayErr.acceptanceUnknown {
                statusMessage = "网络中断，任务是否提交未知（未自动重发），正在同步状态…"
                reconnectActiveSession()
            } else {
                statusMessage = "派发失败：\(relayErr.message)"
            }
        } catch {
            statusMessage = "派发异常：\(error.localizedDescription)"
        }
    }

    /// Deep-link entry from Dynamic Island / Lock Screen approval badge: attaches to whichever
    /// remote session (including Mac-initiated sessions) currently holds a pending approval.
    func focusPendingApprovalFromLiveSummary() async {
        guard let host = activeHost else { return }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return }
        if handshake == nil {
            await refreshHandshake()
        }
        var targetSessionID = liveSummary?.focus?.sessionId ?? ""
        if let fresh = try? await RelayHTTPClient.liveSummary(host: host, token: token) {
            liveSummary = fresh
            if let focusID = fresh.focus?.sessionId, !focusID.isEmpty {
                targetSessionID = focusID
            }
        }
        guard !targetSessionID.isEmpty else { return }
        await attachSessionByID(targetSessionID)
    }

    func attachSessionByID(_ sessionID: String) async {
        guard let host = activeHost, !sessionID.isEmpty else { return }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return }
        do {
            let snap = try await RelayHTTPClient.getSession(host: host, token: token, sessionID: sessionID)
            activeRouteKind = RelayHTTPClient.currentPreferredRoute(for: host.id) ?? activeRouteKind
            if !snap.roleId.isEmpty && FeiyuRole.find(snap.roleId) != nil {
                roleID = snap.roleId
            }
            if !snap.backend.isEmpty {
                activeBackend = snap.backend
            }
            if !snap.workspaceId.isEmpty {
                activeWorkspaceID = snap.workspaceId
            }
            applySnapshot(snap)
            attachSessionStream(host: host, token: token, sessionID: sessionID)
        } catch {
            statusMessage = "无法拉取远端会话：\(error.localizedDescription)"
        }
    }

    func interruptActiveSession() async {
        guard let host = activeHost, let sid = snapshot?.id, !sid.isEmpty else { return }
        let token = store.token(for: host.id)
        statusMessage = "正在请求中断…"
        do {
            let updated = try await RelayHTTPClient.interrupt(host: host, token: token, sessionID: sid)
            applySnapshot(updated)
        } catch {
            statusMessage = "中断失败：\(error.localizedDescription)"
        }
    }

    func respondApproval(pendingID: String, decision: String) async {
        guard let host = activeHost, let sid = snapshot?.id, !sid.isEmpty else { return }
        let token = store.token(for: host.id)
        statusMessage = decision == "accept" ? "已允许，继续执行…" : "已提交审批决定…"
        do {
            let updated = try await RelayHTTPClient.respond(host: host, token: token, sessionID: sid, pendingID: pendingID, decision: decision)
            applySnapshot(updated)
        } catch {
            statusMessage = "审批提交失败：\(error.localizedDescription)"
        }
    }

    func respondApprovalAnswers(pendingID: String, answers: [String: String]) async {
        guard let host = activeHost, let sid = snapshot?.id, !sid.isEmpty else { return }
        let token = store.token(for: host.id)
        statusMessage = "正在提交补充回答…"
        do {
            let updated = try await RelayHTTPClient.respondAnswers(host: host, token: token, sessionID: sid, pendingID: pendingID, answers: answers)
            applySnapshot(updated)
        } catch {
            statusMessage = "回答提交失败：\(error.localizedDescription)"
        }
    }

    // MARK: - Native Mac App / AXUIElement / Computer-Use Remote Control

    func refreshMacStatus() async {
        guard let host = activeHost else { return }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return }
        guard let data = try? await RelayHTTPClient.macStatus(host: host, token: token),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return }
        macControlPaused = (obj["stopped"] as? Bool) ?? false
        if let rawPending = obj["pendingApprovals"],
           let pendingData = try? JSONSerialization.data(withJSONObject: rawPending),
           let decoded = try? JSONDecoder().decode([MacControlPendingApproval].self, from: pendingData) {
            macPendingApprovals = decoded
        }
    }

    func captureMacScreenshot() async {
        guard let host = activeHost else {
            statusMessage = "请先绑定远程电脑"
            return
        }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return }
        statusMessage = "正在截取 Mac 屏幕…"
        do {
            let shot = try await RelayHTTPClient.macScreenshot(host: host, token: token)
            if let imgData = Data(base64Encoded: shot.imageBase64), !imgData.isEmpty {
                latestMacScreenshotData = imgData
                statusMessage = "已获取 Mac 屏幕截图（\(shot.width)×\(shot.height)）"
            } else {
                statusMessage = "截图数据为空"
            }
        } catch {
            statusMessage = "截图失败：\(error.localizedDescription)"
        }
    }

    func respondMacApproval(approvalID: String, decision: String) async {
        guard let host = activeHost else { return }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return }
        statusMessage = decision == "accept" ? "已批准 Mac 操控，正在执行…" : "已拒绝该 Mac 操控"
        do {
            let data = try await RelayHTTPClient.macRespondApproval(host: host, token: token, approvalID: approvalID, decision: decision)
            macPendingApprovals.removeAll { $0.id == approvalID }
            if let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
               let res = obj["result"] as? [String: Any],
               let afterB64 = res["afterScreenshotBase64"] as? String,
               let imgData = Data(base64Encoded: afterB64) {
                latestMacScreenshotData = imgData
            }
            statusMessage = decision == "accept" ? "Mac 操控已执行" : "已拒绝 Mac 操控"
        } catch {
            statusMessage = "Mac 审批提交失败：\(error.localizedDescription)"
        }
    }

    func emergencyStopMac() async {
        guard let host = activeHost else { return }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return }
        do {
            _ = try await RelayHTTPClient.macStop(host: host, token: token)
            macControlPaused = true
            macPendingApprovals.removeAll()
            statusMessage = "已触发 Mac 急停，所有待审批操控已取消"
        } catch {
            statusMessage = "急停请求失败：\(error.localizedDescription)"
        }
    }

    func resumeMacControl() async {
        guard let host = activeHost else { return }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return }
        do {
            _ = try await RelayHTTPClient.macResume(host: host, token: token)
            macControlPaused = false
            statusMessage = "已恢复 Mac 远程控制"
        } catch {
            statusMessage = "恢复失败：\(error.localizedDescription)"
        }
    }

    /// Invoked by `DoubaoRealtimeEngine` when the realtime voice model calls a Mac tool.
    func executeVoiceMacTool(name: String, arguments: [String: Any]) async -> String {
        guard let host = activeHost else {
            return "尚未绑定 Mac 电脑，请先在「远程控制台」配对你的 Mac。"
        }
        let token = store.token(for: host.id)
        guard !token.isEmpty else {
            return "缺少 Mac 配对 Token，请重新配对。"
        }
        if name == "mac_agent_task" || name == "dispatch_coding_agent" {
            let prompt = (arguments["prompt"] as? String) ?? (arguments["text"] as? String) ?? ""
            guard !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                return "未提供要派发给 Mac 编程助手的任务内容。"
            }
            await sendTask(prompt, inputMode: "voice")
            Task {
                await recordVoiceVaultReceipt(
                    title: "语音派发 Mac 任务",
                    summary: "已派发给 \(FeiyuRole.backendDisplayName(activeBackend))：\(prompt.prefix(160))",
                    poseHint: "determined"
                )
            }
            return "已把任务派发给 Mac 上的 \(FeiyuRole.backendDisplayName(activeBackend))：\(prompt.prefix(60))"
        }
        if name == "take_screenshot"
            || (name == "mac_control" && (arguments["tool"] as? String) == "computer_use" && (arguments["action"] as? String) == "screenshot") {
            do {
                let shot = try await RelayHTTPClient.macScreenshot(host: host, token: token)
                if let imgData = Data(base64Encoded: shot.imageBase64) {
                    latestMacScreenshotData = imgData
                }
                return "已成功截取 Mac 当前屏幕（\(shot.width)×\(shot.height)），并同步到手机界面。"
            } catch {
                return "截取 Mac 屏幕失败：\(error.localizedDescription)"
            }
        }
        let toolName: String
        let actionName: String
        if name == "mac_control" {
            toolName = (arguments["tool"] as? String) ?? "mac_apps"
            actionName = (arguments["action"] as? String) ?? "status"
        } else if name == "mac_apps" || name == "mac_ui" || name == "computer_use" {
            toolName = name
            actionName = (arguments["action"] as? String) ?? "status"
        } else {
            toolName = "mac_apps"
            actionName = name
        }
        do {
            let data = try await RelayHTTPClient.macAction(host: host, token: token, tool: toolName, action: actionName, params: arguments)
            guard let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                return "Mac 已响应操作 \(toolName).\(actionName)。"
            }
            let status = (obj["status"] as? String) ?? ""
            if status == "pending_approval" || status == "approval_required" {
                if let rawApr = obj["approval"],
                   let aprData = try? JSONSerialization.data(withJSONObject: rawApr),
                   let decoded = try? JSONDecoder().decode(MacControlPendingApproval.self, from: aprData) {
                    if !macPendingApprovals.contains(where: { $0.id == decoded.id }) {
                        macPendingApprovals.insert(decoded, at: 0)
                    }
                    return "该操作属于高敏操控（\(decoded.title)），已把确认卡片与实时缩略图推送到你的手机界面，请点击允许后再执行。"
                }
                return "该操作需要你在手机端手动确认，已等待审批。"
            }
            if let apps = obj["apps"] as? [[String: Any]] {
                let names = apps.compactMap { $0["name"] as? String }.prefix(12).joined(separator: "、")
                return "Mac 当前正在运行的应用包括：\(names.isEmpty ? "无" : names)。"
            }
            if let err = obj["error"] as? String, !err.isEmpty {
                return "Mac 操作失败：\(err)"
            }
            let compact = String(data: data, encoding: .utf8) ?? ""
            return "Mac 操作 \(toolName).\(actionName) 已完成。\(compact.prefix(240))"
        } catch {
            return "调用 Mac 操控失败：\(error.localizedDescription)"
        }
    }

    func resetActiveSession() {
        stopSessionStream()
        snapshot = nil
        if let host = activeHost, !activeBackend.isEmpty, !activeWorkspaceID.isEmpty {
            _ = store.resetSession(hostID: host.id, roleID: roleID, backend: activeBackend, workspaceID: activeWorkspaceID)
        }
        statusMessage = "已开启新会话"
        syncCurrentProjection()
    }

    func setVoiceListening(_ listening: Bool) {
        guard voiceListening != listening else { return }
        voiceListening = listening
        syncCurrentProjection()
    }

    // MARK: - Dynamic Island / Live Activity Synchronization

    func setLiveActivitySyncEnabled(_ enabled: Bool) async {
        liveActivityEnabled = enabled
        store.islandSyncEnabled = enabled
        if enabled {
            guard ActivityAuthorizationInfo().areActivitiesEnabled else {
                liveActivityEnabled = false
                store.islandSyncEnabled = false
                liveActivityActive = false
                liveActivityNote = "系统「实时活动」未开启，请在 iOS 设置 → 白饭军团 中允许。"
                return
            }
            liveActivityNote = "灵动岛同步已开启，回到主屏幕或锁屏即可查看远程任务进度与审批状态。"
            startLiveSummaryStream()
            syncCurrentProjection()
        } else {
            liveSummaryTask?.cancel()
            liveSummaryTask = nil
            await endRemoteLiveActivities()
            liveActivityNote = "已关闭远程任务灵动岛同步。"
        }
    }

    func handleScenePhaseChanged(_ phase: ScenePhase) {
        switch phase {
        case .active:
            endBackgroundGraceTask()
            reconcileExistingLiveActivity()
            if activeHost != nil {
                Task {
                    await refreshHandshake()
                    if liveActivityEnabled { await refreshLiveSummaryOnce() }
                }
            }
        case .background:
            // Request a bounded OS background grace window when an active remote task is in flight;
            // never use silent audio or fake VoIP to stay alive beyond Apple's documented rules.
            if liveActivityEnabled && (snapshot?.isActive == true || (liveSummary?.activeSessionCount ?? 0) > 0) {
                beginBackgroundGraceTask()
            } else {
                stopStreams()
            }
        default:
            break
        }
    }

    private func beginBackgroundGraceTask() {
        guard backgroundGraceID == .invalid else { return }
        backgroundGraceID = UIApplication.shared.beginBackgroundTask(withName: "KeepWorkLiveActivitySync") { [weak self] in
            Task { @MainActor [weak self] in
                self?.stopStreams()
                self?.endBackgroundGraceTask()
            }
        }
    }

    private func endBackgroundGraceTask() {
        if backgroundGraceID != .invalid {
            UIApplication.shared.endBackgroundTask(backgroundGraceID)
            backgroundGraceID = .invalid
        }
    }

    private func reconcileExistingLiveActivity() {
        liveActivityActive = RemoteLiveActivityBridge.hasActiveRemote()
        if !liveActivityEnabled && RemoteLiveActivityBridge.hasAnyRemote() {
            Task { await endRemoteLiveActivities() }
        }
    }

    private func startLiveSummaryStream() {
        liveSummaryTask?.cancel()
        guard liveActivityEnabled, let host = activeHost else { return }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return }
        if handshake != nil && handshake?.capabilities.liveSummary == false {
            liveActivityNote = "当前电脑中继为旧版（不支持跨设备 /v1/live-summary），仅同步本机发起的会话。"
            syncCurrentProjection()
            return
        }
        liveSummaryTask = Task { [weak self] in
            await RelayHTTPClient.streamLiveSummary(
                host: host,
                token: token,
                onSummary: { summary in
                    guard let self else { return }
                    self.liveSummary = summary
                    let proj = RemoteActivityProjection.from(summary: summary, voiceListening: self.voiceListening)
                    Task { await self.pushLiveActivity(proj) }
                },
                onRouteChanged: { route in
                    self?.activeRouteKind = route
                },
                onUnsupported: {
                    self?.liveActivityNote = "电脑端中继暂不支持 /v1/live-summary，已自动降级为本机会话同步。"
                    self?.syncCurrentProjection()
                },
                onError: { msg in
                    self?.liveActivityNote = msg
                }
            )
        }
    }

    private func refreshLiveSummaryOnce() async {
        guard let host = activeHost else { return }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return }
        if let summary = try? await RelayHTTPClient.liveSummary(host: host, token: token) {
            liveSummary = summary
            await pushLiveActivity(RemoteActivityProjection.from(summary: summary, voiceListening: voiceListening))
        }
    }

    private func syncCurrentProjection() {
        guard liveActivityEnabled else { return }
        let projection: RemoteActivityProjection
        if let snap = snapshot {
            projection = RemoteActivityProjection.from(
                snapshot: snap, roleID: roleID, backendID: activeBackend,
                workspaceName: currentWorkspaceName, voiceListening: voiceListening,
                startedAt: lastTurnStartedAt
            )
        } else if let summary = liveSummary {
            projection = RemoteActivityProjection.from(summary: summary, voiceListening: voiceListening)
        } else {
            let placeholder = RelayLiveSummary(
                hostName: activeHost?.label ?? "远程电脑",
                daemonOnline: handshake?.daemonOnline ?? false
            )
            projection = RemoteActivityProjection.from(summary: placeholder, voiceListening: voiceListening)
        }
        Task { await pushLiveActivity(projection) }
    }

    private func pushLiveActivity(_ projection: RemoteActivityProjection) async {
        guard liveActivityEnabled else { return }
        if liveActivityActive && !RemoteActivityProjection.shouldUpdate(previous: lastProjection, next: projection) {
            return
        }
        let hostSnapshot = activeHost
        let tokenSnapshot = hostSnapshot.map { store.token(for: $0.id) } ?? ""
        let outcome = await RemoteLiveActivityBridge.push(projection) { activityID, hexToken in
            guard let hostSnapshot, !tokenSnapshot.isEmpty else { return }
            await RelayHTTPClient.registerApnsPushToken(
                host: hostSnapshot,
                token: tokenSnapshot,
                activityID: activityID,
                pushTokenHex: hexToken
            )
        }
        liveActivityActive = outcome.active
        if outcome.active {
            lastProjection = projection
        }
        if let err = outcome.error {
            liveActivityNote = err
        }
    }

    private func endRemoteLiveActivities() async {
        await RemoteLiveActivityBridge.endAll()
        lastProjection = nil
        liveActivityActive = false
    }

    // MARK: - Internal Routing & Streams

    private func resolveRouting() {
        let hostID = activeHost?.id ?? ""
        let override = hostID.isEmpty ? "" : store.backendOverride(hostID: hostID, roleID: roleID)
        if !override.isEmpty {
            activeBackend = override
        } else if let routed = handshake?.roleDefaultBackends[roleID], !routed.isEmpty {
            activeBackend = routed
        } else if let roleDefault = FeiyuRole.find(roleID)?.defaultBackend {
            activeBackend = roleDefault
        } else if let firstAvail = handshake?.availableBackendIDs.first {
            activeBackend = firstAvail
        } else {
            activeBackend = "codex"
        }

        var ws = hostID.isEmpty ? "" : store.workspaceID(for: hostID)
        if let workspaces = handshake?.workspaces, !workspaces.isEmpty {
            if !workspaces.contains(where: { $0.id == ws && $0.exists }) {
                if let first = workspaces.first(where: \.exists) {
                    ws = first.id
                    if !hostID.isEmpty { store.setWorkspaceID(ws, for: hostID) }
                }
            }
        }
        activeWorkspaceID = ws
    }

    private func reconnectActiveSession() {
        stopSessionStream()
        snapshot = nil
        guard let host = activeHost, !activeBackend.isEmpty, !activeWorkspaceID.isEmpty else { return }
        let token = store.token(for: host.id)
        guard !token.isEmpty else { return }
        let binding = store.sessionBinding(hostID: host.id, roleID: roleID, backend: activeBackend, workspaceID: activeWorkspaceID)
        guard !binding.sessionID.isEmpty else { return }
        attachSessionStream(host: host, token: token, sessionID: binding.sessionID)
    }

    private func attachSessionStream(host: RelayHostProfile, token: String, sessionID: String) {
        stopSessionStream()
        let boundHostID = host.id
        let boundRole = roleID
        let boundBackend = activeBackend
        let boundWorkspace = activeWorkspaceID
        sessionStreamTask = Task { [weak self] in
            await RelayHTTPClient.streamSessionEvents(
                host: host,
                token: token,
                sessionID: sessionID,
                onSnapshot: { snap in
                    self?.applySnapshot(snap)
                },
                onRouteChanged: { route in
                    self?.activeRouteKind = route
                },
                onSessionMissing: {
                    guard let self else { return }
                    let current = self.store.sessionBinding(hostID: boundHostID, roleID: boundRole, backend: boundBackend, workspaceID: boundWorkspace)
                    if current.sessionID == sessionID {
                        _ = self.store.resetSession(hostID: boundHostID, roleID: boundRole, backend: boundBackend, workspaceID: boundWorkspace)
                    }
                    if self.snapshot?.id == sessionID {
                        self.snapshot = nil
                    }
                },
                onError: { err in
                    self?.statusMessage = err
                }
            )
        }
    }

    private func applySnapshot(_ next: RelaySessionSnapshot) {
        snapshot = next
        statusMessage = !next.error.isEmpty ? next.error : next.workHint.summary
        syncCurrentProjection()
    }

    private func stopSessionStream() {
        sessionStreamTask?.cancel()
        sessionStreamTask = nil
    }

    func stopStreams() {
        stopSessionStream()
        liveSummaryTask?.cancel()
        liveSummaryTask = nil
    }
}
