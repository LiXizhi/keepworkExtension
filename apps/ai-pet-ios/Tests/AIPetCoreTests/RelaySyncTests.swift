import Foundation
import AIPetCore

@MainActor
struct RelaySyncTests {
    private func companionLoginAndDowngrade() throws {
        let fixed = Date(timeIntervalSince1970: 2000)
        try expect(!CompanionSessionPolicy.usable("", now: fixed))
        try expect(!CompanionSessionPolicy.usable("opaque-secret-123456\n", now: fixed))
        try expect(CompanionSessionPolicy.usable("opaque-secret-123456", now: fixed))
        let payload = Data(#"{"exp":2000}"#.utf8).base64EncodedString()
        try expect(!CompanionSessionPolicy.usable("header.\(payload).sig", now: fixed))
        try expect(CompanionSessionPolicy.usable("header.\(payload).sig", now: fixed.addingTimeInterval(-1)))
        let unknown = try JSONDecoder().decode(RelayCapabilities.self, from: Data(#"{"sessionTargetChecks":2}"#.utf8))
        try expect(!unknown.sessionTargetChecks && !RelayCapabilities().sessionTargetChecks)
        for code in [401, 403, 404, 408, 429, 503] {
            try expect(!CompanionSessionPolicy.canReadInstead(status: code, code: "SESSION_NOT_FOUND", message: "missing"))
        }
        try expect(CompanionSessionPolicy.canReadInstead(status: 404, code: "NOT_FOUND", message: "Unknown mobile-relay endpoint"))
        try expect(CompanionSessionPolicy.canReadInstead(status: 405, code: "", message: ""))
        try expect(CompanionSessionPolicy.canReadInstead(status: 501, code: "", message: ""))
    }

    func voiceTargetsAndReceipts() throws {
        try companionLoginAndDowngrade()
        let handshake = try JSONDecoder().decode(RelayHandshake.self, from: Data("""
        {"deviceId":"desktop-a","capabilities":{"scopedCharacterVault":true,"progressSync":true,"sessionTargetChecks":true},
         "voiceVaults":{"gpt":{"userId":"owner","characterId":"chr_one"}},
         "backends":{"codex":{"approvalModes":["default","on-request","read-only","future"]}}}
        """.utf8))
        try expect(handshake.voiceVaults["gpt"]?.userId == "owner")
        try expect(handshake.capabilities.progressSync && handshake.capabilities.scopedCharacterVault && handshake.capabilities.sessionTargetChecks)
        try expect(handshake.backends["codex"]?.approvalModes == [.inherited, .onRequest, .readOnly])
        let snapshot = try JSONDecoder().decode(RelaySessionSnapshot.self, from: Data("""
        {"id":"s1","roleId":"gpt","workspaceId":"w1","accountId":"a1","backend":"codex","status":"uncertain",
         "lastSubmission":{"requestId":"r1","state":"accepted"},"progressSync":{"state":"partial"}}
        """.utf8))
        let a = RelayTarget(login: "l", host: "h", role: "gpt", backend: "codex", account: "a1", workspace: "w1")
        let b = RelayTarget(login: "l", host: "h", role: "gpt", backend: "codex", account: "a2", workspace: "w1")
        try expect(a.matches(snapshot, session: "s1") && !a.matches(snapshot, session: "s2"))
        try expect(!b.matches(snapshot) && a.identity != b.identity && a.grantScope == b.grantScope)
        try expect(snapshot.blocksSubmission && snapshot.progressState == "partial")
        let alternate = RelayTarget(login: "other", host: "h", role: "gpt", backend: "codex", account: "a1", workspace: "w1")
        try expect(a.grantScope != alternate.grantScope)
        let legacy = RelaySessionSnapshot(id: "s", workspaceId: "w1")
        let unspecified = RelayTarget(login: "l", host: "h", role: "gpt", backend: "codex", account: "", workspace: "w1")
        try expect(!a.matches(legacy) && unspecified.matches(legacy))
        try expect(!unspecified.matches(.init(id: "native:x", workspaceId: "w1")))
        let unresolved = try JSONDecoder().decode(RelaySubmission.self, from: Data("""
        {"requestId":"r1","state":"unknown"}
        """.utf8))
        try expect(!unresolved.acknowledges("r1"))
        for (payload, accepted) in [
            (#"{"id":"r1","state":"accepted"}"#, true),
            (#"{"id":"r1","requestId":"r1","state":"accepted"}"#, true),
            (#"{"id":"other","requestId":"r1","state":"accepted"}"#, false),
            (#"{"id":"r1","requestId":"other","state":"accepted"}"#, false)
        ] {
            let receipt = try JSONDecoder().decode(RelaySubmission.self, from: Data(payload.utf8))
            try expect(receipt.acknowledges("r1") == accepted)
        }
        try expect(snapshot.lastSubmission?.acknowledges("r1") == true && snapshot.lastSubmission?.acknowledges("r2") == false)
    }

    func nativeWorkspaceConfirmation() throws {
        let selected = RelayTarget(login: "login", host: "computer", role: "deepseek", backend: "claude", account: "secondary", workspace: "verified")
        let unbound = RelaySessionSummary(id: "native:t", nativeThreadId: "t", workspaceName: "untrusted-label", source: "native")
        try expect(!unbound.selectable(from: selected, checks: false))
        try expect(unbound.selectable(from: selected, checks: true))
        let mismatch = RelaySessionSummary(id: "native:t", nativeThreadId: "other")
        try expect(!mismatch.selectable(from: selected, checks: true))
        let managed = RelaySessionSummary(id: "known", workspaceId: "verified")
        try expect(managed.selectable(from: selected, checks: false))
        let refresh = RelaySessionSummary(id: "known", workspaceId: "verified", title: "更新标题", updatedAt: 21)
        let busy = RelaySessionSummary(id: "known", workspaceId: "verified", status: "running")
        try expect(managed.stillRepresents(refresh) && managed.stillRepresents(busy))
        try expect(!busy.selectable(from: selected, checks: true))
        try expect(!managed.stillRepresents(.init(id: "known", workspaceId: "other")))
        try expect(!unbound.stillRepresents(mismatch))
        let prior = RelaySessionSnapshot(id: "s", workspaceId: "root", cursor: 2)
        try expect(RelaySessionSnapshot(id: "s", workspaceId: "root", cursor: 3).isUpdate(of: prior))
        try expect(!RelaySessionSnapshot(id: "s", workspaceId: "root", cursor: 1).isUpdate(of: prior))
        try expect(!RelaySessionSnapshot(id: "s", roleId: "other", workspaceId: "root", cursor: 3).isUpdate(of: prior))
        try expect(!RelaySessionSnapshot(id: "different", workspaceId: "root", cursor: 3).isUpdate(of: prior))
        let proposed = unbound.proposedTarget(from: selected)
        try expect(unbound.workspaceId.isEmpty && proposed?.workspace == "verified")
        try expect(proposed?.account == "default" && proposed?.backend == "codex" && proposed?.role == selected.role)
        try expect(RelaySessionSummary(id: "managed", source: "mcp").proposedTarget(from: selected) == nil)
        for restriction in [#""archived":true"#, #""busy":true"#, #""status":"running""#, #""accountId":"other""#] {
            let payload = Data("{\"id\":\"native:t\",\(restriction)}".utf8)
            let blocked = try JSONDecoder().decode(RelaySessionSummary.self, from: payload)
            try expect(blocked.proposedTarget(from: selected) == nil)
        }
        let withRoot = RelaySessionSummary(id: "native:t", workspaceId: "w2", workspaceName: "untrusted-label")
        try expect(withRoot.proposedTarget(from: selected)?.workspace == "w2")
    }

    private func trustedTextEndpoint() throws {
        let base = "https://api.keepwork.com/core/v0"
        let provider = "keepwork-doubao-s2s3"
        let endpoint = CompanionText.endpoint(apiBaseURL: base, ticketBaseURL: base, provider: provider)
        try expect(endpoint?.absoluteString == "https://api.keepwork.com/core/v0/gpt/chat")
        try expect(CompanionText.endpoint(apiBaseURL: base, ticketBaseURL: base, provider: "baifan-realtime-v1") == nil)
        for rejected in ["https://api.baifan.app/v1", "http://api.keepwork.com/core/v0",
                         "https://api.keepwork.com.example.org/core/v0", "https://api.keepwork.com:/core/v0",
                         "https://api.keepwork.com:443/core/v0", "https://api.keepwork.com:8443/core/v0",
                         "https://user:secret@api.keepwork.com/core/v0", "https://@api.keepwork.com/core/v0",
                         "https://%61pi.keepwork.com/core/v0", "https://api.keepwork.com/core/%760",
                         base + "/", base + "/../v0", base + "?query", base + "#", ""] {
            try expect(CompanionText.endpoint(apiBaseURL: rejected, ticketBaseURL: rejected, provider: provider) == nil)
            try expect(CompanionText.endpoint(apiBaseURL: base, ticketBaseURL: rejected, provider: provider) == nil)
        }
    }

    private func phoneScreenContext() throws {
        let host = "speechrtc.keepwork.com"
        let path = "/voice/v1/realtime"
        for authority in [host, host + ":443"] {
            let target = authority + path + "?ticket=fixture%2B1"
            let ticket = URL(string: "wss://" + target)!
            let upgrade = URL(string: "https://" + target)!
            try expect(CompanionText.trustedScreenSocket(ticket))
            try expect(!CompanionText.trustedScreenSocket(upgrade))
            try expect(CompanionText.trustedScreenRequest(ticket, ticket: ticket))
            try expect(CompanionText.trustedScreenRequest(upgrade, ticket: ticket))
            try expect(!CompanionText.trustedScreenRequest(upgrade, ticket: upgrade))
            try expect(!CompanionText.trustedScreenRequest(upgrade, ticket: nil))
            try expect(!CompanionText.trustedScreenRequest(nil, ticket: ticket))
            for changed in ["http://" + target, "https://other." + target, "https://user@" + target,
                            "https://" + target + "#", "https://" + target + "&x=1",
                            "wss://" + target + "2", "https://" + authority + path,
                            "https://" + host + ":8443" + path + "?ticket=fixture%2B1"] {
                try expect(!CompanionText.trustedScreenRequest(URL(string: changed), ticket: ticket))
            }
        }
        for rejected in ["ws://" + host + path, "wss://" + host + path + "#",
                         "wss://" + host + path + "/../realtime", "wss://" + host + "/voice/v1/%72ealtime",
                         "wss://attacker@" + host + path, "wss://" + host + ".invalid" + path,
                         "wss://" + host + ":8443" + path, "wss://%73peechrtc.keepwork.com" + path] {
            if let url = URL(string: rejected) { try expect(!CompanionText.trustedScreenSocket(url)) }
        }
        let jpeg = Data([0xff, 0xd8, 0xff, 0xe0, 0xff, 0xd9])
        let history = [["role": "user", "content": "上一轮"], ["role": "assistant", "content": "好"]]
        let text = try CompanionText.request(question: " 这里是什么 ", role: "伙伴", history: history, screenJPEG: jpeg)
        let voice = try CompanionText.screenRequest(question: "这里是什么", screenJPEG: jpeg)
        for (data, count) in [(text, 4), (voice, 2)] {
            let body = try JSONSerialization.jsonObject(with: data) as? [String: Any]
            let messages = body?["messages"] as? [[String: Any]]
            try expect(messages?.count == count && messages?.last?["role"] as? String == "user")
            try expect(body?["model"] as? String == "keepwork-pro" && body?["tools"] == nil)
            let parts = messages?.last?["content"] as? [[String: Any]]
            try expect(parts?.count == 2 && parts?.first?["text"] as? String == "这里是什么")
            try expect(parts?.last?["type"] as? String == "image_url")
            let image = parts?.last?["image_url"] as? [String: String]
            try expect(image?["url"] == "data:image/jpeg;base64," + jpeg.base64EncodedString())
            try expect(messages?.dropLast().allSatisfy { $0["content"] is String } == true)
        }
        let plain = try CompanionText.request(question: "下一轮", role: "伙伴", history: history)
        try expect(!String(decoding: plain, as: UTF8.self).contains("image_url"))
        var large = Data([0xff, 0xd8, 0xff]) + Data(repeating: 255, count: 512 * 1024 - 5) + Data([0xff, 0xd9])
        try expect((try? CompanionText.screenRequest(question: "?", screenJPEG: large)) != nil)
        large.insert(255, at: 4)
        for invalid in [large, Data(), Data("png".utf8), jpeg.dropLast()] {
            try expect((try? CompanionText.screenRequest(question: "?", screenJPEG: invalid)) == nil)
        }
        try expect((try? CompanionText.request(question: "?", role: "伙伴",
            history: [["role": "user", "content": "data:image/jpeg;base64,bad"], history[1]], screenJPEG: jpeg)) == nil)
    }

    private func independentTextAndMemory() throws {
        try trustedTextEndpoint()
        try phoneScreenContext()
        let request = try CompanionText.request(question: " 你好 ", role: "伙伴", history: [])
        let body = try JSONSerialization.jsonObject(with: request) as? [String: Any]
        let messages = body?["messages"] as? [[String: String]]
        try expect(body?["model"] as? String == "keepwork-pro" && body?["tools"] == nil)
        try expect(body?["stream"] as? Bool == false && messages?.count == 2 && messages?.last?["content"] == "你好")
        let incomplete = [["role": "user", "content": "one"]]
        try expect((try? CompanionText.request(question: "?", role: "伙伴", history: incomplete)) == nil)
        try expect((try? CompanionText.request(question: String(repeating: "a", count: 131072), role: "伙伴", history: [])) == nil)
        let simple = Data(#"{"result":"你好","stop_reason":"stop"}"#.utf8)
        try expect(try CompanionText.parse(simple, streaming: false) == "你好")
        let stream = "data: {\"result\":\"答\"}\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"复\"}}]}\n\n"
        try expect(try CompanionText.parse(Data((stream + "data: [DONE]\n\n").utf8), streaming: true) == "答复")
        try expect((try? CompanionText.parse(Data(stream.utf8), streaming: true)) == nil)
        let tool = "data: {\"result\":\"好<｜｜D\"}\n\ndata: {\"result\":\"SML｜｜hidden\",\"is_end\":true}\n\n"
        try expect(try CompanionText.parse(Data(tool.utf8), streaming: true) == "好")
        for rejected in [#"{"result":"bad","stop_reason":"length"}"#, #"{"result":"bad","tool_calls":[{}]}"#,
                         #"{"result":"bad","error":true}"#, #"{"result":"bad","choices":[{"delta":{"tool_calls":[{}]}}]}"#] {
            try expect((try? CompanionText.parse(Data(rejected.utf8), streaming: false)) == nil)
        }
        let preview = RelayVoiceHistory.preview([.init(role: "user", text: "token=private"),
                                                .init(role: "assistant", text: String(repeating: "😀", count: 450))])
        try expect(preview == String(repeating: "😀", count: 400))
        let family = "👨‍👩‍👧‍👦"
        let clipped = RelayVoiceHistory.preview([.init(role: "user", text: String(repeating: family, count: 150))])
        try expect(clipped == String(repeating: family, count: 1_000 / family.utf16.count))
        let trimmed = RelayVoiceHistory.preview([.init(role: "user", text: "  例子  "),
                                                 .init(role: "assistant", text: "甲pk_fixtureonly123456乙")])
        try expect(trimmed == "例子")
    }

    func voiceContextIsolation() throws {
        try independentTextAndMemory()
        let remote = try JSONDecoder().decode(RelaySessionSnapshot.self, from: Data("""
        {"id":"s","messages":[
          {"role":"user","type":"userMessage","text":"一","final":true},
          {"role":"tool","text":"file"},
          {"role":"assistant","type":"agentMessage","text":"🌍","final":true},
          {"role":"user","type":"userMessage","text":"private","final":true},
          {"role":"assistant","type":"agentMessage","text":"token=private","final":true},
          {"role":"user","type":"userMessage","text":"two","truncated":true},
          {"role":"assistant","type":"agentMessage","text":"partial","final":true}
        ]}
        """.utf8))
        let local: [RelayVoiceHistory.Line] = [.init(role: "user", text: "一"), .init(role: "assistant", text: "🌍")]
        try expect(RelayVoiceHistory.context(snapshot: remote, local: local, authorized: false).isEmpty)
        let result = RelayVoiceHistory.context(snapshot: remote, local: local, authorized: true)
        try expect(result.count == 2 && result.last?["content"] == "🌍")
        try expect(!RelayVoiceHistory.safe("路径 /home/demo/project") && !RelayVoiceHistory.safe("Bearer abcdefg"))
        let many = (1...9).flatMap { n in [RelayVoiceHistory.Line(role: "user", text: "问题\(n)"), .init(role: "assistant", text: "答")] }
        let mixed = try JSONDecoder().decode(RelaySessionSnapshot.self, from: Data("""
        {"id":"s","messages":[
          {"role":"user","type":"userMessage","text":"电脑提问","final":true},
          {"role":"assistant","type":"agentMessage","text":"进度一","final":true},
          {"role":"assistant","type":"agentMessage","text":"进度二","final":false},
          {"role":"tool","text":"输出"},
          {"role":"assistant","type":"agentMessage","text":"定稿","final":true},
          {"role":"user","type":"userMessage","text":"无效","final":true},
          {"role":"assistant","type":"agentMessage","text":"进度","final":true},
          {"role":"assistant","type":"agentMessage","text":"未完成","truncated":true}
        ]}
        """.utf8))
        let merged = RelayVoiceHistory.context(snapshot: mixed, local: many, authorized: true)
        try expect(merged.count == 12 && merged[1]["content"] == "定稿" && merged[10]["content"] == "问题9")
        let bounded = RelayVoiceHistory.context(snapshot: nil, local: many, authorized: true)
        try expect(bounded.count == 12 && bounded.first?["content"] == "问题4")
        let complete: [RelayVoiceHistory.Line] = [.init(role: "user", text: "一"), .init(role: "assistant", text: String(repeating: "🌍", count: 5999))]
        try expect(RelayVoiceHistory.context(snapshot: nil, local: complete, authorized: true).count == 2)
        let overflow: [RelayVoiceHistory.Line] = [.init(role: "user", text: "一二"), complete[1]]
        try expect(RelayVoiceHistory.context(snapshot: nil, local: overflow, authorized: true).isEmpty)
        let interrupted = try JSONDecoder().decode(RelaySessionSnapshot.self, from: Data("""
        {"id":"s","status":"interrupted","messages":[
          {"role":"user","type":"userMessage","text":"问题","final":true},
          {"role":"assistant","type":"agentMessage","text":"正在分析","final":false}
        ]}
        """.utf8))
        try expect(RelayVoiceHistory.context(snapshot: interrupted, local: [], authorized: true).isEmpty)
    }

    func httpsValidationAndTokenMasking() throws {
        try expect(RelayURLValidator.normalizeHTTPS("https://marks-macbook-air-1.tail117efd.ts.net:8443/")?.absoluteString
                   == "https://marks-macbook-air-1.tail117efd.ts.net:8443")
        try expect(RelayURLValidator.normalizeHTTPS("http://127.0.0.1:8091") == nil)
        try expect(RelayURLValidator.normalizeHTTPS("https://user:pass@example.ts.net:8443") == nil)
        try expect(RelayURLValidator.normalizeHTTPS("https://example.ts.net:8443?token=abc") == nil)
        try expect(RelayURLValidator.normalizeHTTPS("   ") == nil)
        try expect(RelayURLValidator.maskedToken("abcdef1234567890") == "••••7890")
        try expect(RelayURLValidator.maskedToken("short") == "••••")

        let rawPin = "58:F1:A3:1D:D6:B6:23:0D:1C:9B:11:E3:B6:25:27:A3:17:38:40:2B:AE:43:9B:AE:0A:79:BD:9C:78:53:4F:68"
        let normalizedPin = RelayURLValidator.normalizeSHA256(rawPin)
        try expect(normalizedPin == "58f1a31dd6b6230d1c9b11e3b62527a31738402bae439bae0a79bd9c78534f68")
        try expect(RelayURLValidator.normalizeSHA256("not-a-pin").isEmpty)
        try expect(RelayURLValidator.constantTimeEquals(normalizedPin, normalizedPin))
        try expect(!RelayURLValidator.constantTimeEquals(normalizedPin, String(repeating: "0", count: 64)))

        try expect(RelayURLValidator.isPrivateLanIPv4("192.168.1.12"))
        try expect(RelayURLValidator.isPrivateLanIPv4("10.0.0.8"))
        try expect(RelayURLValidator.isPrivateLanIPv4("172.16.0.1"))
        try expect(RelayURLValidator.isPrivateLanIPv4("172.31.255.254"))
        try expect(!RelayURLValidator.isPrivateLanIPv4("0.0.0.0"))
        try expect(!RelayURLValidator.isPrivateLanIPv4("8.8.8.8"))
        try expect(!RelayURLValidator.isPrivateLanIPv4("127.0.0.1"))
        try expect(!RelayURLValidator.isPrivateLanIPv4("172.32.0.1"))
    }

    func lenientProtocolDecodingAndLegacyCompat() throws {
        // Older Phase 1 handshake lacking liveSummary / voiceTurns must decode cleanly.
        let legacyHandshake = """
        {
          "protocolVersion": 1,
          "relayVersion": "0.1.0",
          "hostName": "marks-mac",
          "daemonOnline": true,
          "daemonEngine": "rust",
          "daemonVersion": "0.2.83",
          "capabilities": { "approvals": true, "interrupt": true, "streaming": true },
          "workspaces": [{ "id": "kw", "name": "keepworkExtension", "exists": true }],
          "roleRoutes": { "gpt": { "backend": "codex" }, "glm": { "backend": null } },
          "backends": {
            "codex": { "name": "Codex", "available": true, "protocolSupported": true },
            "gemini": { "name": "Antigravity CLI", "available": false, "protocolSupported": true, "error": "agy not found" }
          },
          "futureAdditiveField": 42
        }
        """
        let hs = try JSONDecoder().decode(RelayHandshake.self, from: Data(legacyHandshake.utf8))
        try expect(hs.daemonOnline)
        try expect(hs.capabilities.approvals)
        try expect(!hs.capabilities.liveSummary)
        try expect(!hs.capabilities.voiceTurns)
        try expect(hs.availableBackendIDs == ["codex"])
        try expect(hs.roleDefaultBackends["gpt"] == "codex")
        try expect(hs.roleDefaultBackends["glm"] == nil)

        // Phase 2 live summary with unknown additive fields decodes cleanly.
        let liveJson = """
        {
          "protocolVersion": 1,
          "hostName": "marks-macbook-air-1",
          "daemonOnline": true,
          "updatedAt": 1796654000000,
          "activeSessionCount": 1,
          "pendingApprovalTotal": 2,
          "focus": {
            "sessionId": "sess_1",
            "roleId": "gpt",
            "roleName": "小龙女",
            "backend": "codex",
            "backendLabel": "Codex",
            "workspaceId": "kw",
            "workspaceName": "keepworkExtension",
            "phase": "waitingApproval",
            "status": "waiting",
            "action": "testing",
            "headline": "允许执行终端命令？",
            "pendingCount": 2,
            "inputMode": "voice",
            "startedAt": 1796653900000,
            "updatedAt": 1796654000000
          }
        }
        """
        let summary = try JSONDecoder().decode(RelayLiveSummary.self, from: Data(liveJson.utf8))
        try expect(summary.daemonOnline)
        try expect(summary.pendingApprovalTotal == 2)
        try expect(summary.focus?.phase == .waitingApproval)
        try expect(summary.focus?.inputMode == "voice")
    }

    func dynamicIslandProjectionPrivacyBudgetAndDeduplication() throws {
        let now = Date(timeIntervalSince1970: 1_796_654_000)
        // Attempt to inject a long raw filesystem path and token into headline; projection must redact.
        let unsafeFocus = RelayLiveFocus(
            sessionId: "sess_secret",
            roleId: "gemini",
            roleName: "哈基米" + String(repeating: "长", count: 40),
            backend: "gemini",
            backendLabel: "Antigravity",
            workspaceId: "kw",
            workspaceName: "keepworkExtension",
            phase: .running,
            status: "running",
            action: "coding",
            headline: "cat /Users/mark/.baifan-mcp/token Bearer abcdef123456",
            pendingCount: 99,
            inputMode: "voice",
            startedAt: 1_796_653_900_000,
            updatedAt: 1_796_654_000_000
        )
        let summary = RelayLiveSummary(
            hostName: "marks-mac",
            daemonOnline: true,
            updatedAt: 1_796_654_000_000,
            activeSessionCount: 1,
            pendingApprovalTotal: 99,
            focus: unsafeFocus
        )
        let proj = RemoteActivityProjection.from(summary: summary, voiceListening: false, now: now)
        try expect(proj.roleName.count <= 24)
        try expect(proj.pendingApprovalCount == 9)
        try expect(proj.statusHeadline == RemoteTaskPhase.running.defaultHeadline)
        let encoded = try JSONEncoder().encode(proj)
        let encodedText = String(decoding: encoded, as: UTF8.self)
        try expect(encoded.count <= RemoteActivityProjection.maxPayloadBytes)
        try expect(!encodedText.contains("/Users/mark"))
        try expect(!encodedText.contains("Bearer"))

        // Deduplication skips semantically identical timestamps, triggers on phase change.
        let sameLater = RemoteActivityProjection.from(summary: summary, voiceListening: false, now: now.addingTimeInterval(5))
        try expect(!RemoteActivityProjection.shouldUpdate(previous: proj, next: sameLater))

        let offlineSummary = RelayLiveSummary(hostName: "marks-mac", daemonOnline: false)
        let offlineProj = RemoteActivityProjection.from(summary: offlineSummary, now: now.addingTimeInterval(10))
        try expect(offlineProj.phase == .offline)
        try expect(RemoteActivityProjection.shouldUpdate(previous: proj, next: offlineProj))
    }

    func continuousVoicePolicyInvariants() throws {
        var policy = ContinuousVoicePolicy(continuousMode: true, autoSendMode: false)

        // Cannot start in background or without permission.
        try expect(!policy.startByUser(permissionGranted: true, recognizerAvailable: true, isForeground: false))
        try expect(policy.state == .paused(.backgrounded))
        try expect(!policy.startByUser(permissionGranted: false, recognizerAvailable: true, isForeground: true))
        try expect(policy.state == .paused(.permissionRevoked))

        // Explicit foreground start succeeds.
        try expect(policy.startByUser(permissionGranted: true, recognizerAvailable: true, isForeground: true))
        try expect(policy.state == .listening)

        // Continuous append accumulates multi-turn utterances and keeps listening.
        let r1 = policy.acceptFinalUtterance("先跑一下单元测试", canDispatchNow: true)
        try expect(r1 == .appendAndContinue(draft: "先跑一下单元测试"))
        let r2 = policy.acceptFinalUtterance("再总结失败的原因", canDispatchNow: true)
        try expect(r2 == .appendAndContinue(draft: "先跑一下单元测试\n再总结失败的原因"))

        // Silence retries are strictly bounded.
        try expect(policy.recordSilenceTimeout())
        try expect(policy.recordSilenceTimeout())
        try expect(!policy.recordSilenceTimeout())
        try expect(policy.state == .paused(.silenceLimit))

        // Auto-send mode schedules dispatch when remote is ready, falls back to append when busy.
        policy.clearDraft()
        policy.autoSendMode = true
        try expect(policy.startByUser(permissionGranted: true, recognizerAvailable: true, isForeground: true))
        let busy = policy.acceptFinalUtterance("帮我看日志", canDispatchNow: false)
        try expect(busy == .appendAndContinue(draft: "帮我看日志"))
        let ready = policy.acceptFinalUtterance("现在发送", canDispatchNow: true)
        try expect(ready == .scheduleAutoSend(draft: "帮我看日志\n现在发送"))

        // Backgrounding and interruptions pause immediately; recovery signals NEVER auto-resume.
        policy.handleSceneInactive()
        try expect(policy.state == .paused(.backgrounded))
        policy.handleRecoverySignal()
        try expect(policy.state == .paused(.backgrounded))

        try expect(policy.startByUser(permissionGranted: true, recognizerAvailable: true, isForeground: true))
        policy.handleInterruption(.audioInterruption)
        try expect(policy.state == .paused(.audioInterruption))
        policy.handleRecoverySignal()
        try expect(policy.state == .paused(.audioInterruption))
    }

    func dshRotationPoolAndSessionCatalogDecoding() throws {
        // Handshake with new additive capabilities + workspace sources decodes cleanly.
        let modernHandshake = """
        {
          "protocolVersion": 1,
          "relayVersion": "0.2.8",
          "hostName": "Marks-MacBook-Air.local",
          "daemonOnline": true,
          "capabilities": {
            "approvals": true,
            "petAssets": true,
            "autoWorkspaces": true,
            "sessionCatalog": true,
            "ainiang200": true
          },
          "workspaces": [
            { "id": "kw", "name": "keepworkExtension", "exists": true, "source": "static" },
            { "id": "ws-codex-1", "name": "MyApp", "exists": true, "source": "codex-trusted" }
          ],
          "backends": {
            "deepseek": { "name": "DeepSeek", "available": true, "protocolSupported": true }
          }
        }
        """
        let hs = try JSONDecoder().decode(RelayHandshake.self, from: Data(modernHandshake.utf8))
        try expect(hs.capabilities.petAssets)
        try expect(hs.capabilities.autoWorkspaces)
        try expect(hs.capabilities.sessionCatalog)
        try expect(hs.capabilities.ainiang200)
        try expect(hs.workspaces.count == 2)
        try expect(hs.workspaces[1].sourceLabel == "Codex")
        try expect(hs.availableBackendIDs == ["deepseek"])

        // Merged MCP + native session summary decodes cleanly.
        let sessionsJson = """
        [
          {
            "id": "native:thr_abc",
            "nativeThreadId": "thr_abc",
            "backend": "codex",
            "workspaceId": "ws-codex-1",
            "workspaceName": "MyApp",
            "title": "修复语音收音逻辑",
            "status": "idle",
            "updatedAt": 1796654100000,
            "source": "native"
          }
        ]
        """
        let sessions = try JSONDecoder().decode([RelaySessionSummary].self, from: Data(sessionsJson.utf8))
        try expect(sessions.count == 1)
        try expect(sessions[0].isNative)
        try expect(sessions[0].displayTitle == "修复语音收音逻辑")

        // PetManifestV2 + PetDshRotationPool contextual & non-repeating selection.
        let manifestJson = """
        {
          "schemaVersion": 2,
          "version": "relay-v2.ainiang.1",
          "roles": {
            "gpt": {
              "ainiangActionCount": 196,
              "allActions": ["idle", "finger_heart", "hand_heart", "debugging", "inspect", "celebrate", "talk_cheerful"],
              "actionLabels": { "finger_heart": "比心", "debugging": "排查故障" },
              "dshConfig": {
                "idle": ["idle"],
                "clicks": ["finger_heart", "hand_heart"],
                "categories": [
                  { "id": "情绪互动", "weight": 50, "actions": ["finger_heart", "celebrate"] }
                ],
                "events": {
                  "workStatus": {
                    "working": ["debugging", "inspect"],
                    "success": ["celebrate"]
                  },
                  "whisper": ["talk_cheerful"],
                  "listening": ["inspect"]
                },
                "keywordPools": {
                  "debugging": ["debugging", "inspect"],
                  "thanks": ["finger_heart", "hand_heart"]
                }
              }
            }
          },
          "scenes": {
            "gpt/debugging": { "relayPath": "/v1/pet-assets/scene/gpt/debugging", "tier": "ainiang" }
          }
        }
        """
        let manifest = try JSONDecoder().decode(PetManifestV2.self, from: Data(manifestJson.utf8))
        let pool = manifest.pool(for: "gpt")
        try expect(pool.ainiangActionCount == 196)
        try expect(pool.labelFor("finger_heart") == "比心")
        try expect(pool.labelFor("unknown_slug") == "unknown_slug")
        try expect(manifest.relayPath(role: "gpt", action: "debugging") == "/v1/pet-assets/scene/gpt/debugging")

        // Non-repeating click selection across 2-item pool.
        let click1 = pool.pickClick(excluding: "finger_heart")
        try expect(click1 == "hand_heart")
        let click2 = pool.pickClick(excluding: "hand_heart")
        try expect(click2 == "finger_heart")

        // Chinese keyword matching for debugging & thanks.
        let dbgKw = pool.matchKeywordPool("请帮我排查这个 crash 堆栈")
        try expect(dbgKw == ["debugging", "inspect"])
        let thxKw = pool.matchKeywordPool("辛苦了太棒了")
        try expect(thxKw == ["finger_heart", "hand_heart"])

        // Work status contextual pick respects exclusion.
        let workPick = pool.pickWorkStatus(slot: "working", contextText: "修复 bug", excluding: "debugging")
        try expect(workPick == "inspect")
    }

    func routeFailoverAndSessionRecoveryPolicy() throws {
        let pin = String(repeating: "a", count: 64)
        let routes = RelayRouteResolver.candidates(
            baseURLString: "https://192.168.1.20:8444/",
            certSha256: pin,
            fallbackURLString: "https://mac.tail.ts.net:8443/",
            tunnelURLString: "https://tunnel.baifan.app/"
        )
        try expect(routes.count == 3)
        try expect(routes[0].kind == .lan && routes[0].usesPinnedTLS)
        try expect(routes[1].kind == .tailscale && !routes[1].usesPinnedTLS)
        try expect(routes[2].kind == .cloudTunnel && !routes[2].usesPinnedTLS)

        let preferredTS = RelayRouteResolver.candidates(
            baseURLString: "https://192.168.1.20:8444",
            certSha256: pin,
            fallbackURLString: "https://mac.tail.ts.net:8443",
            preferredKind: .tailscale
        )
        try expect(preferredTS.first?.kind == .tailscale)
        try expect(preferredTS.last?.kind == .lan)

        // Never allow cleartext fallback.
        let rejectedHttp = RelayRouteResolver.candidates(
            baseURLString: "https://192.168.1.20:8444",
            certSha256: pin,
            fallbackURLString: "http://mac.tail.ts.net:8443"
        )
        try expect(rejectedHttp.count == 1)

        // Failover only on unreachable transport with known non-acceptance.
        try expect(RelayRouteResolver.shouldFailover(httpStatus: nil, isTransportUnreachable: true, acceptanceUnknown: false))
        try expect(!RelayRouteResolver.shouldFailover(httpStatus: nil, isTransportUnreachable: true, acceptanceUnknown: true))
        try expect(!RelayRouteResolver.shouldFailover(httpStatus: 401, isTransportUnreachable: false, acceptanceUnknown: false))
        try expect(!RelayRouteResolver.shouldFailover(httpStatus: 500, isTransportUnreachable: true, acceptanceUnknown: false))

        // 404 stale session auto-recreation safety.
        try expect(!RelayRouteResolver.shouldAutoRecreateSession(httpStatus: 404, acceptanceUnknown: false))
        try expect(!RelayRouteResolver.shouldAutoRecreateSession(httpStatus: 404, acceptanceUnknown: true))
        try expect(!RelayRouteResolver.shouldAutoRecreateSession(httpStatus: 503, acceptanceUnknown: false))

        // TTS completion status covers both completed and idle.
        try expect(RelayRouteResolver.isSpeakableCompletionStatus("completed"))
        try expect(RelayRouteResolver.isSpeakableCompletionStatus("idle"))
        try expect(!RelayRouteResolver.isSpeakableCompletionStatus("running"))
    }

    func unifiedApprovalsAndPhase4CapabilitiesDecodeCleanly() throws {
        // 1. New relay payload with agentAccounts, approvalPolicies, unifiedApprovals, characterVault
        let capsJSON = """
        {
          "approvals": true,
          "macControl": true,
          "agentAccounts": true,
          "approvalPolicies": true,
          "unifiedApprovals": true,
          "characterVault": true
        }
        """
        let caps = try JSONDecoder().decode(RelayCapabilities.self, from: Data(capsJSON.utf8))
        try expect(caps.agentAccounts && caps.approvalPolicies && caps.unifiedApprovals && caps.characterVault)

        // 2. Legacy relay payload without new keys defaults safely to false
        let legacyCaps = try JSONDecoder().decode(RelayCapabilities.self, from: Data("{\"approvals\":true}".utf8))
        try expect(legacyCaps.approvals && !legacyCaps.agentAccounts && !legacyCaps.approvalPolicies && !legacyCaps.characterVault)

        // 3. Unified live-summary combining Agent + Mac Tier2 approvals projects waitingApproval
        let summaryJSON = """
        {
          "protocolVersion": 1,
          "hostName": "Marks-MacBook",
          "daemonOnline": true,
          "activeSessionCount": 0,
          "pendingApprovalTotal": 2,
          "pendingAgentApprovals": 0,
          "pendingMacApprovals": 2,
          "focus": null
        }
        """
        let summary = try JSONDecoder().decode(RelayLiveSummary.self, from: Data(summaryJSON.utf8))
        try expect(summary.pendingAgentApprovals == 0 && summary.pendingMacApprovals == 2 && summary.pendingApprovalTotal == 2)
        let proj = RemoteActivityProjection.from(summary: summary)
        try expect(proj.phase == .waitingApproval && proj.pendingApprovalCount == 2 && proj.actionSlug == "mac_approval")
    }
}
