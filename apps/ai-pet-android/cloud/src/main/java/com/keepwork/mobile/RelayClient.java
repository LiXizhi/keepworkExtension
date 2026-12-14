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

        SessionSummary(String id, String nativeThreadId, String conversationId, String roleId,
                       String backend, String workspaceId, String workspaceName, String title,
                       String status, long updatedAt, String source, String workSummary) {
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

        BackendInfo(String id, String name, boolean available, boolean protocolSupported, String authState, String error) {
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
        final String tailscaleUrl;
        final String cloudTunnelUrl;

        Handshake(int protocolVersion, String relayVersion, String hostName, boolean daemonOnline,
                  String daemonEngine, String daemonVersion, String daemonError,
                  List<WorkspaceItem> workspaces, Map<String, BackendInfo> backends,
                  Map<String, String> roleDefaultBackends, boolean supportsPetAssets,
                  boolean supportsMacControl, boolean supportsScreenshots, boolean supportsCloudTunnel,
                  boolean supportsAgentAccounts, boolean supportsApprovalPolicies, boolean supportsCharacterVault, boolean supportsProgressSync,
                  String tailscaleUrl, String cloudTunnelUrl) {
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
        final boolean truncated;

        ChatMessage(String id, String role, String type, String title, String text,
                    String status, String preview, boolean truncated) {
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

        SessionSnapshot(String id, String conversationId, String roleId, String backend,
                        String workspaceId, String workspaceName, String status, long cursor,
                        long updatedAt, String error, String workAction, String workPose,
                        String workSummary, String syncState, String lastRequestId,
                        List<PendingApproval> pending, List<ChatMessage> messages) {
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
                parsed.optInt("remainingSeconds", 0),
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
                            b.optString("error", "")));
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
                json.optString("cloudTunnelUrl", ""));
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

    static SessionSnapshot syncSession(RelayStore.HostProfile host, String sessionId, boolean supported) throws IOException {
        if (!supported) return getSession(host, sessionId);
        String encoded = URLEncoder.encode(sessionId, StandardCharsets.UTF_8.name());
        try {
            return parseSession(requestJson(host, "POST", "/v1/sessions/" + encoded + "/sync", new JSONObject(), 45000));
        } catch (RelayException e) {
            // The paired relay can have been downgraded since the last handshake.
            if (e.statusCode == 404 || e.statusCode == 405 || e.statusCode == 501
                    || "UNSUPPORTED_FEATURE".equals(e.code)) return getSession(host, sessionId);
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
                        s.optString("workSummary", "")));
            }
        }
        return Collections.unmodifiableList(out);
    }

    static SessionSnapshot attachSession(RelayStore.HostProfile host, String sessionId,
                                         String nativeThreadId, String backend, String roleId) throws IOException {
        try {
            JSONObject body = new JSONObject();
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

    static SessionSnapshot sendTurn(RelayStore.HostProfile host, String sessionId,
                                    String requestId, String text) throws IOException {
        return sendTurn(host, sessionId, requestId, text, null);
    }

    static SessionSnapshot sendTurn(RelayStore.HostProfile host, String sessionId,
                                    String requestId, String text, String inputMode) throws IOException {
        return sendTurn(host, sessionId, requestId, text, inputMode, null, null);
    }

    static SessionSnapshot sendTurn(RelayStore.HostProfile host, String sessionId,
                                    String requestId, String text, String inputMode,
                                    String accountId, String approvalMode) throws IOException {
        try {
            String encoded = URLEncoder.encode(sessionId, StandardCharsets.UTF_8.name());
            JSONObject body = new JSONObject()
                    .put("requestId", requestId)
                    .put("text", text);
            if ("voice".equals(inputMode) || "text".equals(inputMode)) {
                body.put("inputMode", inputMode);
            }
            if (accountId != null && !accountId.isEmpty() && !"default".equals(accountId)) {
                body.put("accountId", accountId);
            }
            if (approvalMode != null && !approvalMode.isEmpty() && !"default".equals(approvalMode)) {
                body.put("approvalMode", approvalMode);
            }
            JSONObject json = requestJson(host, "POST", "/v1/sessions/" + encoded + "/turns", body, 35000);
            JSONObject sess = json.optJSONObject("session");
            return parseSession(sess != null ? sess : json);
        } catch (JSONException e) {
            throw new IOException("无法构建任务请求", e);
        }
    }

    static String fetchVaultContext(RelayStore.HostProfile host) {
        if (host == null) return "";
        try {
            JSONObject json = requestJson(host, "GET", "/v1/vault/context", null, 5000);
            if (json.optBoolean("found", false)) {
                return json.optString("instructionsSummary", "");
            }
        } catch (Exception ignored) {
        }
        return "";
    }

    static void postVaultReceipt(RelayStore.HostProfile host, String title, String summary, String poseHint) {
        if (host == null || summary == null || summary.trim().isEmpty()) return;
        try {
            JSONObject body = new JSONObject()
                    .put("sourceApp", "android-realtime-voice")
                    .put("title", title == null || title.isEmpty() ? "Android 实时语音动态" : title)
                    .put("summary", summary.trim())
                    .put("poseHint", poseHint == null || poseHint.isEmpty() ? "happy" : poseHint);
            requestJson(host, "POST", "/v1/vault/receipts", body, 6000);
        } catch (Exception ignored) {
        }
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
                            if (host.id != null) PREFERRED_ROUTE.put(host.id, target.kind);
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
                HttpsURLConnection con = openHttpsTarget(target, host.token, "GET", path, connectTimeoutMs, readTimeoutMs);
                if (i + 1 < targets.size()) {
                    con.connect();
                }
                if (host.id != null) PREFERRED_ROUTE.put(host.id, target.kind);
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

    private static JSONObject executeCloudTunnelJson(RouteTarget target, RelayStore.HostProfile host,
                                                     String method, String path, JSONObject body,
                                                     int readTimeoutMs) throws IOException {
        String keyJson = RealtimeCoreBridge.deriveTunnelKeys(host.token, host.deviceId);
        if (keyJson == null || keyJson.isEmpty()) {
            throw new RelayException("云端加密隧道密钥派生失败", 0, "TUNNEL_KEY_ERROR", false);
        }
        try {
            JSONObject keys = new JSONObject(keyJson);
            String authKeyHex = keys.optString("authKeyHex", "");
            byte[] e2eeKey = hexToBytes(keys.optString("e2eeKeyHex", ""));
            if (authKeyHex.isEmpty() || e2eeKey == null || e2eeKey.length != 32) {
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
            HttpsURLConnection con = openHttpsTarget(target, authKeyHex, "POST", "/v1/tunnel/rpc/" + devEnc, 8000, readTimeoutMs);
            try {
                byte[] envBytes = env.toString().getBytes(StandardCharsets.UTF_8);
                con.setDoOutput(true);
                con.setRequestProperty("Content-Type", "application/json; charset=utf-8");
                con.setFixedLengthStreamingMode(envBytes.length);
                try (OutputStream out = con.getOutputStream()) {
                    out.write(envBytes);
                }
                int code = con.getResponseCode();
                InputStream stream = (code >= 200 && code < 300) ? con.getInputStream() : con.getErrorStream();
                String text = stream == null ? "" : readBounded(stream, MAX_JSON_BYTES);
                JSONObject respEnv = text.isEmpty() ? null : new JSONObject(text);
                if (code < 200 || code >= 300) {
                    String errMsg = respEnv != null && respEnv.has("error") ? respEnv.optString("error") : ("云端隧道 HTTP " + code);
                    throw new RelayException(errMsg, code, respEnv != null ? respEnv.optString("code", "TUNNEL_ERROR") : "TUNNEL_ERROR", false);
                }
                if (respEnv == null) throw new RelayException("云端隧道返回空响应", 502, "TUNNEL_EMPTY", false);
                byte[] rNonce = Base64.decode(respEnv.optString("nonce", ""), Base64.DEFAULT);
                byte[] rCipher = Base64.decode(respEnv.optString("ciphertext", ""), Base64.DEFAULT);
                byte[] rTag = Base64.decode(respEnv.optString("tag", ""), Base64.DEFAULT);
                byte[] combined = new byte[rCipher.length + rTag.length];
                System.arraycopy(rCipher, 0, combined, 0, rCipher.length);
                System.arraycopy(rTag, 0, combined, rCipher.length, rTag.length);
                Cipher dec = Cipher.getInstance("AES/GCM/NoPadding");
                dec.init(Cipher.DECRYPT_MODE, new SecretKeySpec(e2eeKey, "AES"), new GCMParameterSpec(128, rNonce));
                JSONObject innerResp = new JSONObject(new String(dec.doFinal(combined), StandardCharsets.UTF_8));
                int innerStatus = innerResp.optInt("status", 502);
                String bodyB64 = innerResp.optString("bodyBase64", "");
                String bodyStr = bodyB64.isEmpty() ? "" : new String(Base64.decode(bodyB64, Base64.DEFAULT), StandardCharsets.UTF_8);
                JSONObject parsed = bodyStr.isEmpty() ? new JSONObject() : new JSONObject(bodyStr);
                if (innerStatus >= 200 && innerStatus < 300) {
                    return parsed;
                }
                throw new RelayException(
                        parsed.optString("error", "请求失败 HTTP " + innerStatus),
                        innerStatus,
                        parsed.optString("code", ""),
                        parsed.optBoolean("acceptanceUnknown", false));
            } finally {
                con.disconnect();
            }
        } catch (RelayException re) {
            throw re;
        } catch (IOException io) {
            throw io;
        } catch (Exception e) {
            throw new IOException("云端加密隧道通信异常：" + e.getMessage(), e);
        }
    }

    private static JSONObject requestJson(RelayStore.HostProfile host, String method, String path,
                                          JSONObject body, int readTimeoutMs, boolean preferPrimary) throws IOException {
        List<RouteTarget> targets = resolveTargets(host, preferPrimary);
        IOException lastErr = null;
        boolean isTurnPost = "POST".equalsIgnoreCase(method) && path.contains("/turns");
        for (int i = 0; i < targets.size(); i++) {
            RouteTarget target = targets.get(i);
            if (ROUTE_TUNNEL.equals(target.kind)) {
                try {
                    JSONObject res = executeCloudTunnelJson(target, host, method, path, body, readTimeoutMs);
                    if (host.id != null) PREFERRED_ROUTE.put(host.id, target.kind);
                    return res;
                } catch (RelayException re) {
                    throw re;
                } catch (IOException io) {
                    lastErr = io;
                    if (isTurnPost) throw new RelayException("任务提交结果待确认", 0, "ACCEPTANCE_UNKNOWN", true);
                    if (isFailoverTransportFailure(io) && (i + 1) < targets.size()) continue;
                    throw io;
                }
            }
            HttpsURLConnection con = openHttpsTarget(target, host.token, method, path, 6000, readTimeoutMs);
            boolean bodyWritten = false;
            try {
                if (body != null) {
                    byte[] bytes = body.toString().getBytes(StandardCharsets.UTF_8);
                    con.setDoOutput(true);
                    con.setRequestProperty("Content-Type", "application/json; charset=utf-8");
                    con.setFixedLengthStreamingMode(bytes.length);
                    try (OutputStream out = con.getOutputStream()) {
                        bodyWritten = true; // A partial write can also reach the relay.
                        out.write(bytes);
                    }
                }
                int code = con.getResponseCode();
                InputStream stream = (code >= 200 && code < 300) ? con.getInputStream() : con.getErrorStream();
                String text = stream == null ? "" : readBounded(stream, MAX_JSON_BYTES);
                JSONObject parsed = null;
                if (!text.isEmpty()) {
                    try {
                        parsed = new JSONObject(text);
                    } catch (JSONException ignored) {
                    }
                }
                if (code >= 200 && code < 300) {
                    if (host.id != null) PREFERRED_ROUTE.put(host.id, target.kind);
                    return parsed != null ? parsed : new JSONObject();
                }
                String errMsg = parsed != null && parsed.has("error")
                        ? parsed.optString("error")
                        : ("请求失败 HTTP " + code);
                String errCode = parsed != null ? parsed.optString("code", "") : "";
                boolean unknown = parsed != null && parsed.optBoolean("acceptanceUnknown", false);
                throw new RelayException(errMsg, code, errCode, unknown);
            } catch (RelayException re) {
                throw re;
            } catch (IOException io) {
                lastErr = io;
                // Never blindly retry a POST /turns once request bytes were flushed to the peer.
                if (isTurnPost && bodyWritten) {
                    throw new RelayException("网络连接中断，任务是否提交未知", 0, "ACCEPTANCE_UNKNOWN", true);
                }
                if (isFailoverTransportFailure(io) && (i + 1) < targets.size()) {
                    continue;
                }
                throw io;
            } finally {
                con.disconnect();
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
                    "", "", Collections.emptyList(), Collections.emptyList());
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
                        m.optBoolean("truncated", false)));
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
                receipt != null ? receipt.optString("requestId", "") : "",
                Collections.unmodifiableList(pending),
                Collections.unmodifiableList(messages));
    }
}
