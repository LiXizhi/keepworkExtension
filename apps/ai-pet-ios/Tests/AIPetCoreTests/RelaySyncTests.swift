import Foundation
import AIPetCore

@MainActor
struct RelaySyncTests {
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
        try expect(RelayRouteResolver.shouldAutoRecreateSession(httpStatus: 404, acceptanceUnknown: false))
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
