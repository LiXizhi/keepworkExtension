package com.keepwork.mobile;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import java.io.BufferedReader;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.URL;
import java.net.URLEncoder;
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
import java.util.concurrent.atomic.AtomicBoolean;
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

        Handshake(int protocolVersion, String relayVersion, String hostName, boolean daemonOnline,
                  String daemonEngine, String daemonVersion, String daemonError,
                  List<WorkspaceItem> workspaces, Map<String, BackendInfo> backends,
                  Map<String, String> roleDefaultBackends, boolean supportsPetAssets) {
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
        }

        List<String> availableBackendIds() {
            List<String> out = new ArrayList<>();
            for (BackendInfo info : backends.values()) {
                if (info.available && info.protocolSupported) out.add(info.id);
            }
            return out;
        }
    }

    static final class PendingApproval {
        final String id;
        final String method;
        final String title;
        final String detail;
        final List<String> decisions;
        final boolean hasQuestions;

        PendingApproval(String id, String method, String title, String detail,
                        List<String> decisions, boolean hasQuestions) {
            this.id = id;
            this.method = method;
            this.title = title;
            this.detail = detail;
            this.decisions = decisions;
            this.hasQuestions = hasQuestions;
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

        SessionSnapshot(String id, String conversationId, String roleId, String backend,
                        String workspaceId, String workspaceName, String status, long cursor,
                        long updatedAt, String error, String workAction, String workPose,
                        String workSummary, List<PendingApproval> pending, List<ChatMessage> messages) {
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
        }

        boolean isActive() {
            return "starting".equals(status) || "running".equals(status) || "waiting".equals(status);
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

    static Handshake handshake(RelayStore.HostProfile host) throws IOException {
        JSONObject json = requestJson(host, "GET", "/v1/handshake?probe=executable", null, 15000);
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
                supportsPetAssets);
    }

    static SessionSnapshot createSession(RelayStore.HostProfile host, String conversationId,
                                         String roleId, String backend, String workspaceId,
                                         String mode) throws IOException {
        try {
            JSONObject body = new JSONObject()
                    .put("conversationId", conversationId)
                    .put("roleId", roleId)
                    .put("backend", backend)
                    .put("workspaceId", workspaceId)
                    .put("mode", mode == null || mode.isEmpty() ? "craft" : mode);
            JSONObject json = requestJson(host, "POST", "/v1/sessions", body, 35000);
            return parseSession(json);
        } catch (JSONException e) {
            throw new IOException("无法构建会话请求", e);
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
        try {
            String encoded = URLEncoder.encode(sessionId, StandardCharsets.UTF_8.name());
            JSONObject body = new JSONObject()
                    .put("requestId", requestId)
                    .put("text", text);
            if ("voice".equals(inputMode) || "text".equals(inputMode)) {
                body.put("inputMode", inputMode);
            }
            JSONObject json = requestJson(host, "POST", "/v1/sessions/" + encoded + "/turns", body, 35000);
            JSONObject sess = json.optJSONObject("session");
            return parseSession(sess != null ? sess : json);
        } catch (JSONException e) {
            throw new IOException("无法构建任务请求", e);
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

    static StreamHandle subscribeEvents(RelayStore.HostProfile host, String sessionId, StreamListener listener) {
        StreamHandle handle = new StreamHandle();
        Thread worker = new Thread(() -> {
            long backoffMs = 2000L;
            while (!handle.isClosed()) {
                HttpsURLConnection con = null;
                try {
                    String encoded = URLEncoder.encode(sessionId, StandardCharsets.UTF_8.name());
                    con = openHttps(host, "GET", "/v1/sessions/" + encoded + "/events", 10000, 45000);
                    con.setRequestProperty("Accept", "application/x-ndjson");
                    handle.setConnection(con);
                    int code = con.getResponseCode();
                    if (code < 200 || code >= 300) {
                        String msg = readErrorMessage(con, code);
                        listener.onStreamError(msg);
                        if (code == 401 || code == 403 || code == 404) return;
                    } else {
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
                                        listener.onStreamError(frame.optString("error", "状态流断开"));
                                        break;
                                    }
                                    JSONObject sess = frame.optJSONObject("session");
                                    if (sess != null) listener.onSnapshot(parseSession(sess));
                                } catch (JSONException ignored) {
                                }
                            }
                        }
                    }
                } catch (Exception e) {
                    if (!handle.isClosed()) {
                        listener.onStreamError("连接重连中… (" + (e.getMessage() == null ? "网络中断" : e.getMessage()) + ")");
                    }
                } finally {
                    handle.setConnection(null);
                    if (con != null) con.disconnect();
                }
                if (handle.isClosed()) break;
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

    /** Opens an authenticated GET to a paired relay host (inherits LAN TLS cert pinning automatically). */
    static HttpsURLConnection openAuthorizedGet(RelayStore.HostProfile host, String path,
                                                int connectTimeoutMs, int readTimeoutMs) throws IOException {
        return openHttps(host, "GET", path, connectTimeoutMs, readTimeoutMs);
    }

    private static HttpsURLConnection openHttps(RelayStore.HostProfile host, String method, String path,
                                                int connectTimeoutMs, int readTimeoutMs) throws IOException {
        if (host == null) throw new RelayException("尚未配置远程电脑", 0, "NO_HOST", false);
        String base = RelayStore.normalizeHttpsUrl(host.baseUrl);
        if (base == null) throw new RelayException("仅支持 https:// 中继地址", 0, "INVALID_URL", false);
        URL url = new URL(base + path);
        if (!"https".equalsIgnoreCase(url.getProtocol())) {
            throw new RelayException("仅支持 https:// 中继地址", 0, "INVALID_URL", false);
        }
        HttpsURLConnection con = (HttpsURLConnection) url.openConnection();
        con.setInstanceFollowRedirects(false);
        con.setRequestMethod(method);
        con.setConnectTimeout(connectTimeoutMs);
        con.setReadTimeout(readTimeoutMs);
        con.setRequestProperty("Authorization", "Bearer " + host.token);
        con.setRequestProperty("Cache-Control", "no-store");
        if (host.isPinnedLan()) {
            applyPinnedTls(con, host.certSha256);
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
        HttpsURLConnection con = openHttps(host, method, path, 10000, readTimeoutMs);
        try {
            if (body != null) {
                byte[] bytes = body.toString().getBytes(StandardCharsets.UTF_8);
                con.setDoOutput(true);
                con.setRequestProperty("Content-Type", "application/json; charset=utf-8");
                con.setFixedLengthStreamingMode(bytes.length);
                try (OutputStream out = con.getOutputStream()) {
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
                return parsed != null ? parsed : new JSONObject();
            }
            String errMsg = parsed != null && parsed.has("error")
                    ? parsed.optString("error")
                    : ("请求失败 HTTP " + code);
            String errCode = parsed != null ? parsed.optString("code", "") : "";
            boolean unknown = parsed != null && parsed.optBoolean("acceptanceUnknown", false);
            throw new RelayException(errMsg, code, errCode, unknown);
        } finally {
            con.disconnect();
        }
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
                    Collections.emptyList(), Collections.emptyList());
        }
        JSONObject hint = json.optJSONObject("workHint");
        String workAction = hint != null ? hint.optString("action", "") : "";
        String workPose = hint != null ? hint.optString("pose", "") : "";
        String workSummary = hint != null ? hint.optString("summary", "") : "";

        List<PendingApproval> pending = new ArrayList<>();
        JSONArray pendingArr = json.optJSONArray("pending");
        if (pendingArr != null) {
            for (int i = 0; i < pendingArr.length(); i++) {
                JSONObject p = pendingArr.optJSONObject(i);
                if (p == null || p.optString("id").isEmpty()) continue;
                List<String> decisions = new ArrayList<>();
                JSONArray decArr = p.optJSONArray("decisions");
                if (decArr != null) {
                    for (int j = 0; j < decArr.length(); j++) decisions.add(decArr.optString(j));
                }
                JSONArray qArr = p.optJSONArray("questions");
                pending.add(new PendingApproval(
                        p.optString("id"),
                        p.optString("method", ""),
                        p.optString("title", "需要你的审批"),
                        p.optString("detail", ""),
                        Collections.unmodifiableList(decisions),
                        qArr != null && qArr.length() > 0));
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
                Collections.unmodifiableList(pending),
                Collections.unmodifiableList(messages));
    }
}
