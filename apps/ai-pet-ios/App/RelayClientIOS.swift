import ActivityKit
import Foundation
import Security
import SwiftUI
import UIKit
import AIPetCore

struct RelayHostProfile: Identifiable, Codable, Equatable, Sendable {
    let id: String
    var label: String
    var baseURLString: String
}

struct RelayError: LocalizedError, Sendable {
    let message: String
    let statusCode: Int
    let code: String
    let acceptanceUnknown: Bool

    var errorDescription: String? { message }
}

private enum RelayKeychain {
    private static let service = "com.keepwork.extension.mobile.relay-token"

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
        let cleanToken = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard cleanToken.count >= 24 else {
            throw RelayError(message: "配对 Token 长度至少 24 位", statusCode: 0, code: "INVALID_TOKEN", acceptanceUnknown: false)
        }
        let cleanLabel = label.trimmingCharacters(in: .whitespacesAndNewlines)
        let id = (existingID?.isEmpty == false) ? existingID! : "host-" + UUID().uuidString.prefix(8).lowercased()
        let profile = RelayHostProfile(
            id: id,
            label: cleanLabel.isEmpty ? (normalized.host ?? "远程电脑") : cleanLabel,
            baseURLString: normalized.absoluteString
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

    static func handshake(host: RelayHostProfile, token: String) async throws -> RelayHandshake {
        let data = try await request(host: host, token: token, method: "GET", path: "/v1/handshake?probe=executable", body: nil)
        return try JSONDecoder().decode(RelayHandshake.self, from: data)
    }

    static func liveSummary(host: RelayHostProfile, token: String) async throws -> RelayLiveSummary {
        let data = try await request(host: host, token: token, method: "GET", path: "/v1/live-summary", body: nil)
        return try JSONDecoder().decode(RelayLiveSummary.self, from: data)
    }

    static func createSession(host: RelayHostProfile, token: String, conversationID: String,
                              roleID: String, backend: String, workspaceID: String) async throws -> RelaySessionSnapshot {
        let body: [String: Any] = [
            "conversationId": conversationID,
            "roleId": roleID,
            "backend": backend,
            "workspaceId": workspaceID,
            "mode": "craft",
        ]
        let data = try await request(host: host, token: token, method: "POST", path: "/v1/sessions", body: body)
        return try JSONDecoder().decode(RelaySessionSnapshot.self, from: data)
    }

    static func sendTurn(host: RelayHostProfile, token: String, sessionID: String,
                         requestID: String, text: String, inputMode: String) async throws -> RelaySessionSnapshot {
        let encodedID = sessionID.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? sessionID
        let body: [String: Any] = [
            "requestId": requestID,
            "text": text,
            "inputMode": inputMode == "voice" ? "voice" : "text",
        ]
        let data = try await request(host: host, token: token, method: "POST", path: "/v1/sessions/\(encodedID)/turns", body: body)
        if let wrapped = try? JSONDecoder().decode(TurnReplyPayload.self, from: data), let sess = wrapped.session {
            return sess
        }
        return try JSONDecoder().decode(RelaySessionSnapshot.self, from: data)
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

    static func streamSessionEvents(
        host: RelayHostProfile,
        token: String,
        sessionID: String,
        onSnapshot: @escaping @MainActor (RelaySessionSnapshot) -> Void,
        onError: @escaping @MainActor (String) -> Void
    ) async {
        let encodedID = sessionID.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? sessionID
        var backoff: UInt64 = 2
        while !Task.isCancelled {
            do {
                let req = try buildRequest(host: host, token: token, method: "GET", path: "/v1/sessions/\(encodedID)/events", body: nil, acceptNDJSON: true)
                let (bytes, response) = try await streamSession.bytes(for: req)
                guard let http = response as? HTTPURLResponse else { throw URLError(.badServerResponse) }
                if !(200..<300).contains(http.statusCode) {
                    await onError("状态流 HTTP \(http.statusCode)")
                    if http.statusCode == 401 || http.statusCode == 403 || http.statusCode == 404 { return }
                } else {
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
                }
            } catch {
                if Task.isCancelled { return }
                await onError("状态流重连中…")
            }
            if Task.isCancelled { return }
            try? await Task.sleep(for: .seconds(backoff))
            backoff = min(15, backoff * 2)
        }
    }

    static func streamLiveSummary(
        host: RelayHostProfile,
        token: String,
        onSummary: @escaping @MainActor (RelayLiveSummary) -> Void,
        onUnsupported: @escaping @MainActor () -> Void,
        onError: @escaping @MainActor (String) -> Void
    ) async {
        var backoff: UInt64 = 2
        while !Task.isCancelled {
            do {
                let req = try buildRequest(host: host, token: token, method: "GET", path: "/v1/live-summary/events", body: nil, acceptNDJSON: true)
                let (bytes, response) = try await streamSession.bytes(for: req)
                guard let http = response as? HTTPURLResponse else { throw URLError(.badServerResponse) }
                if http.statusCode == 404 {
                    // Graceful cross-version downgrade when talking to a Phase 1 relay (v0.1.0).
                    await onUnsupported()
                    return
                }
                if !(200..<300).contains(http.statusCode) {
                    await onError("灵动岛同步流 HTTP \(http.statusCode)")
                    if http.statusCode == 401 || http.statusCode == 403 { return }
                } else {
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
                }
            } catch {
                if Task.isCancelled { return }
                await onError("灵动岛同步重连中…")
            }
            if Task.isCancelled { return }
            try? await Task.sleep(for: .seconds(backoff))
            backoff = min(15, backoff * 2)
        }
    }

    private static func buildRequest(host: RelayHostProfile, token: String, method: String,
                                     path: String, body: [String: Any]?, acceptNDJSON: Bool = false) throws -> URLRequest {
        guard let base = RelayURLValidator.normalizeHTTPS(host.baseURLString),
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
                                path: String, body: [String: Any]?) async throws -> Data {
        let req = try buildRequest(host: host, token: token, method: method, path: path, body: body)
        let (data, response) = try await session.data(for: req)
        guard let http = response as? HTTPURLResponse else {
            throw RelayError(message: "无效响应", statusCode: 0, code: "BAD_RESPONSE", acceptanceUnknown: false)
        }
        guard (200..<300).contains(http.statusCode) else {
            let errObj = try? JSONDecoder().decode(RelayErrorPayload.self, from: data)
            throw RelayError(
                message: errObj?.error ?? "请求失败 HTTP \(http.statusCode)",
                statusCode: http.statusCode,
                code: errObj?.code ?? "",
                acceptanceUnknown: errObj?.acceptanceUnknown ?? false
            )
        }
        return data
    }
}

private enum RemoteLiveActivityBridge {
    static func push(_ projection: RemoteActivityProjection) async -> (active: Bool, error: String?) {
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
        do {
            _ = try Activity.request(
                attributes: PetActivityAttributes(petID: projection.roleID, sessionID: UUID().uuidString, kind: .remoteTask),
                content: content,
                pushType: nil
            )
            return (true, nil)
        } catch {
            return (false, "无法开启灵动岛同步：\(error.localizedDescription)")
        }
    }

    static func endAll() async {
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
    @Published var statusMessage: String = "未配置远程电脑"
    @Published var isSubmitting: Bool = false
    @Published var liveActivityEnabled: Bool = false
    @Published var liveActivityActive: Bool = false
    @Published var liveActivityNote: String = ""
    @Published var voiceListening: Bool = false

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
    }

    func selectHost(_ hostID: String) {
        store.setActiveHost(id: hostID)
        activeHost = store.activeHost()
        handshake = nil
        snapshot = nil
        liveSummary = nil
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

    func removeHost(id: String) {
        store.removeHost(id: id)
        hosts = store.loadHosts()
        activeHost = store.activeHost()
        handshake = nil
        snapshot = nil
        liveSummary = nil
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
        resolveRouting()
        if !hs.daemonOnline {
            statusMessage = "已连上中继，但电脑端 keepwork-mcp 未运行（127.0.0.1:8089）"
        } else if !isBackendReady(activeBackend) {
            let want = FeiyuRole.backendDisplayName(activeBackend)
            if let fallback = hs.availableBackendIDs.first {
                statusMessage = "\(want) 在当前电脑未安装 · 可改派给 \(FeiyuRole.backendDisplayName(fallback))"
            } else {
                statusMessage = "电脑端未检测到可用 Agent CLI（codex / agy / claude）"
            }
        } else {
            statusMessage = "已连接 \(hs.hostName) · \(FeiyuRole.backendDisplayName(activeBackend)) 就绪"
        }
        reconnectActiveSession()
        if liveActivityEnabled {
            startLiveSummaryStream()
        }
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
            statusMessage = "电脑端 keepwork-mcp 未在线，请先启动后重试"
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
        do {
            var binding = store.sessionBinding(hostID: host.id, roleID: roleID, backend: activeBackend, workspaceID: activeWorkspaceID)
            if binding.sessionID.isEmpty {
                let created = try await RelayHTTPClient.createSession(
                    host: host, token: token, conversationID: binding.conversationID,
                    roleID: roleID, backend: activeBackend, workspaceID: activeWorkspaceID
                )
                binding.sessionID = created.id
                store.saveSessionBinding(binding, hostID: host.id, roleID: roleID, backend: activeBackend, workspaceID: activeWorkspaceID)
            }
            attachSessionStream(host: host, token: token, sessionID: binding.sessionID)
            let updated = try await RelayHTTPClient.sendTurn(
                host: host, token: token, sessionID: binding.sessionID,
                requestID: reqID, text: text, inputMode: inputMode
            )
            applySnapshot(updated)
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
                liveActivityNote = "系统「实时活动」未开启，请在 iOS 设置 → KeepWork Extension 中允许。"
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
        let outcome = await RemoteLiveActivityBridge.push(projection)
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
        sessionStreamTask = Task { [weak self] in
            await RelayHTTPClient.streamSessionEvents(
                host: host,
                token: token,
                sessionID: sessionID,
                onSnapshot: { snap in
                    self?.applySnapshot(snap)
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
