import Foundation

/// Strict HTTPS URL validator for keepwork-mobile-relay/v1.
/// Never permits cleartext HTTP, embedded credentials, query strings, or fragments.
public enum RelayURLValidator {
    public static func normalizeHTTPS(_ raw: String) -> URL? {
        var trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        while trimmed.hasSuffix("/") { trimmed.removeLast() }
        guard !trimmed.isEmpty,
              let components = URLComponents(string: trimmed),
              components.scheme?.lowercased() == "https",
              let host = components.host, !host.isEmpty,
              components.user == nil, components.password == nil,
              components.query == nil, components.fragment == nil,
              let url = components.url else {
            return nil
        }
        return url
    }

    public static func maskedToken(_ token: String) -> String {
        let clean = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard clean.count > 6 else { return "••••" }
        return "••••" + clean.suffix(4)
    }

    /// Normalizes a 64-character hex SHA-256 certificate fingerprint; returns empty string if invalid.
    public static func normalizeSHA256(_ raw: String?) -> String {
        guard let raw else { return "" }
        let cleaned = raw
            .replacingOccurrences(of: ":", with: "")
            .replacingOccurrences(of: " ", with: "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        guard cleaned.count == 64 else { return "" }
        for scalar in cleaned.unicodeScalars {
            let v = scalar.value
            let isHex = (v >= 48 && v <= 57) || (v >= 97 && v <= 102)
            if !isHex { return "" }
        }
        return cleaned
    }

    /// Returns true only for RFC1918 private LAN IPv4 addresses (10/8, 172.16/12, 192.168/16).
    public static func isPrivateLanIPv4(_ ip: String) -> Bool {
        let parts = ip.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 4 else { return false }
        let nums = parts.compactMap { Int($0) }
        guard nums.count == 4, nums.allSatisfy({ $0 >= 0 && $0 <= 255 }) else { return false }
        let (a, b) = (nums[0], nums[1])
        if a == 10 { return true }
        if a == 172 && b >= 16 && b <= 31 { return true }
        return a == 192 && b == 168
    }

    public static func constantTimeEquals(_ a: String, _ b: String) -> Bool {
        let ba = Array(a.utf8)
        let bb = Array(b.utf8)
        guard ba.count == bb.count, !ba.isEmpty else { return false }
        var diff: UInt8 = 0
        for i in 0..<ba.count {
            diff |= ba[i] ^ bb[i]
        }
        return diff == 0
    }
}

public enum RelayRouteKind: String, Codable, Equatable, Hashable, Sendable {
    case lan
    case tailscale
    case cloudTunnel

    public var displayBadge: String {
        switch self {
        case .lan: return "Wi-Fi 直连"
        case .tailscale: return "Tailscale 远程"
        case .cloudTunnel: return "云端加密隧道"
        }
    }
}

public struct RelayEndpointCandidate: Equatable, Sendable {
    public let kind: RelayRouteKind
    public let baseURLString: String
    public let pinnedCertSha256: String?

    public init(kind: RelayRouteKind, baseURLString: String, pinnedCertSha256: String? = nil) {
        self.kind = kind
        self.baseURLString = baseURLString
        let pin = RelayURLValidator.normalizeSHA256(pinnedCertSha256)
        self.pinnedCertSha256 = pin.isEmpty ? nil : pin
    }

    public var usesPinnedTLS: Bool {
        kind == .lan && (pinnedCertSha256?.count == 64)
    }
}

/// Pure route-selection and failover policy shared between unit tests and iOS relay client.
public enum RelayRouteResolver {
    public static func candidates(
        baseURLString: String,
        certSha256: String?,
        fallbackURLString: String?,
        tunnelURLString: String? = nil,
        preferredKind: RelayRouteKind? = nil
    ) -> [RelayEndpointCandidate] {
        var list: [RelayEndpointCandidate] = []
        let pin = RelayURLValidator.normalizeSHA256(certSha256)
        if let primaryURL = RelayURLValidator.normalizeHTTPS(baseURLString) {
            let primaryKind: RelayRouteKind = pin.count == 64 ? .lan : .tailscale
            list.append(RelayEndpointCandidate(
                kind: primaryKind,
                baseURLString: primaryURL.absoluteString,
                pinnedCertSha256: primaryKind == .lan ? pin : nil
            ))
        }
        if let rawFallback = fallbackURLString,
           let fallbackURL = RelayURLValidator.normalizeHTTPS(rawFallback),
           !list.contains(where: { $0.baseURLString == fallbackURL.absoluteString }) {
            list.append(RelayEndpointCandidate(
                kind: .tailscale,
                baseURLString: fallbackURL.absoluteString,
                pinnedCertSha256: nil
            ))
        }
        if let rawTunnel = tunnelURLString,
           let tunnelURL = RelayURLValidator.normalizeHTTPS(rawTunnel),
           !list.contains(where: { $0.baseURLString == tunnelURL.absoluteString }) {
            list.append(RelayEndpointCandidate(
                kind: .cloudTunnel,
                baseURLString: tunnelURL.absoluteString,
                pinnedCertSha256: nil
            ))
        }
        if let preferredKind,
           let idx = list.firstIndex(where: { $0.kind == preferredKind }),
           idx > 0 {
            let preferred = list.remove(at: idx)
            list.insert(preferred, at: 0)
        }
        return list
    }

    /// Only failover on unreachable transport failures where the request was not accepted by the peer.
    public static func shouldFailover(
        httpStatus: Int?,
        isTransportUnreachable: Bool,
        acceptanceUnknown: Bool
    ) -> Bool {
        if acceptanceUnknown { return false }
        if let httpStatus {
            // Never failover across auth/client/server HTTP errors — the host was reachable.
            return httpStatus == 0 && isTransportUnreachable
        }
        return isTransportUnreachable
    }

    /// Stale cached session IDs (after Mac MCP restart) return HTTP 404 with acceptanceUnknown=false.
    public static func shouldAutoRecreateSession(httpStatus: Int, acceptanceUnknown: Bool) -> Bool {
        httpStatus == 404 && !acceptanceUnknown
    }

    /// Both "completed" and "idle" signify finished agent turns eligible for optional TTS playback.
    public static func isSpeakableCompletionStatus(_ status: String) -> Bool {
        let normalized = status.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return normalized == "completed" || normalized == "idle"
    }
}

public struct FeiyuRole: Identifiable, Equatable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let defaultBackend: String?
    public let focus: String

    public static let all: [FeiyuRole] = [
        FeiyuRole(id: "gpt", name: "小龙女", defaultBackend: "codex", focus: "主力编码与终端执行"),
        FeiyuRole(id: "gemini", name: "哈基米", defaultBackend: "gemini", focus: "Antigravity 编排与设计"),
        FeiyuRole(id: "claude", name: "圣女果", defaultBackend: "claude", focus: "架构重构与代码审查"),
        FeiyuRole(id: "deepseek", name: "大肥鱼", defaultBackend: "deepseek", focus: "数学与工程分析"),
        FeiyuRole(id: "qwen", name: "千金金", defaultBackend: "qwen", focus: "运营与脚本任务"),
        FeiyuRole(id: "kimi", name: "小狐狸", defaultBackend: "kimi", focus: "档案与资料研究"),
        FeiyuRole(id: "glm", name: "嘎拉吗", defaultBackend: nil, focus: "知识与信息结构"),
        FeiyuRole(id: "minimax", name: "小田螺", defaultBackend: nil, focus: "音乐与舞台"),
        FeiyuRole(id: "grok", name: "大小姐", defaultBackend: nil, focus: "天文与科普"),
    ]

    public static func find(_ id: String) -> FeiyuRole? {
        all.first { $0.id == id }
    }

    public static func displayName(_ id: String) -> String {
        find(id)?.name ?? (id.isEmpty ? "AI 桌宠" : id)
    }

    public static func backendDisplayName(_ id: String) -> String {
        switch id {
        case "": return "未选择"
        case "codex": return "Codex"
        case "gemini": return "Antigravity"
        case "claude": return "Claude Code"
        case "deepseek": return "DeepSeek"
        case "qwen": return "Qwen Code"
        case "kimi": return "Kimi CLI"
        case "cursor": return "Cursor"
        case "opencode": return "OpenCode"
        case "trae": return "Trae"
        case "copilot": return "Copilot"
        case "workbuddy": return "WorkBuddy"
        case "codebuddy": return "CodeBuddy"
        default: return id
        }
    }
}

public enum RemoteTaskPhase: String, Codable, Hashable, Sendable {
    case idle
    case listening
    case running
    case waitingApproval
    case completed
    case error
    case offline

    public var petPose: DemoPose {
        switch self {
        case .idle: return .idle
        case .listening: return .listening
        case .running, .waitingApproval: return .thinking
        case .completed: return .happy
        case .error: return .error
        case .offline: return .sleeping
        }
    }

    public var defaultHeadline: String {
        switch self {
        case .idle: return "待命中"
        case .listening: return "连续语音收音中"
        case .running: return "正在思考处理…"
        case .waitingApproval: return "等待你的审批"
        case .completed: return "任务已完成"
        case .error: return "执行出现异常"
        case .offline: return "远程电脑未在线"
        }
    }
}

public enum AgentApprovalMode: String, CaseIterable, Codable, Equatable, Hashable, Sendable {
    case ask
    case edit
    case auto
    case readonly

    public var displayName: String {
        switch self {
        case .ask: return "逐项确认"
        case .edit: return "自动改代码"
        case .auto: return "全自动"
        case .readonly: return "只读巡检"
        }
    }

    public var shortBadge: String {
        switch self {
        case .ask: return "审批:确认"
        case .edit: return "审批:改码"
        case .auto: return "审批:自动"
        case .readonly: return "审批:只读"
        }
    }
}

public struct RelayCodexAccount: Identifiable, Codable, Equatable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let source: String?

    public init(id: String, name: String, source: String? = nil) {
        self.id = id
        self.name = name
        self.source = source
    }
}

public struct RelayCapabilities: Equatable, Sendable, Decodable {
    public let approvals: Bool
    public let interrupt: Bool
    public let streaming: Bool
    public let imageTurns: Bool
    public let liveSummary: Bool
    public let voiceTurns: Bool
    public let lanPairing: Bool
    public let lanInteractivePair: Bool
    public let petAssets: Bool
    public let autoWorkspaces: Bool
    public let sessionCatalog: Bool
    public let ainiang200: Bool
    public let macControl: Bool
    public let screenshots: Bool
    public let questionApprovals: Bool
    public let agentAccounts: Bool
    public let approvalPolicies: Bool
    public let unifiedApprovals: Bool
    public let characterVault: Bool
    public let cloudTunnel: Bool
    public let apnsPush: Bool

    public init(approvals: Bool = false, interrupt: Bool = false, streaming: Bool = false,
                imageTurns: Bool = false, liveSummary: Bool = false, voiceTurns: Bool = false,
                lanPairing: Bool = false, lanInteractivePair: Bool = false,
                petAssets: Bool = false, autoWorkspaces: Bool = false,
                sessionCatalog: Bool = false, ainiang200: Bool = false,
                macControl: Bool = false, screenshots: Bool = false,
                questionApprovals: Bool = false, agentAccounts: Bool = false,
                approvalPolicies: Bool = false, unifiedApprovals: Bool = false,
                characterVault: Bool = false, cloudTunnel: Bool = false, apnsPush: Bool = false) {
        self.approvals = approvals
        self.interrupt = interrupt
        self.streaming = streaming
        self.imageTurns = imageTurns
        self.liveSummary = liveSummary
        self.voiceTurns = voiceTurns
        self.lanPairing = lanPairing
        self.lanInteractivePair = lanInteractivePair
        self.petAssets = petAssets
        self.autoWorkspaces = autoWorkspaces
        self.sessionCatalog = sessionCatalog
        self.ainiang200 = ainiang200
        self.macControl = macControl
        self.screenshots = screenshots
        self.questionApprovals = questionApprovals
        self.agentAccounts = agentAccounts
        self.approvalPolicies = approvalPolicies
        self.unifiedApprovals = unifiedApprovals
        self.characterVault = characterVault
        self.cloudTunnel = cloudTunnel
        self.apnsPush = apnsPush
    }

    private enum CodingKeys: String, CodingKey {
        case approvals, interrupt, streaming, imageTurns, liveSummary, voiceTurns
        case lanPairing, lanInteractivePair, petAssets, autoWorkspaces, sessionCatalog, ainiang200
        case macControl, screenshots, questionApprovals
        case agentAccounts, approvalPolicies, unifiedApprovals, characterVault
        case cloudTunnel, apnsPush
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        approvals = try c.decodeIfPresent(Bool.self, forKey: .approvals) ?? false
        interrupt = try c.decodeIfPresent(Bool.self, forKey: .interrupt) ?? false
        streaming = try c.decodeIfPresent(Bool.self, forKey: .streaming) ?? false
        imageTurns = try c.decodeIfPresent(Bool.self, forKey: .imageTurns) ?? false
        liveSummary = try c.decodeIfPresent(Bool.self, forKey: .liveSummary) ?? false
        voiceTurns = try c.decodeIfPresent(Bool.self, forKey: .voiceTurns) ?? false
        lanPairing = try c.decodeIfPresent(Bool.self, forKey: .lanPairing) ?? false
        lanInteractivePair = try c.decodeIfPresent(Bool.self, forKey: .lanInteractivePair) ?? false
        petAssets = try c.decodeIfPresent(Bool.self, forKey: .petAssets) ?? false
        autoWorkspaces = try c.decodeIfPresent(Bool.self, forKey: .autoWorkspaces) ?? false
        sessionCatalog = try c.decodeIfPresent(Bool.self, forKey: .sessionCatalog) ?? false
        ainiang200 = try c.decodeIfPresent(Bool.self, forKey: .ainiang200) ?? false
        macControl = try c.decodeIfPresent(Bool.self, forKey: .macControl) ?? false
        screenshots = try c.decodeIfPresent(Bool.self, forKey: .screenshots) ?? false
        questionApprovals = try c.decodeIfPresent(Bool.self, forKey: .questionApprovals) ?? false
        agentAccounts = try c.decodeIfPresent(Bool.self, forKey: .agentAccounts) ?? false
        approvalPolicies = try c.decodeIfPresent(Bool.self, forKey: .approvalPolicies) ?? false
        unifiedApprovals = try c.decodeIfPresent(Bool.self, forKey: .unifiedApprovals) ?? false
        characterVault = try c.decodeIfPresent(Bool.self, forKey: .characterVault) ?? false
        cloudTunnel = try c.decodeIfPresent(Bool.self, forKey: .cloudTunnel) ?? false
        apnsPush = try c.decodeIfPresent(Bool.self, forKey: .apnsPush) ?? false
    }
}

public struct RelayWorkspace: Identifiable, Equatable, Sendable, Decodable {
    public let id: String
    public let name: String
    public let exists: Bool
    public let source: String

    public var sourceLabel: String {
        switch source {
        case "static": return "白名单"
        case "mcp-active": return "MCP活跃"
        case "mcp-default": return "MCP默认"
        case "codex-trusted": return "Codex"
        case "codex-session": return "Codex会话"
        case "desktop-grant": return "桌面授权"
        case "claude-project": return "Claude"
        case "dsh-session": return "DeepSeek"
        default: return ""
        }
    }

    private enum CodingKeys: String, CodingKey { case id, name, exists, source }

    public init(id: String, name: String, exists: Bool, source: String = "") {
        self.id = id
        self.name = name
        self.exists = exists
        self.source = source
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        exists = try c.decodeIfPresent(Bool.self, forKey: .exists) ?? true
        source = try c.decodeIfPresent(String.self, forKey: .source) ?? ""
    }
}

public struct RelaySessionSummary: Identifiable, Equatable, Sendable, Decodable {
    public let id: String
    public let nativeThreadId: String
    public let conversationId: String
    public let roleId: String
    public let backend: String
    public let workspaceId: String
    public let workspaceName: String
    public let title: String
    public let status: String
    public let updatedAt: Int64
    public let source: String
    public let workSummary: String

    public var isNative: Bool {
        source == "native" || id.hasPrefix("native:")
    }

    public var displayTitle: String {
        let clean = title.trimmingCharacters(in: .whitespacesAndNewlines)
        if !clean.isEmpty { return clean }
        if !workspaceName.isEmpty { return workspaceName }
        return FeiyuRole.backendDisplayName(backend)
    }

    private enum CodingKeys: String, CodingKey {
        case id, nativeThreadId, conversationId, roleId, backend
        case workspaceId, workspaceName, title, status, updatedAt, source, workSummary
    }

    public init(id: String, nativeThreadId: String = "", conversationId: String = "",
                roleId: String = "gpt", backend: String = "codex", workspaceId: String = "",
                workspaceName: String = "", title: String = "", status: String = "idle",
                updatedAt: Int64 = 0, source: String = "mcp", workSummary: String = "") {
        self.id = id
        self.nativeThreadId = nativeThreadId
        self.conversationId = conversationId
        self.roleId = roleId
        self.backend = backend
        self.workspaceId = workspaceId
        self.workspaceName = workspaceName
        self.title = title
        self.status = status
        self.updatedAt = updatedAt
        self.source = source
        self.workSummary = workSummary
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        nativeThreadId = try c.decodeIfPresent(String.self, forKey: .nativeThreadId) ?? ""
        conversationId = try c.decodeIfPresent(String.self, forKey: .conversationId) ?? ""
        roleId = try c.decodeIfPresent(String.self, forKey: .roleId) ?? "gpt"
        backend = try c.decodeIfPresent(String.self, forKey: .backend) ?? "codex"
        workspaceId = try c.decodeIfPresent(String.self, forKey: .workspaceId) ?? ""
        workspaceName = try c.decodeIfPresent(String.self, forKey: .workspaceName) ?? ""
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        status = try c.decodeIfPresent(String.self, forKey: .status) ?? "idle"
        updatedAt = try c.decodeIfPresent(Int64.self, forKey: .updatedAt) ?? 0
        source = try c.decodeIfPresent(String.self, forKey: .source) ?? "mcp"
        workSummary = try c.decodeIfPresent(String.self, forKey: .workSummary) ?? ""
    }
}

public struct RelayBackendInfo: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String
    public let available: Bool
    public let protocolSupported: Bool
    public let authState: String
    public let error: String

    public var isReady: Bool { available && protocolSupported }

    public init(id: String, name: String, available: Bool, protocolSupported: Bool,
                authState: String = "unknown", error: String = "") {
        self.id = id
        self.name = name
        self.available = available
        self.protocolSupported = protocolSupported
        self.authState = authState
        self.error = error
    }
}

public struct RelayHandshake: Equatable, Sendable, Decodable {
    public let protocolVersion: Int
    public let relayVersion: String
    public let hostName: String
    public let daemonOnline: Bool
    public let daemonEngine: String
    public let daemonVersion: String
    public let daemonError: String
    public let tailscaleUrl: String
    public let cloudTunnelUrl: String
    public let capabilities: RelayCapabilities
    public let workspaces: [RelayWorkspace]
    public let backends: [String: RelayBackendInfo]
    public let roleDefaultBackends: [String: String]

    public var availableBackendIDs: [String] {
        backends.values.filter(\.isReady).map(\.id).sorted()
    }

    private struct RawBackend: Decodable {
        let name: String?
        let available: Bool?
        let protocolSupported: Bool?
        let authState: String?
        let error: String?
    }

    private struct RawRoleRoute: Decodable {
        let backend: String?
    }

    private enum CodingKeys: String, CodingKey {
        case protocolVersion, relayVersion, hostName, daemonOnline, daemonEngine
        case daemonVersion, daemonError, tailscaleUrl, cloudTunnelUrl, capabilities, workspaces, backends, roleRoutes
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        protocolVersion = try c.decodeIfPresent(Int.self, forKey: .protocolVersion) ?? 1
        relayVersion = try c.decodeIfPresent(String.self, forKey: .relayVersion) ?? ""
        hostName = try c.decodeIfPresent(String.self, forKey: .hostName) ?? ""
        daemonOnline = try c.decodeIfPresent(Bool.self, forKey: .daemonOnline) ?? false
        daemonEngine = try c.decodeIfPresent(String.self, forKey: .daemonEngine) ?? ""
        daemonVersion = try c.decodeIfPresent(String.self, forKey: .daemonVersion) ?? ""
        daemonError = try c.decodeIfPresent(String.self, forKey: .daemonError) ?? ""
        tailscaleUrl = try c.decodeIfPresent(String.self, forKey: .tailscaleUrl) ?? ""
        cloudTunnelUrl = try c.decodeIfPresent(String.self, forKey: .cloudTunnelUrl) ?? ""
        capabilities = try c.decodeIfPresent(RelayCapabilities.self, forKey: .capabilities) ?? RelayCapabilities()
        workspaces = try c.decodeIfPresent([RelayWorkspace].self, forKey: .workspaces) ?? []

        let rawBackends = try c.decodeIfPresent([String: RawBackend].self, forKey: .backends) ?? [:]
        var parsedBackends: [String: RelayBackendInfo] = [:]
        for (id, raw) in rawBackends {
            parsedBackends[id] = RelayBackendInfo(
                id: id,
                name: raw.name ?? FeiyuRole.backendDisplayName(id),
                available: raw.available ?? false,
                protocolSupported: raw.protocolSupported ?? true,
                authState: raw.authState ?? "unknown",
                error: raw.error ?? ""
            )
        }
        backends = parsedBackends

        let rawRoutes = try c.decodeIfPresent([String: RawRoleRoute].self, forKey: .roleRoutes) ?? [:]
        var parsedRoutes: [String: String] = [:]
        for (roleID, route) in rawRoutes {
            if let be = route.backend, !be.isEmpty {
                parsedRoutes[roleID] = be
            }
        }
        roleDefaultBackends = parsedRoutes
    }
}

public struct RelayWorkHint: Equatable, Sendable, Decodable {
    public let action: String
    public let summary: String

    public init(action: String = "", summary: String = "") {
        self.action = action
        self.summary = summary
    }

    private enum CodingKeys: String, CodingKey { case action, summary }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        action = try c.decodeIfPresent(String.self, forKey: .action) ?? ""
        summary = try c.decodeIfPresent(String.self, forKey: .summary) ?? ""
    }
}

public struct RelayApprovalQuestion: Identifiable, Equatable, Sendable, Decodable {
    public let id: String
    public let header: String
    public let prompt: String
    public let options: [String]

    private enum CodingKeys: String, CodingKey { case id, header, prompt, question, options }

    public init(id: String, header: String = "", prompt: String, options: [String] = []) {
        self.id = id
        self.header = header
        self.prompt = prompt
        self.options = options
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? UUID().uuidString
        header = try c.decodeIfPresent(String.self, forKey: .header) ?? ""
        let p = try c.decodeIfPresent(String.self, forKey: .prompt)
        let q = try c.decodeIfPresent(String.self, forKey: .question)
        prompt = p ?? q ?? header
        options = try c.decodeIfPresent([String].self, forKey: .options) ?? []
    }
}

public struct MacControlPendingApproval: Identifiable, Equatable, Sendable, Decodable {
    public let id: String
    public let tool: String
    public let action: String
    public let title: String
    public let detail: String
    public let thumbnailBase64: String?

    private enum CodingKeys: String, CodingKey {
        case id, approvalId, tool, action, title, detail, summary, thumbnailJpegBase64, thumbnailBase64
    }

    public init(id: String, tool: String, action: String, title: String,
                detail: String = "", thumbnailBase64: String? = nil) {
        self.id = id
        self.tool = tool
        self.action = action
        self.title = title
        self.detail = detail
        self.thumbnailBase64 = thumbnailBase64
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let rawId = try c.decodeIfPresent(String.self, forKey: .id)
        let altId = try c.decodeIfPresent(String.self, forKey: .approvalId)
        id = rawId ?? altId ?? ""
        tool = try c.decodeIfPresent(String.self, forKey: .tool) ?? "computer_use"
        action = try c.decodeIfPresent(String.self, forKey: .action) ?? ""
        let rawTitle = try c.decodeIfPresent(String.self, forKey: .title)
        let rawSummary = try c.decodeIfPresent(String.self, forKey: .summary)
        title = rawTitle ?? rawSummary ?? "Mac 操控操作确认"
        detail = try c.decodeIfPresent(String.self, forKey: .detail) ?? ""
        let jpegB64 = try c.decodeIfPresent(String.self, forKey: .thumbnailJpegBase64)
        let altB64 = try c.decodeIfPresent(String.self, forKey: .thumbnailBase64)
        thumbnailBase64 = jpegB64 ?? altB64
    }
}

public struct MacScreenshotPayload: Equatable, Sendable, Decodable {
    public let ok: Bool
    public let mimeType: String
    public let width: Int
    public let height: Int
    public let bytes: Int
    public let imageBase64: String

    private enum CodingKeys: String, CodingKey {
        case ok, mimeType, width, height, bytes, imageBase64, dataBase64
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        ok = try c.decodeIfPresent(Bool.self, forKey: .ok) ?? false
        mimeType = try c.decodeIfPresent(String.self, forKey: .mimeType) ?? "image/jpeg"
        width = try c.decodeIfPresent(Int.self, forKey: .width) ?? 0
        height = try c.decodeIfPresent(Int.self, forKey: .height) ?? 0
        bytes = try c.decodeIfPresent(Int.self, forKey: .bytes) ?? 0
        let primary = try c.decodeIfPresent(String.self, forKey: .imageBase64)
        let fallback = try c.decodeIfPresent(String.self, forKey: .dataBase64)
        imageBase64 = primary ?? fallback ?? ""
    }
}

public struct RelayPendingApproval: Identifiable, Equatable, Sendable, Decodable {
    public let id: String
    public let method: String
    public let title: String
    public let detail: String
    public let decisions: [String]
    public let questions: [RelayApprovalQuestion]
    public let hasQuestions: Bool

    private enum CodingKeys: String, CodingKey {
        case id, method, title, detail, decisions, questions
    }

    public init(id: String, method: String, title: String, detail: String,
                decisions: [String] = ["accept", "decline", "cancel"],
                questions: [RelayApprovalQuestion] = [], hasQuestions: Bool = false) {
        self.id = id
        self.method = method
        self.title = title
        self.detail = detail
        self.decisions = decisions
        self.questions = questions
        self.hasQuestions = hasQuestions || !questions.isEmpty
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        method = try c.decodeIfPresent(String.self, forKey: .method) ?? ""
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? "需要你的确认"
        detail = try c.decodeIfPresent(String.self, forKey: .detail) ?? ""
        decisions = try c.decodeIfPresent([String].self, forKey: .decisions) ?? ["accept", "decline", "cancel"]
        questions = try c.decodeIfPresent([RelayApprovalQuestion].self, forKey: .questions) ?? []
        hasQuestions = !questions.isEmpty
    }
}

public struct RelayChatMessage: Identifiable, Equatable, Sendable, Decodable {
    public let id: String
    public let role: String
    public let type: String
    public let title: String
    public let text: String
    public let status: String
    public let preview: String
    public let truncated: Bool

    private enum CodingKeys: String, CodingKey {
        case id, role, type, title, text, status, preview, truncated
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? UUID().uuidString
        role = try c.decodeIfPresent(String.self, forKey: .role) ?? "assistant"
        type = try c.decodeIfPresent(String.self, forKey: .type) ?? ""
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""
        status = try c.decodeIfPresent(String.self, forKey: .status) ?? ""
        preview = try c.decodeIfPresent(String.self, forKey: .preview) ?? ""
        truncated = try c.decodeIfPresent(Bool.self, forKey: .truncated) ?? false
    }
}

public struct RelaySessionSnapshot: Identifiable, Equatable, Sendable, Decodable {
    public let id: String
    public let conversationId: String
    public let roleId: String
    public let backend: String
    public let workspaceId: String
    public let workspaceName: String
    public let status: String
    public let cursor: Int64
    public let updatedAt: Int64
    public let error: String
    public let workHint: RelayWorkHint
    public let pending: [RelayPendingApproval]
    public let messages: [RelayChatMessage]

    public var isActive: Bool {
        status == "starting" || status == "running" || status == "waiting" || !pending.isEmpty
    }

    private enum CodingKeys: String, CodingKey {
        case id, conversationId, roleId, backend, workspaceId, workspaceName
        case status, cursor, updatedAt, error, workHint, pending, messages
    }

    public init(id: String, conversationId: String = "", roleId: String = "gpt", backend: String = "codex",
                workspaceId: String = "", workspaceName: String = "", status: String = "idle",
                cursor: Int64 = 0, updatedAt: Int64 = 0, error: String = "",
                workHint: RelayWorkHint = RelayWorkHint(), pending: [RelayPendingApproval] = [],
                messages: [RelayChatMessage] = []) {
        self.id = id
        self.conversationId = conversationId
        self.roleId = roleId
        self.backend = backend
        self.workspaceId = workspaceId
        self.workspaceName = workspaceName
        self.status = status
        self.cursor = cursor
        self.updatedAt = updatedAt
        self.error = error
        self.workHint = workHint
        self.pending = pending
        self.messages = messages
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        conversationId = try c.decodeIfPresent(String.self, forKey: .conversationId) ?? ""
        roleId = try c.decodeIfPresent(String.self, forKey: .roleId) ?? ""
        backend = try c.decodeIfPresent(String.self, forKey: .backend) ?? "codex"
        workspaceId = try c.decodeIfPresent(String.self, forKey: .workspaceId) ?? ""
        workspaceName = try c.decodeIfPresent(String.self, forKey: .workspaceName) ?? ""
        status = try c.decodeIfPresent(String.self, forKey: .status) ?? "idle"
        cursor = try c.decodeIfPresent(Int64.self, forKey: .cursor) ?? 0
        updatedAt = try c.decodeIfPresent(Int64.self, forKey: .updatedAt) ?? 0
        error = try c.decodeIfPresent(String.self, forKey: .error) ?? ""
        workHint = try c.decodeIfPresent(RelayWorkHint.self, forKey: .workHint) ?? RelayWorkHint()
        pending = try c.decodeIfPresent([RelayPendingApproval].self, forKey: .pending) ?? []
        messages = try c.decodeIfPresent([RelayChatMessage].self, forKey: .messages) ?? []
    }
}

public struct RelayLiveFocus: Equatable, Sendable, Decodable {
    public let sessionId: String
    public let roleId: String
    public let roleName: String
    public let backend: String
    public let backendLabel: String
    public let workspaceId: String
    public let workspaceName: String
    public let phase: RemoteTaskPhase
    public let status: String
    public let action: String
    public let headline: String
    public let pendingCount: Int
    public let inputMode: String
    public let startedAt: Int64
    public let updatedAt: Int64

    public init(sessionId: String, roleId: String, roleName: String, backend: String,
                backendLabel: String, workspaceId: String, workspaceName: String,
                phase: RemoteTaskPhase, status: String, action: String, headline: String,
                pendingCount: Int, inputMode: String = "text", startedAt: Int64 = 0, updatedAt: Int64 = 0) {
        self.sessionId = sessionId
        self.roleId = roleId
        self.roleName = roleName
        self.backend = backend
        self.backendLabel = backendLabel
        self.workspaceId = workspaceId
        self.workspaceName = workspaceName
        self.phase = phase
        self.status = status
        self.action = action
        self.headline = headline
        self.pendingCount = pendingCount
        self.inputMode = inputMode
        self.startedAt = startedAt
        self.updatedAt = updatedAt
    }

    private enum CodingKeys: String, CodingKey {
        case sessionId, roleId, roleName, backend, backendLabel, workspaceId, workspaceName
        case phase, status, action, headline, pendingCount, inputMode, startedAt, updatedAt
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        sessionId = try c.decodeIfPresent(String.self, forKey: .sessionId) ?? ""
        roleId = try c.decodeIfPresent(String.self, forKey: .roleId) ?? "gpt"
        roleName = try c.decodeIfPresent(String.self, forKey: .roleName) ?? FeiyuRole.displayName(roleId)
        backend = try c.decodeIfPresent(String.self, forKey: .backend) ?? "codex"
        backendLabel = try c.decodeIfPresent(String.self, forKey: .backendLabel) ?? FeiyuRole.backendDisplayName(backend)
        workspaceId = try c.decodeIfPresent(String.self, forKey: .workspaceId) ?? ""
        workspaceName = try c.decodeIfPresent(String.self, forKey: .workspaceName) ?? ""
        let rawPhase = try c.decodeIfPresent(String.self, forKey: .phase) ?? "idle"
        phase = RemoteTaskPhase(rawValue: rawPhase) ?? .idle
        status = try c.decodeIfPresent(String.self, forKey: .status) ?? "idle"
        action = try c.decodeIfPresent(String.self, forKey: .action) ?? ""
        headline = try c.decodeIfPresent(String.self, forKey: .headline) ?? phase.defaultHeadline
        pendingCount = try c.decodeIfPresent(Int.self, forKey: .pendingCount) ?? 0
        inputMode = try c.decodeIfPresent(String.self, forKey: .inputMode) ?? "text"
        startedAt = try c.decodeIfPresent(Int64.self, forKey: .startedAt) ?? 0
        updatedAt = try c.decodeIfPresent(Int64.self, forKey: .updatedAt) ?? 0
    }
}

public struct RelayLiveSummary: Equatable, Sendable, Decodable {
    public let protocolVersion: Int
    public let hostName: String
    public let daemonOnline: Bool
    public let updatedAt: Int64
    public let activeSessionCount: Int
    public let pendingApprovalTotal: Int
    public let pendingAgentApprovals: Int
    public let pendingMacApprovals: Int
    public let focus: RelayLiveFocus?

    public init(protocolVersion: Int = 1, hostName: String, daemonOnline: Bool,
                updatedAt: Int64 = 0, activeSessionCount: Int = 0,
                pendingApprovalTotal: Int = 0, pendingAgentApprovals: Int? = nil,
                pendingMacApprovals: Int = 0, focus: RelayLiveFocus? = nil) {
        self.protocolVersion = protocolVersion
        self.hostName = hostName
        self.daemonOnline = daemonOnline
        self.updatedAt = updatedAt
        self.activeSessionCount = activeSessionCount
        self.pendingApprovalTotal = pendingApprovalTotal
        self.pendingAgentApprovals = pendingAgentApprovals ?? max(0, pendingApprovalTotal - pendingMacApprovals)
        self.pendingMacApprovals = pendingMacApprovals
        self.focus = focus
    }

    private enum CodingKeys: String, CodingKey {
        case protocolVersion, hostName, daemonOnline, updatedAt
        case activeSessionCount, pendingApprovalTotal, pendingAgentApprovals, pendingMacApprovals, focus
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        protocolVersion = try c.decodeIfPresent(Int.self, forKey: .protocolVersion) ?? 1
        hostName = try c.decodeIfPresent(String.self, forKey: .hostName) ?? ""
        daemonOnline = try c.decodeIfPresent(Bool.self, forKey: .daemonOnline) ?? false
        updatedAt = try c.decodeIfPresent(Int64.self, forKey: .updatedAt) ?? 0
        activeSessionCount = try c.decodeIfPresent(Int.self, forKey: .activeSessionCount) ?? 0
        let total = try c.decodeIfPresent(Int.self, forKey: .pendingApprovalTotal) ?? 0
        let mac = try c.decodeIfPresent(Int.self, forKey: .pendingMacApprovals) ?? 0
        let agent = try c.decodeIfPresent(Int.self, forKey: .pendingAgentApprovals) ?? max(0, total - mac)
        pendingApprovalTotal = max(total, agent + mac)
        pendingAgentApprovals = agent
        pendingMacApprovals = mac
        focus = try c.decodeIfPresent(RelayLiveFocus.self, forKey: .focus)
    }
}

/// Strictly bounded, privacy-safe Dynamic Island & Lock Screen projection (< 1 KiB JSON).
public struct RemoteActivityProjection: Codable, Hashable, Sendable {
    public static let maxPayloadBytes = 1024
    public static let activeHorizonSeconds: TimeInterval = 2 * 60 * 60

    public let roleID: String
    public let roleName: String
    public let backendLabel: String
    public let workspaceName: String
    public let phase: RemoteTaskPhase
    public let statusHeadline: String
    public let actionSlug: String
    public let pendingApprovalCount: Int
    public let startedAt: Date
    public let endsAt: Date
    public let ended: Bool

    public init(roleID: String, roleName: String, backendLabel: String, workspaceName: String,
                phase: RemoteTaskPhase, statusHeadline: String, actionSlug: String,
                pendingApprovalCount: Int, startedAt: Date, endsAt: Date, ended: Bool) {
        self.roleID = Self.bound(roleID.isEmpty ? "gpt" : roleID, max: 24)
        self.roleName = Self.bound(roleName.isEmpty ? FeiyuRole.displayName(roleID) : roleName, max: 24)
        self.backendLabel = Self.bound(backendLabel.isEmpty ? "Agent" : backendLabel, max: 24)
        self.workspaceName = Self.bound(workspaceName, max: 32)
        self.phase = phase
        self.statusHeadline = Self.sanitizeHeadline(statusHeadline, fallback: phase.defaultHeadline)
        self.actionSlug = Self.bound(actionSlug, max: 24)
        self.pendingApprovalCount = max(0, min(9, pendingApprovalCount))
        self.startedAt = startedAt
        self.endsAt = max(startedAt, endsAt)
        self.ended = ended
    }

    public static func from(summary: RelayLiveSummary, voiceListening: Bool = false, now: Date = Date()) -> RemoteActivityProjection {
        guard summary.daemonOnline else {
            return RemoteActivityProjection(
                roleID: "gpt",
                roleName: FeiyuRole.displayName("gpt"),
                backendLabel: summary.hostName.isEmpty ? "远程电脑" : summary.hostName,
                workspaceName: "",
                phase: .offline,
                statusHeadline: RemoteTaskPhase.offline.defaultHeadline,
                actionSlug: "",
                pendingApprovalCount: 0,
                startedAt: now,
                endsAt: now.addingTimeInterval(15 * 60),
                ended: false
            )
        }
        guard let focus = summary.focus else {
            if summary.pendingApprovalTotal > 0 {
                return RemoteActivityProjection(
                    roleID: "gpt",
                    roleName: FeiyuRole.displayName("gpt"),
                    backendLabel: summary.pendingMacApprovals > 0 ? "Mac 操控" : (summary.hostName.isEmpty ? "远程电脑" : summary.hostName),
                    workspaceName: "",
                    phase: .waitingApproval,
                    statusHeadline: summary.pendingMacApprovals > 0 ? "Mac 高敏操作待确认" : RemoteTaskPhase.waitingApproval.defaultHeadline,
                    actionSlug: summary.pendingMacApprovals > 0 ? "mac_approval" : "",
                    pendingApprovalCount: summary.pendingApprovalTotal,
                    startedAt: now,
                    endsAt: now.addingTimeInterval(activeHorizonSeconds),
                    ended: false
                )
            }
            return RemoteActivityProjection(
                roleID: "gpt",
                roleName: FeiyuRole.displayName("gpt"),
                backendLabel: summary.hostName.isEmpty ? "已连接" : summary.hostName,
                workspaceName: "",
                phase: voiceListening ? .listening : .idle,
                statusHeadline: voiceListening ? RemoteTaskPhase.listening.defaultHeadline : "已连接电脑，随时派活",
                actionSlug: "",
                pendingApprovalCount: 0,
                startedAt: now,
                endsAt: now.addingTimeInterval(activeHorizonSeconds),
                ended: false
            )
        }
        let combinedPending = max(focus.pendingCount, summary.pendingApprovalTotal)
        let resolvedPhase: RemoteTaskPhase
        if summary.pendingMacApprovals > 0 {
            resolvedPhase = .waitingApproval
        } else if voiceListening && focus.pendingCount == 0 && focus.phase != .running {
            resolvedPhase = .listening
        } else {
            resolvedPhase = focus.phase
        }
        let started = focus.startedAt > 0
            ? Date(timeIntervalSince1970: Double(focus.startedAt) / 1000.0)
            : now
        let headline = resolvedPhase == .listening ? RemoteTaskPhase.listening.defaultHeadline : focus.headline
        return RemoteActivityProjection(
            roleID: focus.roleId,
            roleName: focus.roleName,
            backendLabel: focus.backendLabel,
            workspaceName: focus.workspaceName,
            phase: resolvedPhase,
            statusHeadline: headline,
            actionSlug: focus.action,
            pendingApprovalCount: combinedPending,
            startedAt: min(started, now),
            endsAt: now.addingTimeInterval(activeHorizonSeconds),
            ended: false
        )
    }

    public static func from(snapshot: RelaySessionSnapshot, roleID: String, backendID: String,
                            workspaceName: String, voiceListening: Bool = false,
                            startedAt: Date? = nil, now: Date = Date()) -> RemoteActivityProjection {
        let phase: RemoteTaskPhase
        if !snapshot.pending.isEmpty || snapshot.status == "waiting" {
            phase = .waitingApproval
        } else if snapshot.status == "starting" || snapshot.status == "running" {
            phase = .running
        } else if voiceListening {
            phase = .listening
        } else if snapshot.status == "completed" {
            phase = .completed
        } else if snapshot.status == "error" || snapshot.status == "failed" || snapshot.status == "uncertain" {
            phase = .error
        } else {
            phase = .idle
        }
        let headline: String
        if phase == .waitingApproval, let first = snapshot.pending.first {
            headline = first.title
        } else if phase == .running {
            headline = Self.safeActionHeadline(snapshot.workHint.action)
        } else {
            headline = phase.defaultHeadline
        }
        let effectiveRole = snapshot.roleId.isEmpty ? roleID : snapshot.roleId
        let effectiveBackend = snapshot.backend.isEmpty ? backendID : snapshot.backend
        let effectiveWorkspace = snapshot.workspaceName.isEmpty ? workspaceName : snapshot.workspaceName
        return RemoteActivityProjection(
            roleID: effectiveRole,
            roleName: FeiyuRole.displayName(effectiveRole),
            backendLabel: FeiyuRole.backendDisplayName(effectiveBackend),
            workspaceName: effectiveWorkspace,
            phase: phase,
            statusHeadline: headline,
            actionSlug: snapshot.workHint.action,
            pendingApprovalCount: snapshot.pending.count,
            startedAt: min(startedAt ?? now, now),
            endsAt: now.addingTimeInterval(activeHorizonSeconds),
            ended: false
        )
    }

    /// Deduplicates ActivityKit updates when semantic fields are unchanged.
    public static func shouldUpdate(previous: RemoteActivityProjection?, next: RemoteActivityProjection) -> Bool {
        guard let previous else { return true }
        return previous.roleID != next.roleID
            || previous.roleName != next.roleName
            || previous.backendLabel != next.backendLabel
            || previous.workspaceName != next.workspaceName
            || previous.phase != next.phase
            || previous.statusHeadline != next.statusHeadline
            || previous.actionSlug != next.actionSlug
            || previous.pendingApprovalCount != next.pendingApprovalCount
            || previous.ended != next.ended
    }

    private static func safeActionHeadline(_ action: String) -> String {
        switch action {
        case "testing": return "正在运行测试"
        case "review": return "正在检查代码"
        case "deployment": return "正在构建部署"
        case "writing": return "正在编写文档"
        case "research": return "正在检索资料"
        case "coding": return "正在编写与执行"
        default: return RemoteTaskPhase.running.defaultHeadline
        }
    }

    private static func sanitizeHeadline(_ raw: String, fallback: String) -> String {
        let singleLine = raw
            .replacingOccurrences(of: "\r", with: " ")
            .replacingOccurrences(of: "\n", with: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !singleLine.isEmpty else { return fallback }
        let lowered = singleLine.lowercased()
        // Never leak absolute filesystem paths, bearer tokens, or private key paths to Lock Screen.
        let sensitiveMarkers = ["/users/", "/home/", "c:\\", "bearer ", "token=", ".baifan-mcp", "-mcp/", "id_rsa"]
        if sensitiveMarkers.contains(where: { lowered.contains($0) }) {
            return fallback
        }
        return bound(singleLine, max: 40)
    }

    private static func bound(_ value: String, max limit: Int) -> String {
        let clean = value
            .replacingOccurrences(of: "\r", with: " ")
            .replacingOccurrences(of: "\n", with: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard clean.count > limit else { return clean }
        return String(clean.prefix(Swift.max(0, limit - 1))) + "…"
    }
}

public enum ContinuousVoicePauseReason: String, Equatable, Sendable {
    case backgrounded
    case audioInterruption
    case routeChanged
    case permissionRevoked
    case silenceLimit
    case unavailable
}

public enum ContinuousVoiceState: Equatable, Sendable {
    case idle
    case listening
    case paused(ContinuousVoicePauseReason)
}

public enum ContinuousVoiceOutcome: Equatable, Sendable {
    case ignored
    case appendAndContinue(draft: String)
    case appendAndIdle(draft: String)
    case scheduleAutoSend(draft: String)
}

/// Pure foreground continuous-voice policy shared with iOS SpeechRecognizer adapter & tests.
/// Guarantees no background capture and no automatic restart after interruptions.
public struct ContinuousVoicePolicy: Equatable, Sendable {
    public static let maxConsecutiveSilence = 3

    public private(set) var state: ContinuousVoiceState = .idle
    public private(set) var draft: String = ""
    public private(set) var consecutiveSilence: Int = 0
    public var continuousMode: Bool
    public var autoSendMode: Bool

    public init(continuousMode: Bool = true, autoSendMode: Bool = false) {
        self.continuousMode = continuousMode
        self.autoSendMode = autoSendMode
    }

    @discardableResult
    public mutating func startByUser(permissionGranted: Bool, recognizerAvailable: Bool, isForeground: Bool) -> Bool {
        guard isForeground else {
            state = .paused(.backgrounded)
            return false
        }
        guard permissionGranted else {
            state = .paused(.permissionRevoked)
            return false
        }
        guard recognizerAvailable else {
            state = .paused(.unavailable)
            return false
        }
        consecutiveSilence = 0
        state = .listening
        return true
    }

    public mutating func stopByUser() {
        consecutiveSilence = 0
        state = .idle
    }

    public mutating func setDraft(_ text: String) {
        draft = text
    }

    public mutating func clearDraft() {
        draft = ""
    }

    public mutating func acceptFinalUtterance(_ text: String, canDispatchNow: Bool) -> ContinuousVoiceOutcome {
        guard state == .listening else { return .ignored }
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return .ignored }
        consecutiveSilence = 0
        draft = draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? clean
            : (draft.trimmingCharacters(in: .whitespacesAndNewlines) + "\n" + clean)
        if autoSendMode && canDispatchNow {
            return .scheduleAutoSend(draft: draft)
        }
        if continuousMode {
            return .appendAndContinue(draft: draft)
        }
        state = .idle
        return .appendAndIdle(draft: draft)
    }

    /// Returns true when the adapter may begin another continuous listening cycle.
    public mutating func recordSilenceTimeout() -> Bool {
        guard state == .listening else { return false }
        consecutiveSilence += 1
        if continuousMode && consecutiveSilence < Self.maxConsecutiveSilence {
            return true
        }
        state = .paused(.silenceLimit)
        return false
    }

    public mutating func handleSceneInactive() {
        if state == .listening {
            state = .paused(.backgrounded)
        }
    }

    public mutating func handleInterruption(_ reason: ContinuousVoicePauseReason) {
        if state == .listening {
            state = .paused(reason)
        }
    }

    /// Deliberate no-op: OS recovery or returning to foreground never auto-starts microphone capture.
    public mutating func handleRecoverySignal() {}
}

// MARK: - AINiangAssets 200-WebP dsh-pet Contextual Rotation Models

public struct PetDshCategory: Equatable, Sendable, Decodable {
    public let id: String
    public let weight: Int
    public let actions: [String]

    private enum CodingKeys: String, CodingKey { case id, weight, actions }

    public init(id: String, weight: Int, actions: [String]) {
        self.id = id
        self.weight = max(1, weight)
        self.actions = actions
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        weight = max(1, try c.decodeIfPresent(Int.self, forKey: .weight) ?? 1)
        actions = try c.decodeIfPresent([String].self, forKey: .actions) ?? []
    }
}

public struct PetDshRotationPool: Equatable, Sendable {
    public let allActions: [String]
    public let actionLabels: [String: String]
    public let idle: [String]
    public let clicks: [String]
    public let drag: [String]
    public let categories: [PetDshCategory]
    public let workStatus: [String: [String]]
    public let whisper: [String]
    public let listening: [String]
    public let keywordPools: [String: [String]]
    public let ainiangActionCount: Int

    public init(allActions: [String] = [], actionLabels: [String: String] = [:],
                idle: [String] = [], clicks: [String] = [], drag: [String] = [],
                categories: [PetDshCategory] = [], workStatus: [String: [String]] = [:],
                whisper: [String] = [], listening: [String] = [],
                keywordPools: [String: [String]] = [:], ainiangActionCount: Int = 0) {
        self.allActions = allActions
        self.actionLabels = actionLabels
        self.idle = idle
        self.clicks = clicks
        self.drag = drag
        self.categories = categories
        self.workStatus = workStatus
        self.whisper = whisper
        self.listening = listening
        self.keywordPools = keywordPools
        self.ainiangActionCount = ainiangActionCount
    }

    public var isEmpty: Bool {
        allActions.isEmpty && idle.isEmpty && clicks.isEmpty
    }

    public func labelFor(_ slug: String) -> String {
        if let label = actionLabels[slug], !label.isEmpty { return label }
        return slug
    }

    public func pickAmbient(excluding: String? = nil) -> String {
        var rng = SystemRandomNumberGenerator()
        return pickAmbient(excluding: excluding, using: &rng)
    }

    public func pickAmbient<G: RandomNumberGenerator>(excluding: String? = nil, using rng: inout G) -> String {
        if !idle.isEmpty && (categories.isEmpty || Double.random(in: 0..<1, using: &rng) < 0.30) {
            return pickFrom(idle, excluding: excluding, using: &rng)
        }
        let nonEmpty = categories.filter { !$0.actions.isEmpty }
        if !nonEmpty.isEmpty {
            let totalWeight = nonEmpty.reduce(0) { $0 + max(1, $1.weight) }
            var roll = Int.random(in: 0..<max(1, totalWeight), using: &rng)
            for cat in nonEmpty {
                roll -= max(1, cat.weight)
                if roll < 0 {
                    return pickFrom(cat.actions, excluding: excluding, using: &rng)
                }
            }
        }
        return pickFrom(allActions, excluding: excluding, using: &rng)
    }

    public func pickClick(excluding: String? = nil) -> String {
        var rng = SystemRandomNumberGenerator()
        return pickClick(excluding: excluding, using: &rng)
    }

    public func pickClick<G: RandomNumberGenerator>(excluding: String? = nil, using rng: inout G) -> String {
        let pool = clicks.isEmpty ? allActions : clicks
        return pickFrom(pool, excluding: excluding, using: &rng)
    }

    public func pickDialogue(text: String, isListening: Bool, excluding: String? = nil) -> String {
        var rng = SystemRandomNumberGenerator()
        return pickDialogue(text: text, isListening: isListening, excluding: excluding, using: &rng)
    }

    public func pickDialogue<G: RandomNumberGenerator>(text: String, isListening: Bool, excluding: String? = nil, using rng: inout G) -> String {
        let kw = matchKeywordPool(text)
        if !kw.isEmpty && Double.random(in: 0..<1, using: &rng) < 0.72 {
            return pickFrom(kw, excluding: excluding, using: &rng)
        }
        let base = isListening ? listening : whisper
        return pickFrom(base.isEmpty ? allActions : base, excluding: excluding, using: &rng)
    }

    public func pickWorkStatus(slot: String, contextText: String, excluding: String? = nil) -> String {
        var rng = SystemRandomNumberGenerator()
        return pickWorkStatus(slot: slot, contextText: contextText, excluding: excluding, using: &rng)
    }

    public func pickWorkStatus<G: RandomNumberGenerator>(slot: String, contextText: String, excluding: String? = nil, using rng: inout G) -> String {
        let kw = matchKeywordPool(contextText)
        if !kw.isEmpty && (slot == "working" || slot == "thinking") && Double.random(in: 0..<1, using: &rng) < 0.65 {
            return pickFrom(kw, excluding: excluding, using: &rng)
        }
        if let slotPool = workStatus[slot], !slotPool.isEmpty {
            return pickFrom(slotPool, excluding: excluding, using: &rng)
        }
        return pickFrom(kw.isEmpty ? allActions : kw, excluding: excluding, using: &rng)
    }

    public func matchKeywordPool(_ raw: String) -> [String] {
        let clean = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty, !keywordPools.isEmpty else { return [] }
        let s = clean.lowercased()
        let key: String?
        if Self.containsAny(s, ["谢谢", "感谢", "辛苦", "太棒", "赞", "thanks", "thank"]) { key = "thanks" }
        else if Self.containsAny(s, ["抱歉", "对不起", "错了", "sorry", "fail", "error", "报错", "异常"]) { key = "sorry" }
        else if Self.containsAny(s, ["完成", "成功", "搞定", "庆祝", "passed", "success", "done", "生日"]) { key = "celebrate" }
        else if Self.containsAny(s, ["你好", "哈喽", "早安", "晚安", "hello", "hi", "hey"]) { key = "greet" }
        else if Self.containsAny(s, ["调试", "debug", "bug", "排查", "修复", "fix", "crash", "堆栈"]) { key = "debugging" }
        else if Self.containsAny(s, ["测试", "test", "单测", "校验", "verify", "lint", "check"]) { key = "testing" }
        else if Self.containsAny(s, ["搜索", "查", "检索", "分析", "读", "research", "grep", "read", "search"]) { key = "research" }
        else if Self.containsAny(s, ["写", "文档", "总结", "翻译", "文案", "write", "doc", "readme", "markdown"]) { key = "writing" }
        else if Self.containsAny(s, ["设计", "画", "ui", "样式", "图标", "配色", "css", "design", "icon", "svg"]) { key = "design" }
        else if Self.containsAny(s, ["数学", "算", "统计", "表格", "数据", "sql", "math", "chart", "excel"]) { key = "math" }
        else if Self.containsAny(s, ["音乐", "歌", "音频", "视频", "舞", "music", "audio", "video", "dance"]) { key = "music" }
        else if Self.containsAny(s, ["吃", "饭", "茶", "咖啡", "点心", "food", "coffee", "tea", "eat"]) { key = "food" }
        else if Self.containsAny(s, ["运动", "健身", "跑", "拉伸", "跳", "exercise", "run", "stretch"]) { key = "exercise" }
        else if Self.containsAny(s, ["代码", "编程", "开发", "实现", "重构", "构建", "部署", "git", "code", "build", "compile"]) { key = "coding" }
        else { key = nil }
        guard let key else { return [] }
        return keywordPools[key] ?? []
    }

    private static func containsAny(_ haystack: String, _ needles: [String]) -> Bool {
        needles.contains { haystack.contains($0) }
    }

    private func pickFrom<G: RandomNumberGenerator>(_ pool: [String], excluding: String?, using rng: inout G) -> String {
        guard !pool.isEmpty else { return "" }
        if pool.count == 1 { return pool[0] }
        let start = Int.random(in: 0..<pool.count, using: &rng)
        for offset in 0..<pool.count {
            let candidate = pool[(start + offset) % pool.count]
            if excluding == nil || candidate != excluding {
                return candidate
            }
        }
        return pool[start]
    }
}

public struct PetManifestScene: Equatable, Sendable, Decodable {
    public let relayPath: String
    public let sha256: String
    public let tier: String

    private enum CodingKeys: String, CodingKey { case relayPath, sha256, tier }

    public init(relayPath: String = "", sha256: String = "", tier: String = "") {
        self.relayPath = relayPath
        self.sha256 = sha256
        self.tier = tier
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        relayPath = try c.decodeIfPresent(String.self, forKey: .relayPath) ?? ""
        sha256 = try c.decodeIfPresent(String.self, forKey: .sha256) ?? ""
        tier = try c.decodeIfPresent(String.self, forKey: .tier) ?? ""
    }
}

public struct PetManifestV2: Equatable, Sendable, Decodable {
    public let schemaVersion: Int
    public let version: String
    public let roles: [String: PetDshRotationPool]
    public let scenes: [String: PetManifestScene]

    private struct RawEvents: Decodable {
        let workStatus: [String: [String]]?
        let whisper: [String]?
        let listening: [String]?
    }

    private struct RawDshConfig: Decodable {
        let idle: [String]?
        let clicks: [String]?
        let drag: [String]?
        let categories: [PetDshCategory]?
        let events: RawEvents?
        let keywordPools: [String: [String]]?
    }

    private struct RawRole: Decodable {
        let ainiangActionCount: Int?
        let hotActions: [String]?
        let allActions: [String]?
        let actionLabels: [String: String]?
        let dshConfig: RawDshConfig?
    }

    private enum CodingKeys: String, CodingKey {
        case schemaVersion, version, roles, scenes
    }

    public init(schemaVersion: Int = 2, version: String = "",
                roles: [String: PetDshRotationPool] = [:],
                scenes: [String: PetManifestScene] = [:]) {
        self.schemaVersion = schemaVersion
        self.version = version
        self.roles = roles
        self.scenes = scenes
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        schemaVersion = try c.decodeIfPresent(Int.self, forKey: .schemaVersion) ?? 2
        version = try c.decodeIfPresent(String.self, forKey: .version) ?? ""
        scenes = try c.decodeIfPresent([String: PetManifestScene].self, forKey: .scenes) ?? [:]
        let rawRoles = try c.decodeIfPresent([String: RawRole].self, forKey: .roles) ?? [:]
        var parsed: [String: PetDshRotationPool] = [:]
        for (roleID, raw) in rawRoles {
            let all = (raw.allActions?.isEmpty == false ? raw.allActions : raw.hotActions) ?? []
            let dsh = raw.dshConfig
            parsed[roleID] = PetDshRotationPool(
                allActions: all,
                actionLabels: raw.actionLabels ?? [:],
                idle: dsh?.idle ?? [],
                clicks: dsh?.clicks ?? [],
                drag: dsh?.drag ?? [],
                categories: dsh?.categories ?? [],
                workStatus: dsh?.events?.workStatus ?? [:],
                whisper: dsh?.events?.whisper ?? [],
                listening: dsh?.events?.listening ?? [],
                keywordPools: dsh?.keywordPools ?? [:],
                ainiangActionCount: raw.ainiangActionCount ?? 0
            )
        }
        roles = parsed
    }

    public func pool(for roleID: String) -> PetDshRotationPool {
        roles[roleID] ?? roles["gpt"] ?? PetDshRotationPool()
    }

    public func relayPath(role: String, action: String) -> String {
        if let scene = scenes["\(role)/\(action)"], !scene.relayPath.isEmpty {
            return scene.relayPath
        }
        let encRole = role.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? role
        let encAction = action.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? action
        return "/v1/pet-assets/scene/\(encRole)/\(encAction)"
    }
}
