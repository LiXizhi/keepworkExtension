package com.keepwork.mobile;

import android.util.Base64;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import java.io.BufferedReader;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.ConnectException;
import java.net.NoRouteToHostException;
import java.net.SocketTimeoutException;
import java.net.URL;
import java.net.URLEncoder;
import java.net.UnknownHostException;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.security.cert.Certificate;
import java.security.cert.CertificateException;
import java.security.cert.X509Certificate;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.BooleanSupplier;
import javax.crypto.Cipher;
import javax.crypto.spec.GCMParameterSpec;
import javax.crypto.spec.SecretKeySpec;
import javax.net.ssl.HttpsURLConnection;
import javax.net.ssl.SSLContext;
import javax.net.ssl.TrustManager;
import javax.net.ssl.X509TrustManager;

/** Zero-dependency HTTPS + NDJSON client for keepwork-mobile-relay/v1. */
final class RelayClient {
    private static final int MAX_JSON_BYTES = 2 * 1024 * 1024;

    static final class RelayException extends IOException {
        final int statusCode;
        final String code;
        final boolean acceptanceUnknown;

        RelayException(String message, int statusCode, String code, boolean acceptanceUnknown) {
            super(message);
            this.statusCode = statusCode;
            this.code = code == null ? "" : code;
            this.acceptanceUnknown = acceptanceUnknown;
        }
    }

    static final class WorkspaceItem {
        final String id;
        final String name;
        final boolean exists;
        final String source;

        WorkspaceItem(String id, String name, boolean exists, String source) {
            this.id = id;
            this.name = name;
            this.exists = exists;
            this.source = source == null ? "" : source;
        }

        String sourceLabel() {
            switch (source) {
                case "allowlist": return "白名单";
                case "mcp": return "MCP";
                case "codex": return "Codex";
                case "claude": return "Claude";
                case "deepseek": return "DeepSeek";
                case "desktop": return "桌面授权";
                default: return source;
            }
        }
    }

    static final class SessionSummary {
        final String id;
        final String nativeThreadId;
        final String conversationId;
        final String roleId;
        final String backend;
        final String workspaceId;
        final String workspaceName;
        final String title;
        final String status;
        final long updatedAt;
        final String source;
        final String workSummary;
        final String accountId;
        final boolean unavailable;

        SessionSummary(String id, String nativeThreadId, String conversationId, String roleId,
                       String backend, String workspaceId, String workspaceName, String title,
                       String status, long updatedAt, String source, String workSummary, String accountId, boolean unavailable) {
            this.accountId = accountId;
            this.unavailable = unavailable;
            this.id = id;
            this.nativeThreadId = nativeThreadId;
            this.conversationId = conversationId;
            this.roleId = roleId;
            this.backend = backend;
            this.workspaceId = workspaceId;
            this.workspaceName = workspaceName;
            this.title = title;
            this.status = status;
            this.updatedAt = updatedAt;
            this.source = source;
            this.workSummary = workSummary;
        }

        boolean isNative() {
            return "native".equals(source) || (id != null && id.startsWith("native:"));
        }
    }

    static final class BackendInfo {
        final String id;
        final String name;
        final boolean available;
        final boolean protocolSupported;
        final String authState;
        final String error;

        final List<String> policies = new ArrayList<>();

        BackendInfo(String id, String name, boolean available, boolean protocolSupported, String authState, String error, JSONArray modes) {
            if (modes != null) for (int i = 0; i < modes.length(); i++) {
                String mode = modes.optString(i);
                if (!mode.isEmpty()) policies.add(mode);
            }
            this.id = id;
            this.name = name;
            this.available = available;
            this.protocolSupported = protocolSupported;
            this.authState = authState;
            this.error = error;
        }
    }

    static final class Handshake {
        final int protocolVersion;
        final String relayVersion;
        final String hostName;
        final boolean daemonOnline;
        final String daemonEngine;
        final String daemonVersion;
        final String daemonError;
        final List<WorkspaceItem> workspaces;
        final Map<String, BackendInfo> backends;
        final Map<String, String> roleDefaultBackends;
        final boolean supportsPetAssets;
        final boolean supportsMacControl;
        final boolean supportsScreenshots;
        final boolean supportsCloudTunnel;
        final boolean supportsAgentAccounts;
        final boolean supportsApprovalPolicies;
        final boolean supportsCharacterVault;
        final boolean supportsProgressSync;
        final boolean supportsSessionTargetChecks;
        final String tailscaleUrl;
        final String cloudTunnelUrl;

        final JSONObject voiceVaults;
        final String deviceId;

        Handshake(int protocolVersion, String relayVersion, String hostName, boolean daemonOnline,
                  String daemonEngine, String daemonVersion, String daemonError,
                  List<WorkspaceItem> workspaces, Map<String, BackendInfo> backends,
                  Map<String, String> roleDefaultBackends, boolean supportsPetAssets,
                  boolean supportsMacControl, boolean supportsScreenshots, boolean supportsCloudTunnel,
                  boolean supportsAgentAccounts, boolean supportsApprovalPolicies, boolean supportsCharacterVault,
                  boolean supportsProgressSync, String tailscaleUrl, String cloudTunnelUrl, String deviceId,
                  JSONObject voiceVaults) {
            this(protocolVersion, relayVersion, hostName, daemonOnline, daemonEngine, daemonVersion, daemonError,
                    workspaces, backends, roleDefaultBackends, supportsPetAssets, supportsMacControl,
                    supportsScreenshots, supportsCloudTunnel, supportsAgentAccounts, supportsApprovalPolicies,
                    supportsCharacterVault, supportsProgressSync, tailscaleUrl, cloudTunnelUrl, deviceId, voiceVaults, false);
        }

        Handshake(int protocolVersion, String relayVersion, String hostName, boolean daemonOnline,
                  String daemonEngine, String daemonVersion, String daemonError,
                  List<WorkspaceItem> workspaces, Map<String, BackendInfo> backends,
                  Map<String, String> roleDefaultBackends, boolean supportsPetAssets,
                  boolean supportsMacControl, boolean supportsScreenshots, boolean supportsCloudTunnel,
                  boolean supportsAgentAccounts, boolean supportsApprovalPolicies, boolean supportsCharacterVault, boolean supportsProgressSync,
                  String tailscaleUrl, String cloudTunnelUrl, String deviceId, JSONObject voiceVaults,
                  boolean supportsSessionTargetChecks) {
            this.supportsSessionTargetChecks = supportsSessionTargetChecks;
            this.deviceId = deviceId;
            this.voiceVaults = voiceVaults;
            this.protocolVersion = protocolVersion;
            this.relayVersion = relayVersion;
            this.hostName = hostName;
            this.daemonOnline = daemonOnline;
            this.daemonEngine = daemonEngine;
            this.daemonVersion = daemonVersion;
            this.daemonError = daemonError;
            this.workspaces = workspaces;
            this.backends = backends;
            this.roleDefaultBackends = roleDefaultBackends;
            this.supportsPetAssets = supportsPetAssets;
            this.supportsMacControl = supportsMacControl;
            this.supportsScreenshots = supportsScreenshots;
            this.supportsCloudTunnel = supportsCloudTunnel;
            this.supportsAgentAccounts = supportsAgentAccounts;
            this.supportsApprovalPolicies = supportsApprovalPolicies;
            this.supportsCharacterVault = supportsCharacterVault;
            this.supportsProgressSync = supportsProgressSync;
            this.tailscaleUrl = tailscaleUrl == null ? "" : tailscaleUrl;
            this.cloudTunnelUrl = cloudTunnelUrl == null ? "" : cloudTunnelUrl;
        }

        List<String> availableBackendIds() {
            List<String> out = new ArrayList<>();
            for (BackendInfo info : backends.values()) {
                if (info.available && info.protocolSupported) out.add(info.id);
            }
            return out;
        }
    }

    static final class ApprovalQuestion {
        final String id;
        final String header;
        final String prompt;
        final List<String> options;

        ApprovalQuestion(String id, String header, String prompt, List<String> options) {
            this.id = id;
            this.header = header == null ? "" : header;
            this.prompt = prompt == null ? "" : prompt;
            this.options = options == null ? Collections.emptyList() : options;
        }
    }

    static final class MacApproval {
        final String id;
        final String tool;
        final String action;
        final String title;
        final String detail;
        final String thumbnailBase64;

        MacApproval(String id, String tool, String action, String title, String detail, String thumbnailBase64) {
            this.id = id;
            this.tool = tool;
            this.action = action;
            this.title = title;
            this.detail = detail == null ? "" : detail;
            this.thumbnailBase64 = thumbnailBase64 == null ? "" : thumbnailBase64;
        }

        static MacApproval fromJson(JSONObject obj) {
            if (obj == null) return null;
            String id = obj.optString("id", obj.optString("approvalId", "")).trim();
            if (id.isEmpty()) return null;
            String thumb = obj.optString("thumbnailJpegBase64", obj.optString("thumbnailBase64", ""));
            return new MacApproval(
                    id,
                    obj.optString("tool", "computer_use"),
                    obj.optString("action", ""),
                    obj.optString("title", obj.optString("summary", "Mac 操控操作确认")),
                    obj.optString("detail", ""),
                    thumb);
        }
    }

    static final class PendingApproval {
        final String id;
        final String method;
        final String title;
        final String detail;
        final List<String> decisions;
        final List<ApprovalQuestion> questions;
        final boolean hasQuestions;

        PendingApproval(String id, String method, String title, String detail,
                        List<String> decisions, List<ApprovalQuestion> questions) {
            this.id = id;
            this.method = method;
            this.title = title;
            this.detail = detail;
            this.decisions = decisions;
            this.questions = questions == null ? Collections.emptyList() : questions;
            this.hasQuestions = !this.questions.isEmpty();
        }
    }

    static final class ChatMessage {
        final String id;
        final String role;
        final String type;
        final String title;
        final String text;
        final String status;
        final String preview;
        final boolean truncated, complete;

        ChatMessage(String id, String role, String type, String title, String text,
                    String status, String preview, boolean truncated, boolean complete) {
            this.complete = complete;
            this.id = id;
            this.role = role;
            this.type = type;
            this.title = title;
            this.text = text;
            this.status = status;
            this.preview = preview;
            this.truncated = truncated;
        }
    }

    static final class SessionSnapshot {
        final String id;
        final String conversationId;
        final String roleId;
        final String backend;
        final String workspaceId;
        final String workspaceName;
        final String status;
        final long cursor;
        final long updatedAt;
        final String error;
        final String workAction;
        final String workPose;
        final String workSummary;
        final List<PendingApproval> pending;
        final List<ChatMessage> messages;
        final String syncState;
        final String lastRequestId;
        final String accountId, title, policy, receiptState;
        final boolean unavailable;

        SessionSnapshot(String id, String conversationId, String roleId, String backend,
                        String workspaceId, String workspaceName, String status, long cursor,
                        long updatedAt, String error, String workAction, String workPose,
                        String workSummary, String syncState, String lastRequestId,
                        List<PendingApproval> pending, List<ChatMessage> messages, JSONObject source) {
            this.accountId = source.optString("accountId", "default");
            this.unavailable = source.optBoolean("busy") || source.optBoolean("archived") || source.optBoolean("externalBusy");
            this.title = source.optString("title", "");
            this.policy = source.isNull("approvalMode") ? "" : source.optString("approvalMode");
            JSONObject last = source.optJSONObject("lastSubmission");
            this.receiptState = last == null ? "" : last.optString("state");
            this.id = id;
            this.conversationId = conversationId;
            this.roleId = roleId;
            this.backend = backend;
            this.workspaceId = workspaceId;
            this.workspaceName = workspaceName;
            this.status = status;
            this.cursor = cursor;
            this.updatedAt = updatedAt;
            this.error = error;
            this.workAction = workAction;
            this.workPose = workPose == null ? "" : workPose;
            this.workSummary = workSummary;
            this.pending = pending;
            this.messages = messages;
            this.syncState = syncState;
            this.lastRequestId = lastRequestId;
        }

        boolean isActive() {
            return SessionProgress.isActive(status);
        }

        boolean blocksSubmission() {
            return isActive() || "uncertain".equals(status);
        }

        String safeSummary() {
            return SessionProgress.summary(status, error, syncState, !pending.isEmpty());
        }

        String banner() {
            if (error.startsWith("NATIVE_STATE_PERSIST_FAILED")) return "执行结果尚未保存，请重新同步，避免重复提交";
            if (!isActive()) {
                String note = SessionProgress.syncNote(syncState);
                return note.isEmpty() || "uncertain".equals(status) ? safeSummary() : safeSummary() + " · " + note;
            }
            if (!pending.isEmpty() || "waiting".equals(status) || !SessionProgress.syncNote(syncState).isEmpty()) return safeSummary();
            return workSummary.isEmpty() ? safeSummary() : workSummary;
        }
    }

    interface StreamListener {
        void onSnapshot(SessionSnapshot snapshot);
        void onStreamError(String message);
    }

    static final class StreamHandle {
        private final AtomicBoolean closed = new AtomicBoolean(false);
        private volatile HttpsURLConnection connection;
        private Thread thread;

        void attach(Thread worker) {
            thread = worker;
        }

        void setConnection(HttpsURLConnection con) {
            connection = con;
            if (closed.get() && con != null) con.disconnect();
        }

        boolean isClosed() {
            return closed.get();
        }

        void close() {
            if (!closed.compareAndSet(false, true)) return;
            HttpsURLConnection con = connection;
            if (con != null) {
                try {
                    con.disconnect();
                } catch (Exception ignored) {
                }
            }
            Thread t = thread;
            if (t != null) t.interrupt();
        }
    }

    static final class PairResult {
        final String deviceId;
        final String hostName;
        final String pairingToken;
        final String certSha256;
        final String lanUrl;
        final String tailscaleUrl;

        PairResult(String deviceId, String hostName, String pairingToken,
                   String certSha256, String lanUrl, String tailscaleUrl) {
            this.deviceId = deviceId;
            this.hostName = hostName;
            this.pairingToken = pairingToken;
            this.certSha256 = certSha256;
            this.lanUrl = lanUrl;
            this.tailscaleUrl = tailscaleUrl;
        }
    }

    static final class PairRequestResult {
        final String requestId;
        final String claimSecret;
        final String verifyCode;
        final int expiresInSeconds;
        final String deviceId;
        final String hostName;

        PairRequestResult(String requestId, String claimSecret, String verifyCode,
                          int expiresInSeconds, String deviceId, String hostName) {
            this.requestId = requestId;
            this.claimSecret = claimSecret;
            this.verifyCode = verifyCode;
            this.expiresInSeconds = expiresInSeconds;
            this.deviceId = deviceId;
            this.hostName = hostName;
        }

        String formattedVerifyCode() {
            if (verifyCode != null && verifyCode.length() == 6) {
                return verifyCode.substring(0, 3) + " " + verifyCode.substring(3);
            }
            return verifyCode == null ? "" : verifyCode;
        }
    }

    static final class PairPollResult {
        final String status;
        final int remainingSeconds;
        final String error;
        final PairResult pairResult;

        PairPollResult(String status, int remainingSeconds, String error, PairResult pairResult) {
            this.status = status;
            this.remainingSeconds = remainingSeconds;
            this.error = error;
            this.pairResult = pairResult;
        }
    }

    private RelayClient() {}

    private static JSONObject postPinnedJson(String lanUrl, String expectedCertSha256,
                                             String path, JSONObject reqBody,
                                             int readTimeoutMs) throws IOException {
        String base = RelayStore.normalizeHttpsUrl(lanUrl);
        if (base == null) throw new RelayException("仅支持 https:// 局域网地址", 0, "INVALID_URL", false);
        String pin = RelayStore.normalizeSha256(expectedCertSha256);
        if (pin.isEmpty()) throw new RelayException("缺少合法的 Mac 证书指纹，拒绝不安全连接", 0, "INVALID_CERT_PIN", false);

        URL url = new URL(base + path);
        HttpsURLConnection con = (HttpsURLConnection) url.openConnection();
        con.setInstanceFollowRedirects(false);
        con.setRequestMethod("POST");
        con.setConnectTimeout(10000);
        con.setReadTimeout(readTimeoutMs);
        con.setRequestProperty("Cache-Control", "no-store");
        applyPinnedTls(con, pin);

        try {
            byte[] bytes = (reqBody == null ? new JSONObject() : reqBody).toString().getBytes(StandardCharsets.UTF_8);
            con.setDoOutput(true);
            con.setRequestProperty("Content-Type", "application/json; charset=utf-8");
            con.setFixedLengthStreamingMode(bytes.length);
            try (OutputStream out = con.getOutputStream()) {
                out.write(bytes);
            }
            int status = con.getResponseCode();
            InputStream stream = (status >= 200 && status < 300) ? con.getInputStream() : con.getErrorStream();
            String text = stream == null ? "" : readBounded(stream, MAX_JSON_BYTES);
            JSONObject parsed = null;
            if (!text.isEmpty()) {
                try {
                    parsed = new JSONObject(text);
                } catch (JSONException ignored) {
                }
            }
            if (status < 200 || status >= 300) {
                String errMsg = parsed != null && parsed.has("error")
                        ? parsed.optString("error")
                        : ("配对请求失败 HTTP " + status);
                String errCode = parsed != null ? parsed.optString("code", "") : "";
                throw new RelayException(errMsg, status, errCode, false);
            }
            if (parsed == null) throw new RelayException("Mac 返回了无效配对响应", status, "INVALID_RESPONSE", false);
            return parsed;
        } finally {
            con.disconnect();
        }
    }

    private static PairResult parseApprovedPairResult(JSONObject parsed, String fallbackBase, String expectedPin) throws IOException {
        String token = parsed.optString("pairingToken", "").trim();
        if (token.length() < 24) {
            throw new RelayException("Mac 返回的配对凭证无效", 200, "INVALID_RESPONSE", false);
        }
        String returnedPin = RelayStore.normalizeSha256(parsed.optString("certSha256", ""));
        if (!returnedPin.isEmpty() && !constantTimeEquals(returnedPin, expectedPin)) {
            throw new RelayException("Mac 证书指纹不一致，已中止配对", 200, "CERT_PIN_MISMATCH", false);
        }
        String finalLanUrl = RelayStore.normalizeHttpsUrl(parsed.optString("lanUrl", ""));
        if (finalLanUrl == null) finalLanUrl = fallbackBase;
        String tsUrl = RelayStore.normalizeHttpsUrl(parsed.optString("tailscaleUrl", ""));
        return new PairResult(
                parsed.optString("deviceId", "").trim(),
                parsed.optString("hostName", "").trim(),
                token,
                expectedPin,
                finalLanUrl,
                tsUrl == null ? "" : tsUrl);
    }

    /** AirDrop-style step 1: initiates pairing on Mac and triggers native approval popup. */
    static PairRequestResult requestInteractivePairing(String lanUrl, String expectedCertSha256,
                                                       String clientName) throws IOException {
        JSONObject reqBody;
        try {
            reqBody = new JSONObject().put("clientName", clientName == null ? "Android" : clientName);
        } catch (JSONException e) {
            throw new IOException("无法构建配对请求", e);
        }
        JSONObject parsed = postPinnedJson(lanUrl, expectedCertSha256, "/v1/pair/request", reqBody, 15000);
        String requestId = parsed.optString("requestId", "").trim();
        String claimSecret = parsed.optString("claimSecret", "").trim();
        String verifyCode = parsed.optString("verifyCode", "").trim();
        if (requestId.isEmpty() || claimSecret.isEmpty() || !verifyCode.matches("\\d{6}")) {
            throw new RelayException("Mac 返回的弹窗配对信息无效", 200, "INVALID_RESPONSE", false);
        }
        return new PairRequestResult(
                requestId,
                claimSecret,
                verifyCode,
                parsed.optInt("expiresInSeconds", 60),
                parsed.optString("deviceId", "").trim(),
                parsed.optString("hostName", "").trim());
    }

    /** AirDrop-style step 2: polls Mac approval outcome and claims token once approved. */
    static PairPollResult pollInteractivePairing(String lanUrl, String expectedCertSha256,
                                                 String requestId, String claimSecret) throws IOException {
        String base = RelayStore.normalizeHttpsUrl(lanUrl);
        String pin = RelayStore.normalizeSha256(expectedCertSha256);
        JSONObject reqBody;
        try {
            reqBody = new JSONObject()
                    .put("requestId", requestId)
                    .put("claimSecret", claimSecret);
        } catch (JSONException e) {
            throw new IOException("无法构建轮询请求", e);
        }
        JSONObject parsed = postPinnedJson(lanUrl, expectedCertSha256, "/v1/pair/poll", reqBody, 10000);
        String status = parsed.optString("status", "pending").trim();
        if ("approved".equals(status)) {
            PairResult result = parseApprovedPairResult(parsed, base, pin);
            return new PairPollResult("approved", 0, "", result);
        }
        return new PairPollResult(
                status,
                parsed.has("remainingSeconds") ? Math.max(0, parsed.optInt("remainingSeconds", 0)) : -1,
                parsed.optString("error", ""),
                null);
    }

    /** Best-effort cancellation to close the native Mac approval popup when user cancels on phone. */
    static void cancelInteractivePairing(String lanUrl, String expectedCertSha256,
                                         String requestId, String claimSecret) {
        if (requestId == null || requestId.isEmpty() || claimSecret == null || claimSecret.isEmpty()) return;
        try {
            JSONObject reqBody = new JSONObject()
                    .put("requestId", requestId)
                    .put("claimSecret", claimSecret);
            postPinnedJson(lanUrl, expectedCertSha256, "/v1/pair/cancel", reqBody, 5000);
        } catch (Exception ignored) {
        }
    }

    /**
     * Claims a one-time 6-digit Wi-Fi pairing challenge over strict SHA-256 certificate-pinned HTTPS.
     * Never allows cleartext HTTP or unpinned self-signed TLS.
     */
    static PairResult claimPairing(String lanUrl, String expectedCertSha256,
                                   String code, String clientName) throws IOException {
        String base = RelayStore.normalizeHttpsUrl(lanUrl);
        if (base == null) throw new RelayException("仅支持 https:// 局域网地址", 0, "INVALID_URL", false);
        String pin = RelayStore.normalizeSha256(expectedCertSha256);
        if (pin.isEmpty()) throw new RelayException("缺少合法的 Mac 证书指纹，拒绝不安全连接", 0, "INVALID_CERT_PIN", false);
        String cleanCode = code == null ? "" : code.replaceAll("\\s+", "");
        if (!cleanCode.matches("\\d{6}")) {
            throw new RelayException("请输入 6 位数字配对码", 0, "INVALID_PAIRING_CODE", false);
        }

        JSONObject reqBody;
        try {
            reqBody = new JSONObject()
                    .put("code", cleanCode)
                    .put("clientName", clientName == null ? "Android" : clientName);
        } catch (JSONException e) {
            throw new IOException("无法构建配对请求", e);
        }
        JSONObject parsed = postPinnedJson(base, pin, "/v1/pair/claim", reqBody, 15000);
        return parseApprovedPairResult(parsed, base, pin);
    }

    static final String ROUTE_LAN = "lan";
    static final String ROUTE_TAILSCALE = "tailscale";
    static final String ROUTE_TUNNEL = "cloudTunnel";

    private static final ConcurrentHashMap<String, String> PREFERRED_ROUTE = new ConcurrentHashMap<>();

    static final class RouteTarget {
        final String kind;
        final String baseUrl;
        final String pinnedCertSha256;

        RouteTarget(String kind, String baseUrl, String pinnedCertSha256) {
            this.kind = kind;
            this.baseUrl = baseUrl;
            this.pinnedCertSha256 = pinnedCertSha256 == null ? "" : pinnedCertSha256;
        }

        boolean usesPinnedTls() {
            return ROUTE_LAN.equals(kind) && pinnedCertSha256.length() == 64;
        }
    }

    static String activeRouteBadge(String hostId) {
        if (hostId == null || hostId.isEmpty()) return "";
        String route = PREFERRED_ROUTE.get(hostId);
        if (ROUTE_LAN.equals(route)) return "Wi-Fi 直连";
        if (ROUTE_TAILSCALE.equals(route)) return "Tailscale 远程";
        if (ROUTE_TUNNEL.equals(route)) return "云端加密隧道";
        return "";
    }

    static List<RouteTarget> resolveTargets(RelayStore.HostProfile host, boolean preferPrimary) throws RelayException {
        if (host == null) throw new RelayException("尚未配置远程电脑", 0, "NO_HOST", false);
        List<RouteTarget> list = new ArrayList<>();
        String primary = RelayStore.normalizeHttpsUrl(host.baseUrl);
        if (primary != null) {
            String kind = host.isPinnedLan() ? ROUTE_LAN : ROUTE_TAILSCALE;
            list.add(new RouteTarget(kind, primary, host.isPinnedLan() ? host.certSha256 : ""));
        }
        if (host.hasFallback()) {
            String fb = RelayStore.normalizeHttpsUrl(host.fallbackUrl);
            if (fb != null && !fb.equals(primary)) {
                list.add(new RouteTarget(ROUTE_TAILSCALE, fb, ""));
            }
        }
        if (host.hasTunnel() && host.deviceId != null && !host.deviceId.isEmpty()) {
            String tun = RelayStore.normalizeHttpsUrl(host.tunnelUrl);
            if (tun != null && !tun.equals(primary)) {
                list.add(new RouteTarget(ROUTE_TUNNEL, tun, ""));
            }
        }
        if (list.isEmpty()) throw new RelayException("仅支持 https:// 中继地址", 0, "INVALID_URL", false);
        if (!preferPrimary && host.id != null) {
            String hint = PREFERRED_ROUTE.get(host.id);
            if (hint != null) {
                for (int i = 1; i < list.size(); i++) {
                    if (hint.equals(list.get(i).kind)) {
                        RouteTarget chosen = list.remove(i);
                        list.add(0, chosen);
                        break;
                    }
                }
            }
        }
        return list;
    }

    private static boolean isFailoverTransportFailure(IOException e) {
        return (e instanceof ConnectException)
                || (e instanceof SocketTimeoutException)
                || (e instanceof UnknownHostException)
                || (e instanceof NoRouteToHostException);
    }

    // JSONObject.optBoolean also accepts the string "true". A scope guarantee
    // must be an explicit boolean from this handshake.
    static boolean advertised(Object flag) { return Boolean.TRUE.equals(flag); }

    static Handshake handshake(RelayStore.HostProfile host) throws IOException {
        JSONObject json = requestJson(host, "GET", "/v1/handshake?probe=executable", null, 15000, true);
        List<WorkspaceItem> workspaces = new ArrayList<>();
        JSONArray wsArr = json.optJSONArray("workspaces");
        if (wsArr != null) {
            for (int i = 0; i < wsArr.length(); i++) {
                JSONObject w = wsArr.optJSONObject(i);
                if (w != null && !w.optString("id").isEmpty()) {
                    workspaces.add(new WorkspaceItem(
                            w.optString("id"),
                            w.optString("name", w.optString("id")),
                            w.optBoolean("exists", false),
                            w.optString("source", "")));
                }
            }
        }
        Map<String, BackendInfo> backends = new LinkedHashMap<>();
        JSONObject beObj = json.optJSONObject("backends");
        if (beObj != null) {
            Iterator<String> keys = beObj.keys();
            while (keys.hasNext()) {
                String id = keys.next();
                JSONObject b = beObj.optJSONObject(id);
                if (b != null) {
                    backends.put(id, new BackendInfo(
                            id,
                            b.optString("name", RelayStore.backendDisplayName(id)),
                            b.optBoolean("available", false),
                            b.optBoolean("protocolSupported", true),
                            b.optString("authState", "unknown"),
                            b.optString("error", ""), b.optJSONArray("approvalModes")));
                }
            }
        }
        Map<String, String> roleDefaults = new LinkedHashMap<>();
        JSONObject routes = json.optJSONObject("roleRoutes");
        if (routes != null) {
            Iterator<String> keys = routes.keys();
            while (keys.hasNext()) {
                String roleId = keys.next();
                JSONObject r = routes.optJSONObject(roleId);
                if (r != null) {
                    String be = r.isNull("backend") ? "" : r.optString("backend", "");
                    roleDefaults.put(roleId, be);
                }
            }
        }
        JSONObject caps = json.optJSONObject("capabilities");
        boolean supportsPetAssets = caps != null && caps.optBoolean("petAssets", false);
        boolean supportsMacControl = caps != null && caps.optBoolean("macControl", false);
        boolean supportsScreenshots = caps != null && caps.optBoolean("screenshots", false);
        boolean supportsCloudTunnel = caps != null && caps.optBoolean("cloudTunnel", false);
        boolean supportsAgentAccounts = caps != null && caps.optBoolean("agentAccounts", false);
        boolean supportsApprovalPolicies = caps != null && caps.optBoolean("approvalPolicies", false);
        boolean supportsCharacterVault = caps != null && caps.optBoolean("characterVault", false);
        return new Handshake(
                json.optInt("protocolVersion", 1),
                json.optString("relayVersion", ""),
                json.optString("hostName", host.label),
                json.optBoolean("daemonOnline", false),
                json.optString("daemonEngine", ""),
                json.optString("daemonVersion", ""),
                json.optString("daemonError", ""),
                Collections.unmodifiableList(workspaces),
                Collections.unmodifiableMap(backends),
                Collections.unmodifiableMap(roleDefaults),
                supportsPetAssets,
                supportsMacControl,
                supportsScreenshots,
                supportsCloudTunnel,
                supportsAgentAccounts,
                supportsApprovalPolicies,
                supportsCharacterVault,
                caps != null && caps.optBoolean("progressSync", false),
                json.optString("tailscaleUrl", ""),
                json.optString("cloudTunnelUrl", ""), json.optString("deviceId", ""),
                caps != null && advertised(caps.opt("scopedCharacterVault")) ? json.optJSONObject("voiceVaults") : null,
                caps != null && advertised(caps.opt("sessionTargetChecks")));
    }

    static SessionSnapshot createSession(RelayStore.HostProfile host, String conversationId,
                                         String roleId, String backend, String workspaceId,
                                         String mode) throws IOException {
        return createSession(host, conversationId, roleId, backend, workspaceId, mode, null, null);
    }

    static SessionSnapshot createSession(RelayStore.HostProfile host, String conversationId,
                                         String roleId, String backend, String workspaceId,
                                         String mode, String accountId, String approvalMode) throws IOException {
        try {
            JSONObject body = new JSONObject()
                    .put("conversationId", conversationId)
                    .put("roleId", roleId)
                    .put("backend", backend)
                    .put("workspaceId", workspaceId)
                    .put("mode", mode == null || mode.isEmpty() ? "craft" : mode);
            if (accountId != null && !accountId.isEmpty() && !"default".equals(accountId)) {
                body.put("accountId", accountId);
            }
            if (approvalMode != null && !approvalMode.isEmpty() && !"default".equals(approvalMode)) {
                body.put("approvalMode", approvalMode);
            }
            JSONObject json = requestJson(host, "POST", "/v1/sessions", body, 35000);
            return parseSession(json);
        } catch (JSONException e) {
            throw new IOException("无法构建会话请求", e);
        }
    }

    static boolean syncReadFallback(int status, String code) {
        return status == 405 || status == 501
                || (status == 404 && ("NOT_FOUND".equals(code) || "UNSUPPORTED_FEATURE".equals(code)))
                || (status == 400 && "UNSUPPORTED_FEATURE".equals(code));
    }

    static SessionSnapshot syncSession(RelayStore.HostProfile host, String sessionId, boolean supported) throws IOException {
        if (!supported) return getSession(host, sessionId);
        String encoded = URLEncoder.encode(sessionId, StandardCharsets.UTF_8.name());
        try {
            return parseSession(requestJson(host, "POST", "/v1/sessions/" + encoded + "/sync", new JSONObject(), 45000));
        } catch (RelayException e) {
            // The paired relay can have been downgraded since the last handshake.
            if (syncReadFallback(e.statusCode, e.code)) return getSession(host, sessionId);
            throw e;
        }
    }

    static SessionSnapshot getSession(RelayStore.HostProfile host, String sessionId) throws IOException {
        String encoded = URLEncoder.encode(sessionId, StandardCharsets.UTF_8.name());
        return parseSession(requestJson(host, "GET", "/v1/sessions/" + encoded, null, 15000));
    }

    static List<SessionSummary> listSessions(RelayStore.HostProfile host) throws IOException {
        JSONObject json = requestJson(host, "GET", "/v1/sessions?limit=30&includeNative=1", null, 15000);
        List<SessionSummary> out = new ArrayList<>();
        JSONArray arr = json.optJSONArray("sessions");
        if (arr != null) {
            for (int i = 0; i < arr.length(); i++) {
                JSONObject s = arr.optJSONObject(i);
                if (s == null) continue;
                String id = s.optString("id", "").trim();
                if (id.isEmpty()) continue;
                out.add(new SessionSummary(
                        id,
                        s.optString("nativeThreadId", ""),
                        s.optString("conversationId", ""),
                        s.optString("roleId", ""),
                        s.optString("backend", "codex"),
                        s.optString("workspaceId", ""),
                        s.optString("workspaceName", ""),
                        s.optString("title", s.optString("workspaceName", "会话")),
                        s.optString("status", "idle"),
                        s.optLong("updatedAt", 0L),
                        s.optString("source", "mcp"),
                        s.optString("workSummary", ""), s.optString("accountId", "default"),
                        s.optBoolean("busy") || s.optBoolean("archived") || s.optBoolean("externalBusy")));
            }
        }
        return Collections.unmodifiableList(out);
    }

    static SessionSnapshot attachSession(RelayStore.HostProfile host, String sessionId,
                                         String nativeThreadId, String backend, String roleId, String workspace, String account) throws IOException {
        try {
            JSONObject body = new JSONObject();
            body.put("accountId", account).put("workspaceId", workspace);
            if (sessionId != null && !sessionId.isEmpty()) body.put("sessionId", sessionId);
            if (nativeThreadId != null && !nativeThreadId.isEmpty()) body.put("nativeThreadId", nativeThreadId);
            if (backend != null && !backend.isEmpty()) body.put("backend", backend);
            if (roleId != null && !roleId.isEmpty()) body.put("roleId", roleId);
            JSONObject json = requestJson(host, "POST", "/v1/sessions/attach", body, 25000);
            return parseSession(json);
        } catch (JSONException e) {
            throw new IOException("无法构建会话接入请求", e);
        }
    }

    static Map<String, String> accounts(RelayStore.HostProfile host) throws IOException {
        JSONArray rows = requestJson(host, "GET", "/v1/agents/codex/accounts", null, 10000).optJSONArray("accounts");
        Map<String, String> out = new LinkedHashMap<>();
        out.put("default", "默认账号");
        if (rows != null) for (int i = 0; i < rows.length(); i++) {
            JSONObject item = rows.optJSONObject(i);
            if (item != null && !item.optString("id").isEmpty())
                out.put(item.optString("id"), item.optString("name", item.optString("id")));
        }
        return out;
    }

    static SessionSnapshot sendTurn(RelayStore.HostProfile host, String sessionId,
                 String requestId, String text, String inputMode, String accountId, String approvalMode,
                 String workspaceId, String backend, String roleId) throws IOException {
        try {
            JSONObject body = new JSONObject().put("requestId", requestId).put("text", text)
                    .put("inputMode", inputMode).put("accountId", accountId).put("roleId", roleId)
                    .put("workspaceId", workspaceId).put("backend", backend);
            if (!approvalMode.isEmpty()) body.put("approvalMode", approvalMode);
            JSONObject response = requestJson(host, "POST", "/v1/sessions/" +
                    URLEncoder.encode(sessionId, "UTF-8") + "/turns", body, 35000);
            JSONObject receipt = response.optJSONObject("submission");
            JSONObject session = response.optJSONObject("session");
            if (session == null) session = response;
            if (receipt == null) receipt = session.optJSONObject("lastSubmission");
            if (receipt == null || response.optBoolean("acceptanceUnknown") || receipt.optBoolean("acceptanceUnknown"))
                throw unconfirmed();
            verifyReceipt(sessionId, requestId, session.optString("id"),
                    receipt.optString("requestId"), receipt.optString("id"), receipt.optString("state"));
            return parseSession(session);
        } catch (JSONException e) {
            throw new IOException("无法解析任务回执", e);
        }
    }

    static void verifyReceipt(String sessionId, String requestId, String actualSession,
                              String actualRequest, String legacyId, String state) throws RelayException {
        if (sessionId.isEmpty() || requestId.isEmpty() || !sessionId.equals(actualSession)
                || !requestId.equals(actualRequest.isEmpty() ? legacyId : actualRequest)
                || (!legacyId.isEmpty() && !requestId.equals(legacyId))
                || !confirmedSubmission(state))
            throw unconfirmed();
    }

    static boolean confirmedSubmission(String state) {
        return java.util.Arrays.asList("accepted", "submitted", "running", "completed", "started", "queued").contains(state);
    }

    // Use only the pair's advertised role binding. Never issue an unscoped legacy Vault request.
    private static JSONObject vaultContext(RelayStore.HostProfile host, JSONObject identity, String role,
                                           String workspace, String session, String account) throws IOException, JSONException {
        String user = identity.getString("userId"), character = identity.getString("characterId");
        if (role.isEmpty() || user.isEmpty() || character.isEmpty()) return null;
        android.net.Uri.Builder uri = new android.net.Uri.Builder().path("/v1/vault/context")
                .appendQueryParameter("roleId", role).appendQueryParameter("userId", user)
                .appendQueryParameter("characterId", character);
        if (!session.isEmpty()) uri.appendQueryParameter("workspaceId", workspace)
                .appendQueryParameter("sessionId", session).appendQueryParameter("accountId", account);
        JSONObject reply = requestJson(host, "GET", uri.toString(), null, 5000);
        return reply.optBoolean("found") && user.equals(reply.getString("userId"))
                && character.equals(reply.getString("characterId")) ? reply : null;
    }

    static String persona(RelayStore.HostProfile host, JSONObject identity, String role) {
        try {
            JSONObject reply = vaultContext(host, identity, role, "", "", "");
            if (reply != null) return reply.optString("instructionsSummary");
        } catch (Exception ignored) { /* Optional enrichment, never hold up a call. */ }
        return "";
    }

    // Relay verifies this exact triple against MCP before returning unresolved cards.
    // Keep them separate from persona instructions and discard untrusted metadata.
    static String handoffs(RelayStore.HostProfile host, JSONObject identity, String role,
                           String workspace, String session, String account) {
        try {
            if (workspace.isEmpty() || session.isEmpty() || account.isEmpty()) return "";
            JSONObject reply = vaultContext(host, identity, role, workspace, session, account);
            JSONArray cards = reply == null ? null : reply.optJSONArray("activeHandoffs");
            if (cards == null) return "";
            StringBuilder summary = new StringBuilder();
            for (int i = 0; i < Math.min(4, cards.length()); i++) {
                JSONObject card = cards.optJSONObject(i);
                if (card == null || !card.isNull("resolvedAt")) continue;
                String goal = handoffText(card.opt("goal"), 140);
                if (goal.isEmpty()) continue;
                String label = (summary.length() == 0 ? "" : "\n") + "目标：" + goal;
                if (summary.length() + label.length() > 600) break;
                summary.append(label);
                JSONArray steps = card.optJSONArray("nextSteps");
                if (steps == null) continue;
                for (int j = 0; j < Math.min(2, steps.length()); j++) {
                    String step = handoffText(steps.opt(j), 80);
                    String line = "\n下一步：" + step;
                    if (!step.isEmpty() && summary.length() + line.length() <= 600) summary.append(line);
                }
            }
            return summary.toString();
        } catch (Exception ignored) { return ""; }
    }

    static String handoffText(Object raw, int limit) {
        if (!(raw instanceof String)) return "";
        String text = ((String)raw).trim();
        if (text.length() > limit || !ConversationTimeline.safe(text) || text.contains("[REDACTED]")
                || text.contains("```")) return "";
        return text.replaceAll("[\\p{Cntrl}\\p{Cf}\\s]+", " ");
    }

    static boolean saveVoiceMemory(RelayStore.HostProfile host, JSONObject identity, String role, String summary) {
        try {
            JSONObject body = new JSONObject().put("roleId", role)
                    .put("userId", identity.getString("userId")).put("characterId", identity.getString("characterId"))
                    .put("sourceApp", "android-realtime-voice").put("title", "手动保存的语音摘要").put("summary", summary);
            return requestJson(host, "POST", "/v1/vault/receipts", body, 6000).optBoolean("ok");
        } catch (Exception ignored) { return false; }
    }

    static void recordAccepted(RelayStore.HostProfile host, JSONObject identity, String role) {
        try {
            JSONObject body = new JSONObject().put("roleId", role)
                    .put("userId", identity.getString("userId")).put("characterId", identity.getString("characterId"))
                    .put("sourceApp", "android-realtime-voice").put("summary", "电脑已接收语音任务");
            requestJson(host, "POST", "/v1/vault/receipts", body, 6000);
        } catch (Exception ignored) { /* A receipt failure must never retry the task. */ }
    }

    static SessionSnapshot interrupt(RelayStore.HostProfile host, String sessionId) throws IOException {
        String encoded = URLEncoder.encode(sessionId, StandardCharsets.UTF_8.name());
        return parseSession(requestJson(host, "POST", "/v1/sessions/" + encoded + "/interrupt", new JSONObject(), 15000));
    }

    static SessionSnapshot respond(RelayStore.HostProfile host, String sessionId,
                                   String pendingId, String decision) throws IOException {
        try {
            String encoded = URLEncoder.encode(sessionId, StandardCharsets.UTF_8.name());
            JSONObject body = new JSONObject()
                    .put("id", pendingId)
                    .put("decision", decision);
            return parseSession(requestJson(host, "POST", "/v1/sessions/" + encoded + "/respond", body, 15000));
        } catch (JSONException e) {
            throw new IOException("无法构建审批回复", e);
        }
    }

    static SessionSnapshot respondAnswers(RelayStore.HostProfile host, String sessionId,
                                          String pendingId, Map<String, String> answers) throws IOException {
        try {
            String encoded = URLEncoder.encode(sessionId, StandardCharsets.UTF_8.name());
            JSONObject ansObj = new JSONObject();
            if (answers != null) {
                for (Map.Entry<String, String> e : answers.entrySet()) {
                    ansObj.put(e.getKey(), e.getValue());
                }
            }
            JSONObject body = new JSONObject()
                    .put("id", pendingId)
                    .put("answers", ansObj);
            return parseSession(requestJson(host, "POST", "/v1/sessions/" + encoded + "/respond", body, 15000));
        } catch (JSONException e) {
            throw new IOException("无法构建问答回复", e);
        }
    }

    static JSONObject fetchMacStatus(RelayStore.HostProfile host) throws IOException {
        return requestJson(host, "GET", "/v1/mac/status", null, 10000);
    }

    static boolean screenshotRevoked(Object ok, Object alwaysAllow, Object pending) {
        // Rust returns an explicit acknowledgement. Node returns the setting
        // and pending state without an ok field. Never default a missing grant to false.
        if (!Boolean.FALSE.equals(alwaysAllow)) return false;
        if (pending != null && !Boolean.FALSE.equals(pending)) return false;
        return Boolean.TRUE.equals(ok) || (ok == null && Boolean.FALSE.equals(pending));
    }

    static boolean screenshotPermissionUnsupported(IOException failure) {
        if (!(failure instanceof RelayException)) return false;
        RelayException error = (RelayException)failure;
        return error.statusCode == 404 || error.statusCode == 405 || error.statusCode == 501
                || (error.statusCode == 400 && "UNSUPPORTED_FEATURE".equals(error.code));
    }

    static void revokeScreenshotPermission(RelayStore.HostProfile host) throws IOException {
        try {
            JSONObject body = new JSONObject().put("alwaysAllowScreenshots", false);
            JSONObject reply = requestJson(host, "POST", "/v1/mac/screenshot-permission", body, 10000);
            if (Boolean.FALSE.equals(reply.opt("supported")))
                throw new RelayException("电脑端不支持此设置", 501, "UNSUPPORTED_FEATURE", false);
            if (reply.has("supported") && !Boolean.TRUE.equals(reply.opt("supported"))) throw unconfirmed();
            if (reply.has("error") || !screenshotRevoked(reply.opt("ok"),
                    reply.opt("alwaysAllowScreenshots"), reply.opt("pending"))) throw unconfirmed();
        } catch (JSONException e) {
            throw new IOException("无法构建截图设置请求", e);
        }
    }

    static JSONObject captureMacScreenshot(RelayStore.HostProfile host) throws IOException {
        try {
            JSONObject body = new JSONObject()
                    .put("maxWidth", 960)
                    .put("quality", 0.62)
                    .put("maxBytes", 250 * 1024);
            return requestJson(host, "POST", "/v1/mac/screenshot", body, 20000);
        } catch (JSONException e) {
            throw new IOException("无法构建截屏请求", e);
        }
    }

    static JSONObject submitMacAction(RelayStore.HostProfile host, JSONObject args) throws IOException {
        try {
            JSONObject payload = args == null ? new JSONObject() : new JSONObject(args.toString());
            String tool = payload.optString("tool", "").trim();
            String action = payload.optString("action", "").trim();
            if (tool.isEmpty()) tool = "mac_apps";
            if (action.isEmpty()) action = "status";
            if ("computer_use".equals(tool) && "screenshot".equals(action)) {
                return captureMacScreenshot(host);
            }
            payload.put("tool", tool);
            payload.put("action", action);
            if (!payload.has("params")) {
                payload.put("params", new JSONObject(payload.toString()));
            }
            return requestJson(host, "POST", "/v1/mac/actions", payload, 30000);
        } catch (JSONException e) {
            throw new IOException("无法构建 Mac 操控请求", e);
        }
    }

    static JSONObject respondMacApproval(RelayStore.HostProfile host, String approvalId, String decision) throws IOException {
        try {
            String encoded = URLEncoder.encode(approvalId, StandardCharsets.UTF_8.name());
            JSONObject body = new JSONObject().put("decision", decision);
            return requestJson(host, "POST", "/v1/mac/approvals/" + encoded + "/respond", body, 30000);
        } catch (JSONException e) {
            throw new IOException("无法构建 Mac 审批请求", e);
        }
    }

    static JSONObject emergencyStopMac(RelayStore.HostProfile host, String reason) throws IOException {
        try {
            JSONObject body = new JSONObject().put("reason", reason == null ? "android_emergency_stop" : reason);
            return requestJson(host, "POST", "/v1/mac/stop", body, 10000);
        } catch (JSONException e) {
            throw new IOException("无法构建 Mac 急停请求", e);
        }
    }

    static JSONObject resumeMacControl(RelayStore.HostProfile host) throws IOException {
        return requestJson(host, "POST", "/v1/mac/resume", new JSONObject(), 10000);
    }

    static StreamHandle subscribeEvents(RelayStore.HostProfile host, String sessionId, StreamListener listener) {
        StreamHandle handle = new StreamHandle();
        Thread worker = new Thread(() -> {
            long backoffMs = 2000L;
            while (!handle.isClosed()) {
                List<RouteTarget> targets;
                try {
                    targets = resolveTargets(host, false);
                } catch (RelayException re) {
                    listener.onStreamError(re.getMessage());
                    return;
                }
                boolean reachedAny = false;
                for (RouteTarget target : targets) {
                    if (handle.isClosed()) return;
                    HttpsURLConnection con = null;
                    try {
                        String encoded = URLEncoder.encode(sessionId, StandardCharsets.UTF_8.name());
                        if (ROUTE_TUNNEL.equals(target.kind)) {
                            SessionSnapshot poll = getSession(host, sessionId);
                            if (!handle.isClosed()) listener.onSnapshot(poll);
                            reachedAny = true;
                            backoffMs = poll.isActive() ? 2500L : 10000L;
                            break;
                        }
                        con = openHttpsTarget(target, host.token, "GET", "/v1/sessions/" + encoded + "/events", 10000, 45000);
                        con.setRequestProperty("Accept", "application/x-ndjson");
                        handle.setConnection(con);
                        int code = con.getResponseCode();
                        if (code < 200 || code >= 300) {
                            if (code == 401 || code == 403 || code == 404) {
                                listener.onStreamError(code == 404 ? "原会话不可用，请检查会话列表" : "连接授权已失效，请重新配对");
                                return;
                            }
                            listener.onStreamError("与电脑连接中断，正在重新连接");
                            reachedAny = true;
                            break;
                        } else {
                            reachedAny = true;
                            if (host.id != null) { PREFERRED_ROUTE.put(host.id, target.kind); }
                            backoffMs = 2000L;
                            try (BufferedReader reader = new BufferedReader(
                                    new InputStreamReader(con.getInputStream(), StandardCharsets.UTF_8))) {
                                String line;
                                while (!handle.isClosed() && (line = reader.readLine()) != null) {
                                    String trimmed = line.trim();
                                    if (trimmed.isEmpty()) continue;
                                    try {
                                        JSONObject frame = new JSONObject(trimmed);
                                        if (frame.has("error")) {
                                            break;
                                        }
                                        JSONObject sess = frame.optJSONObject("session");
                                        if (sess != null) listener.onSnapshot(parseSession(sess));
                                    } catch (JSONException ignored) {
                                    }
                                }
                            }
                            if (!handle.isClosed()) listener.onStreamError("与电脑连接中断，正在重新连接");
                            break;
                        }
                    } catch (IOException e) {
                        if (!handle.isClosed() && isFailoverTransportFailure(e)) {
                            continue;
                        }
                        if (!handle.isClosed()) {
                            listener.onStreamError("与电脑连接中断，正在重新连接");
                        }
                        break;
                    } catch (Exception e) {
                        if (!handle.isClosed()) {
                            listener.onStreamError("与电脑连接中断，正在重新连接");
                        }
                        break;
                    } finally {
                        handle.setConnection(null);
                        if (con != null) con.disconnect();
                    }
                }
                if (handle.isClosed()) break;
                if (!reachedAny) {
                    listener.onStreamError("与电脑连接中断，正在重新连接");
                }
                try {
                    Thread.sleep(backoffMs);
                } catch (InterruptedException e) {
                    break;
                }
                backoffMs = Math.min(15000L, backoffMs * 2L);
            }
        }, "kw-relay-stream");
        worker.setDaemon(true);
        handle.attach(worker);
        worker.start();
        return handle;
    }

    /** Opens an authenticated GET to a paired relay host (auto-uses active preferred route with LAN TLS cert pinning). */
    static HttpsURLConnection openAuthorizedGet(RelayStore.HostProfile host, String path,
                                                int connectTimeoutMs, int readTimeoutMs) throws IOException {
        List<RouteTarget> targets = resolveTargets(host, false);
        IOException lastErr = null;
        for (int i = 0; i < targets.size(); i++) {
            RouteTarget target = targets.get(i);
            try {
                if (ROUTE_TUNNEL.equals(target.kind)) continue;
                HttpsURLConnection con = openHttpsTarget(target, host.token, "GET", path, connectTimeoutMs, readTimeoutMs);
                if (i + 1 < targets.size()) {
                    con.connect();
                }
                if (host.id != null) { PREFERRED_ROUTE.put(host.id, target.kind); }
                return con;
            } catch (IOException e) {
                lastErr = e;
                if (!isFailoverTransportFailure(e) || i + 1 >= targets.size()) throw e;
            }
        }
        throw lastErr != null ? lastErr : new IOException("无法连接中继主机");
    }

    private static HttpsURLConnection openHttpsTarget(RouteTarget target, String token, String method, String path,
                                                      int connectTimeoutMs, int readTimeoutMs) throws IOException {
        if (ROUTE_TUNNEL.equals(target.kind)) throw new IOException("云端通道仅支持加密请求");
        return openConnection(target, token, method, path, connectTimeoutMs, readTimeoutMs);
    }

    private static HttpsURLConnection openConnection(RouteTarget target, String token, String method, String path,
                                                     int connectTimeoutMs, int readTimeoutMs) throws IOException {
        URL url = new URL(target.baseUrl + path);
        if (!"https".equalsIgnoreCase(url.getProtocol())) {
            throw new RelayException("仅支持 https:// 中继地址", 0, "INVALID_URL", false);
        }
        HttpsURLConnection con = (HttpsURLConnection) url.openConnection();
        con.setInstanceFollowRedirects(false);
        con.setRequestMethod(method);
        con.setConnectTimeout(connectTimeoutMs);
        con.setReadTimeout(readTimeoutMs);
        con.setRequestProperty("Authorization", "Bearer " + token);
        con.setRequestProperty("Cache-Control", "no-store");
        if (target.usesPinnedTls()) {
            applyPinnedTls(con, target.pinnedCertSha256);
        }
        return con;
    }

    /** Applies strict leaf-certificate SHA-256 pinning for same-Wi-Fi self-signed LAN TLS. */
    private static void applyPinnedTls(HttpsURLConnection con, String expectedSha256) throws IOException {
        final String expected = RelayStore.normalizeSha256(expectedSha256);
        if (expected.isEmpty()) {
            throw new RelayException("无效的局域网证书指纹", 0, "INVALID_CERT_PIN", false);
        }
        try {
            X509TrustManager pinManager = new X509TrustManager() {
                @Override
                public void checkClientTrusted(X509Certificate[] chain, String authType) throws CertificateException {
                    throw new CertificateException("Client certificate auth is not supported");
                }

                @Override
                public void checkServerTrusted(X509Certificate[] chain, String authType) throws CertificateException {
                    if (chain == null || chain.length == 0 || chain[0] == null) {
                        throw new CertificateException("Server did not present an X.509 certificate");
                    }
                    chain[0].checkValidity();
                    String actual = sha256Hex(chain[0].getEncoded());
                    if (!constantTimeEquals(actual, expected)) {
                        throw new CertificateException("Mac LAN TLS 证书指纹不匹配，已拦截连接");
                    }
                }

                @Override
                public X509Certificate[] getAcceptedIssuers() {
                    return new X509Certificate[0];
                }
            };
            SSLContext ssl = SSLContext.getInstance("TLS");
            ssl.init(null, new TrustManager[]{pinManager}, new SecureRandom());
            con.setSSLSocketFactory(ssl.getSocketFactory());
            con.setHostnameVerifier((hostname, session) -> {
                if (session == null) return false;
                try {
                    Certificate[] certs = session.getPeerCertificates();
                    if (certs == null || certs.length == 0 || certs[0] == null) return false;
                    String actual = sha256Hex(certs[0].getEncoded());
                    return constantTimeEquals(actual, expected);
                } catch (Exception e) {
                    return false;
                }
            });
        } catch (GeneralSecurityException e) {
            throw new IOException("无法初始化证书固定 TLS 上下文", e);
        }
    }

    static String sha256Hex(byte[] data) throws CertificateException {
        try {
            MessageDigest md = MessageDigest.getInstance("SHA-256");
            byte[] digest = md.digest(data);
            char[] hex = new char[digest.length * 2];
            final char[] digits = "0123456789abcdef".toCharArray();
            for (int i = 0; i < digest.length; i++) {
                int v = digest[i] & 0xFF;
                hex[i * 2] = digits[v >>> 4];
                hex[i * 2 + 1] = digits[v & 0x0F];
            }
            return new String(hex);
        } catch (Exception e) {
            throw new CertificateException("SHA-256 unavailable", e);
        }
    }

    static boolean constantTimeEquals(String a, String b) {
        if (a == null || b == null || a.length() != b.length()) return false;
        int diff = 0;
        for (int i = 0; i < a.length(); i++) {
            diff |= a.charAt(i) ^ b.charAt(i);
        }
        return diff == 0;
    }

    private static JSONObject requestJson(RelayStore.HostProfile host, String method, String path,
                                          JSONObject body, int readTimeoutMs) throws IOException {
        return requestJson(host, method, path, body, readTimeoutMs, false);
    }

    private static byte[] hexToBytes(String hex) {
        if (hex == null || (hex.length() % 2) != 0) return null;
        byte[] out = new byte[hex.length() / 2];
        for (int i = 0; i < out.length; i++) {
            int hi = Character.digit(hex.charAt(i * 2), 16);
            int lo = Character.digit(hex.charAt(i * 2 + 1), 16);
            if (hi < 0 || lo < 0) return null;
            out[i] = (byte) ((hi << 4) | lo);
        }
        return out;
    }

    private static RelayException unconfirmed() {
        return new RelayException("操作结果待确认，请同步原目标", 0, "ACCEPTANCE_UNKNOWN", true);
    }

    // A gateway timeout can race a successful submission. A POST that reached the
    // transport must never be reissued over another route, including approvals.
    static boolean sentMutation(String method, boolean startedWrite) {
        return startedWrite && !"GET".equalsIgnoreCase(method);
    }

    private static IOException beforeWriteFailure(String method, IOException failure) {
        return "GET".equalsIgnoreCase(method) ? failure :
                new RelayException("未连接到电脑，操作未发送", 0, "NOT_SENT", false);
    }

    static RelayException responseFailure(String method, int status, String message, String code, boolean unknown) {
        if (!"GET".equalsIgnoreCase(method)) {
            boolean rejected = status >= 400 && status < 500 && status != 408 && code.matches("[A-Z][A-Z0-9_]+")
                    && !"TUNNEL_LOCAL_ERROR".equals(code) && !"SUBMISSION_UNKNOWN".equals(code)
                    && !"ACCEPTANCE_UNKNOWN".equals(code);
            boolean unsupported = status == 501 && "UNSUPPORTED_FEATURE".equals(code);
            unknown |= !rejected && !unsupported;
        }
        return new RelayException(message, status, code, unknown);
    }

    private static JSONObject relayResponse(String method, int status, String text) throws RelayException {
        JSONObject parsed = null;
        try {
            if (!text.isEmpty()) parsed = new JSONObject(text);
        } catch (JSONException ignored) { }
        if (status >= 200 && status < 300) {
            if (!"GET".equalsIgnoreCase(method) && (parsed == null || parsed.length() == 0
                    || parsed.optBoolean("acceptanceUnknown"))) throw unconfirmed();
            return parsed != null ? parsed : new JSONObject();
        }
        String message = "请求失败 HTTP " + status;
        throw responseFailure(method, status, parsed == null ? message : parsed.optString("error", message),
                parsed == null ? "" : parsed.optString("code", ""), parsed != null && parsed.optBoolean("acceptanceUnknown"));
    }

    // Opening the output stream can block on DNS, TLS or a proxy. Recheck the
    // grant after that wait, immediately before handing any bytes to either route.
    static void writeBody(OutputStream out, byte[] bytes, BooleanSupplier authorized) throws IOException {
        if (authorized != null && !authorized.getAsBoolean())
            throw new RelayException("归档授权已变更，未发送", 0, "ARCHIVE_REVOKED", false);
        out.write(bytes);
    }

    private static JSONObject executeCloudTunnelJson(RouteTarget target, RelayStore.HostProfile host,
                                                     String method, String path, JSONObject body,
                                                     int readTimeoutMs, BooleanSupplier authorized) throws IOException {
        String keyJson = RealtimeCoreBridge.deriveTunnelKeys(host.token, host.deviceId);
        if (keyJson == null || keyJson.isEmpty()) {
            throw new RelayException("云端加密隧道密钥派生失败", 0, "TUNNEL_KEY_ERROR", false);
        }
        boolean startedWrite = false;
        try {
            JSONObject keys = new JSONObject(keyJson);
            String authKeyHex = keys.optString("authKeyHex", "");
            byte[] e2eeKey = hexToBytes(keys.optString("e2eeKeyHex", ""));
            if (!authKeyHex.matches("[0-9a-fA-F]{64}") || e2eeKey == null || e2eeKey.length != 32) {
                throw new RelayException("云端隧道密钥格式无效", 0, "TUNNEL_KEY_INVALID", false);
            }
            JSONObject headers = new JSONObject()
                    .put("Authorization", "Bearer " + host.token)
                    .put("Content-Type", "application/json; charset=utf-8")
                    .put("Cache-Control", "no-store");
            JSONObject inner = new JSONObject()
                    .put("method", method)
                    .put("path", path)
                    .put("headers", headers);
            if (body != null) {
                byte[] bodyBytes = body.toString().getBytes(StandardCharsets.UTF_8);
                inner.put("bodyBase64", Base64.encodeToString(bodyBytes, Base64.NO_WRAP));
            }
            byte[] plain = inner.toString().getBytes(StandardCharsets.UTF_8);
            byte[] nonce = new byte[12];
            new SecureRandom().nextBytes(nonce);
            Cipher enc = Cipher.getInstance("AES/GCM/NoPadding");
            enc.init(Cipher.ENCRYPT_MODE, new SecretKeySpec(e2eeKey, "AES"), new GCMParameterSpec(128, nonce));
            byte[] cipherPlusTag = enc.doFinal(plain);
            int cipherLen = cipherPlusTag.length - 16;
            byte[] cipherBytes = new byte[cipherLen];
            byte[] tagBytes = new byte[16];
            System.arraycopy(cipherPlusTag, 0, cipherBytes, 0, cipherLen);
            System.arraycopy(cipherPlusTag, cipherLen, tagBytes, 0, 16);

            JSONObject env = new JSONObject()
                    .put("v", 1)
                    .put("nonce", Base64.encodeToString(nonce, Base64.NO_WRAP))
                    .put("ciphertext", Base64.encodeToString(cipherBytes, Base64.NO_WRAP))
                    .put("tag", Base64.encodeToString(tagBytes, Base64.NO_WRAP));

            String devEnc = URLEncoder.encode(host.deviceId, StandardCharsets.UTF_8.name());
            // Only this encrypted RPC uses the tunnel route. Never put host.token in the outer headers.
            HttpsURLConnection con = openConnection(target, authKeyHex, "POST", "/v1/tunnel/rpc/" + devEnc, 8000, readTimeoutMs);
            try {
                byte[] envBytes = env.toString().getBytes(StandardCharsets.UTF_8);
                con.setDoOutput(true);
                con.setRequestProperty("Content-Type", "application/json; charset=utf-8");
                con.setFixedLengthStreamingMode(envBytes.length);
                try (OutputStream out = con.getOutputStream()) {
                    startedWrite = true;
                    writeBody(out, envBytes, authorized);
                }
                int code = con.getResponseCode();
                InputStream stream = (code >= 200 && code < 300) ? con.getInputStream() : con.getErrorStream();
                String text = stream == null ? "" : readBounded(stream, MAX_JSON_BYTES);
                JSONObject respEnv = text.isEmpty() ? null : new JSONObject(text);
                if (code < 200 || code >= 300) {
                    String errMsg = respEnv != null && respEnv.has("error") ? respEnv.optString("error") : ("云端隧道 HTTP " + code);
                    throw responseFailure(method, code, errMsg, respEnv == null ? "" : respEnv.optString("code"), false);
                }
                if (respEnv == null || respEnv.optInt("v") != 1)
                    throw responseFailure(method, 502, "云端隧道响应无效", "TUNNEL_INVALID", false);
                byte[] rNonce = Base64.decode(respEnv.optString("nonce", ""), Base64.DEFAULT);
                byte[] rCipher = Base64.decode(respEnv.optString("ciphertext", ""), Base64.DEFAULT);
                byte[] rTag = Base64.decode(respEnv.optString("tag", ""), Base64.DEFAULT);
                if (rNonce.length != 12 || rTag.length != 16 || rCipher.length == 0)
                    throw responseFailure(method, 502, "云端隧道响应无效", "TUNNEL_INVALID", false);
                byte[] combined = new byte[rCipher.length + rTag.length];
                System.arraycopy(rCipher, 0, combined, 0, rCipher.length);
                System.arraycopy(rTag, 0, combined, rCipher.length, rTag.length);
                Cipher dec = Cipher.getInstance("AES/GCM/NoPadding");
                dec.init(Cipher.DECRYPT_MODE, new SecretKeySpec(e2eeKey, "AES"), new GCMParameterSpec(128, rNonce));
                JSONObject innerResp = new JSONObject(new String(dec.doFinal(combined), StandardCharsets.UTF_8));
                int innerStatus = innerResp.optInt("status", 502);
                String bodyB64 = innerResp.optString("bodyBase64", "");
                String bodyStr = bodyB64.isEmpty() ? "" : new String(Base64.decode(bodyB64, Base64.DEFAULT), StandardCharsets.UTF_8);
                return relayResponse(method, innerStatus, bodyStr);
            } finally {
                con.disconnect();
            }
        } catch (RelayException re) {
            throw re;
        } catch (IOException io) {
            if (sentMutation(method, startedWrite)) throw unconfirmed();
            throw io;
        } catch (Exception e) {
            if (sentMutation(method, startedWrite)) throw unconfirmed();
            throw new IOException("云端加密隧道通信异常", e);
        }
    }

    private static JSONObject requestJson(RelayStore.HostProfile host, String method, String path,
                                          JSONObject body, int readTimeoutMs, boolean preferPrimary) throws IOException {
        return requestJson(host, method, path, body, readTimeoutMs, resolveTargets(host, preferPrimary), null);
    }

    // Probe the same authenticated endpoint we are about to write to. Never
    // fail over a transcript POST to another route without checking it first.
    static void archiveVoice(RelayStore.HostProfile host, JSONArray messages,
                             BooleanSupplier authorized) throws IOException, JSONException {
        String path = "/v1/voice-archive";
        List<RouteTarget> routes = resolveTargets(host, false);
        for (RouteTarget route : routes) {
            if (!authorized.getAsBoolean()) throw new IOException();
            List<RouteTarget> one = Collections.singletonList(route);
            JSONObject probe;
            try { probe = requestJson(host, "GET", path, null, 9000, one, authorized); }
            catch (RelayException e) { throw e; }
            catch (IOException e) {
                if (isFailoverTransportFailure(e) && route != routes.get(routes.size() - 1)) continue;
                throw e;
            }
            if (host.deviceId.isEmpty() || !host.deviceId.equals(probe.optString("deviceId"))
                    || !Boolean.TRUE.equals(probe.opt("voiceArchive")))
                throw new RelayException("请检查电脑中继版本与配对", 409, "ARCHIVE_UNAVAILABLE", false);
            if (messages.length() == 0) return;
            JSONObject body = new JSONObject().put("deviceId", host.deviceId).put("messages", messages);
            if (!authorized.getAsBoolean()) throw new IOException();
            JSONObject receipt = requestJson(host, "POST", path, body, 12000, one, authorized);
            JSONArray ids = receipt.optJSONArray("accepted");
            if (!host.deviceId.equals(receipt.optString("deviceId")) || ids == null
                    || ids.length() != messages.length()) throw new IOException();
            for (int i = 0; i < ids.length(); i++)
                if (!messages.getJSONObject(i).getString("id").equals(ids.getString(i))) throw new IOException();
            return;
        }
        throw new IOException();
    }

    private static JSONObject requestJson(RelayStore.HostProfile host, String method, String path,
                                          JSONObject body, int readTimeoutMs, List<RouteTarget> targets,
                                          BooleanSupplier authorized) throws IOException {
        IOException lastErr = null;
        for (int i = 0; i < targets.size(); i++) {
            RouteTarget target = targets.get(i);
            if (ROUTE_TUNNEL.equals(target.kind)) {
                try {
                    JSONObject res = executeCloudTunnelJson(target, host, method, path, body, readTimeoutMs, authorized);
                    if (host.id != null) { PREFERRED_ROUTE.put(host.id, target.kind); }
                    return res;
                } catch (RelayException re) {
                    throw re;
                } catch (IOException io) {
                    lastErr = io;
                    if (isFailoverTransportFailure(io) && (i + 1) < targets.size()) continue;
                    throw beforeWriteFailure(method, io);
                }
            }
            HttpsURLConnection con = null;
            boolean bodyWritten = false;
            try {
                con = openHttpsTarget(target, host.token, method, path, 6000, readTimeoutMs);
                if (body != null) {
                    byte[] bytes = body.toString().getBytes(StandardCharsets.UTF_8);
                    con.setDoOutput(true);
                    con.setRequestProperty("Content-Type", "application/json; charset=utf-8");
                    con.setFixedLengthStreamingMode(bytes.length);
                    try (OutputStream out = con.getOutputStream()) {
                        bodyWritten = true; // A partial write can also reach the relay.
                        writeBody(out, bytes, authorized);
                    }
                } else bodyWritten = true;
                int code = con.getResponseCode();
                InputStream stream = (code >= 200 && code < 300) ? con.getInputStream() : con.getErrorStream();
                String text = stream == null ? "" : readBounded(stream, MAX_JSON_BYTES);
                JSONObject parsed = relayResponse(method, code, text);
                if (host.id != null) { PREFERRED_ROUTE.put(host.id, target.kind); }
                return parsed;
            } catch (RelayException re) {
                throw re;
            } catch (IOException io) {
                lastErr = io;
                if (sentMutation(method, bodyWritten)) throw unconfirmed();
                if (isFailoverTransportFailure(io) && (i + 1) < targets.size()) {
                    continue;
                }
                throw beforeWriteFailure(method, io);
            } finally {
                if (con != null) con.disconnect();
            }
        }
        throw lastErr != null ? lastErr : new IOException("无法连接中继主机");
    }

    private static String readErrorMessage(HttpsURLConnection con, int code) {
        try {
            InputStream err = con.getErrorStream();
            if (err != null) {
                String raw = readBounded(err, 64 * 1024);
                JSONObject obj = new JSONObject(raw);
                if (obj.has("error")) return obj.optString("error");
            }
        } catch (Exception ignored) {
        }
        return "事件流返回 HTTP " + code;
    }

    private static String readBounded(InputStream in, int limit) throws IOException {
        try (InputStream src = in; ByteArrayOutputStream out = new ByteArrayOutputStream()) {
            byte[] buf = new byte[8192];
            int total = 0;
            for (int n; (n = src.read(buf)) != -1; ) {
                total += n;
                if (total > limit) throw new IOException("响应内容超出大小上限");
                out.write(buf, 0, n);
            }
            return out.toString(StandardCharsets.UTF_8.name());
        }
    }

    static SessionSnapshot parseSession(JSONObject json) {
        if (json == null) {
            return new SessionSnapshot("", "", "", "", "", "", "idle", 0, 0, "", "", "", "",
                    "", "", Collections.emptyList(), Collections.emptyList(), new JSONObject());
        }
        String status = json.optString("status", "idle");
        JSONObject progress = json.optJSONObject("progressSync");
        JSONObject receipt = json.optJSONObject("lastSubmission");
        JSONObject hint = json.optJSONObject("workHint");
        String workAction = hint != null ? hint.optString("action", "") : "";
        String workPose = hint != null ? hint.optString("pose", "") : "";
        String workSummary = hint != null ? hint.optString("summary", "") : "";

        List<PendingApproval> pending = new ArrayList<>();
        JSONArray pendingArr = SessionProgress.isActive(status) || "uncertain".equals(status)
                ? json.optJSONArray("pending") : null;
        if (pendingArr != null) {
            for (int i = 0; i < pendingArr.length(); i++) {
                JSONObject p = pendingArr.optJSONObject(i);
                if (p == null || p.optString("id").isEmpty()) continue;
                List<String> decisions = new ArrayList<>();
                JSONArray decArr = p.optJSONArray("decisions");
                if (decArr != null) {
                    for (int j = 0; j < decArr.length(); j++) decisions.add(decArr.optString(j));
                }
                List<ApprovalQuestion> questions = new ArrayList<>();
                JSONArray qArr = p.optJSONArray("questions");
                if (qArr != null) {
                    for (int qIdx = 0; qIdx < qArr.length(); qIdx++) {
                        JSONObject q = qArr.optJSONObject(qIdx);
                        if (q == null) continue;
                        List<String> opts = new ArrayList<>();
                        JSONArray oArr = q.optJSONArray("options");
                        if (oArr != null) {
                            for (int oIdx = 0; oIdx < oArr.length(); oIdx++) {
                                String opt = oArr.optString(oIdx, "").trim();
                                if (!opt.isEmpty()) opts.add(opt);
                            }
                        }
                        String prompt = q.optString("prompt", q.optString("question", q.optString("header", "")));
                        questions.add(new ApprovalQuestion(
                                q.optString("id", String.valueOf(qIdx)),
                                q.optString("header", ""),
                                prompt,
                                Collections.unmodifiableList(opts)));
                    }
                }
                pending.add(new PendingApproval(
                        p.optString("id"),
                        p.optString("method", ""),
                        p.optString("title", "需要你的审批"),
                        p.optString("detail", ""),
                        Collections.unmodifiableList(decisions),
                        Collections.unmodifiableList(questions)));
            }
        }

        List<ChatMessage> messages = new ArrayList<>();
        JSONArray msgArr = json.optJSONArray("messages");
        if (msgArr != null) {
            for (int i = 0; i < msgArr.length(); i++) {
                JSONObject m = msgArr.optJSONObject(i);
                if (m == null) continue;
                messages.add(new ChatMessage(
                        m.optString("id", String.valueOf(i)),
                        m.optString("role", "assistant"),
                        m.optString("type", ""),
                        m.optString("title", ""),
                        m.optString("text", ""),
                        m.optString("status", ""),
                        m.optString("preview", ""),
                        m.optBoolean("truncated", false), m.optBoolean("final",
                        "completed".equals(json.optString("status")) && (progress == null || "normal".equals(progress.optString("state"))))));
            }
        }

        return new SessionSnapshot(
                json.optString("id", ""),
                json.optString("conversationId", ""),
                json.optString("roleId", ""),
                json.optString("backend", ""),
                json.optString("workspaceId", ""),
                json.optString("workspaceName", ""),
                json.optString("status", "idle"),
                json.optLong("cursor", 0L),
                json.optLong("updatedAt", 0L),
                json.optString("error", ""),
                workAction,
                workPose,
                workSummary,
                progress != null ? progress.optString("state", "") : "",
                receipt != null && (receipt.optString("id").isEmpty()
                        || receipt.optString("id").equals(receipt.optString("requestId")))
                        ? receipt.optString("requestId", "") : "",
                Collections.unmodifiableList(pending),
                Collections.unmodifiableList(messages), json);
    }
}
