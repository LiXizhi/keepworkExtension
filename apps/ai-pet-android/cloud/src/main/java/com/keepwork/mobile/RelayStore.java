package com.keepwork.mobile;

import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.UUID;
import java.util.function.IntFunction;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/** Persists personal mobile-relay host profiles, routing overrides, and active session keys. */
final class RelayStore {
    private static final String PREFS = "mobile-relay";
    private static final String KEY_HOSTS = "hosts";
    private static final String KEY_ACTIVE_HOST = "active-host";
    private static final String KEY_OVERLAY_X = "overlay-x";
    private static final String KEY_OVERLAY_Y = "overlay-y";
    private static final String KEY_OVERLAY_HAS_POS = "overlay-has-pos";
    private static final String KEY_VOICE_CONTINUOUS = "voice-continuous";
    private static final String KEY_VOICE_AUTO_SEND = "voice-auto-send";
    private static final String KEY_VOICE_SPEAK_REPLY = "voice-speak-reply";
    private static final String KEY_KEEPWORK_TOKEN = "keepwork-auth-token";

    static final class HostProfile {
        final String id;
        final String label;
        final String baseUrl;
        final String token;
        final String certSha256;
        final String deviceId;
        final String fallbackUrl;
        final String tunnelUrl;

        HostProfile(String id, String label, String baseUrl, String token) {
            this(id, label, baseUrl, token, "", "", "", "");
        }

        HostProfile(String id, String label, String baseUrl, String token,
                    String certSha256, String deviceId, String fallbackUrl) {
            this(id, label, baseUrl, token, certSha256, deviceId, fallbackUrl, "");
        }

        HostProfile(String id, String label, String baseUrl, String token,
                    String certSha256, String deviceId, String fallbackUrl, String tunnelUrl) {
            this.id = id;
            this.label = label;
            this.baseUrl = baseUrl;
            this.token = token;
            this.certSha256 = normalizeSha256(certSha256);
            this.deviceId = deviceId == null ? "" : deviceId.trim();
            String cleanFallback = normalizeHttpsUrl(fallbackUrl);
            this.fallbackUrl = cleanFallback == null ? "" : cleanFallback;
            String cleanTunnel = normalizeHttpsUrl(tunnelUrl);
            this.tunnelUrl = cleanTunnel == null ? "" : cleanTunnel;
        }

        boolean isPinnedLan() {
            return certSha256 != null && certSha256.length() == 64;
        }

        boolean hasFallback() {
            return fallbackUrl != null && !fallbackUrl.isEmpty();
        }

        boolean hasTunnel() {
            return tunnelUrl != null && !tunnelUrl.isEmpty();
        }

        String shortPin() {
            if (!isPinnedLan()) return "";
            return certSha256.substring(0, 8) + "…" + certSha256.substring(certSha256.length() - 6);
        }

        String maskedToken() {
            if (token == null || token.length() <= 6) return "••••";
            return "••••" + token.substring(token.length() - 4);
        }

        JSONObject toJson() throws JSONException {
            JSONObject obj = new JSONObject()
                    .put("id", id)
                    .put("label", label)
                    .put("baseUrl", baseUrl)
                    .put("token", TokenCipher.encrypt(token));
            if (!certSha256.isEmpty()) obj.put("certSha256", certSha256);
            if (!deviceId.isEmpty()) obj.put("deviceId", deviceId);
            if (!fallbackUrl.isEmpty()) obj.put("fallbackUrl", fallbackUrl);
            if (!tunnelUrl.isEmpty()) obj.put("tunnelUrl", tunnelUrl);
            return obj;
        }

        static HostProfile fromJson(JSONObject obj) {
            if (obj == null) return null;
            String id = obj.optString("id", "").trim();
            String label = obj.optString("label", "").trim();
            String url = normalizeHttpsUrl(obj.optString("baseUrl", ""));
            if (id.isEmpty() || url == null) return null;
            String token = TokenCipher.decrypt(obj.optString("token", "")).trim();
            if (token.isEmpty()) return null;
            String certPin = normalizeSha256(obj.optString("certSha256", ""));
            String devId = obj.optString("deviceId", "").trim();
            String fallback = obj.optString("fallbackUrl", "").trim();
            String tunnel = obj.optString("tunnelUrl", "").trim();
            return new HostProfile(id, label.isEmpty() ? url : label, url, token, certPin, devId, fallback, tunnel);
        }
    }

    /** Zero-dependency AndroidKeyStore AES-256-GCM wrapper for relay pairing tokens. */
    static final class TokenCipher {
        private static final String PREFIX = "enc:v1:";
        private static final String ALIAS = "baifan_relay_token_aes_v1";
        private static final String ANDROID_KEYSTORE = "AndroidKeyStore";
        private static final String TRANSFORMATION = "AES/GCM/NoPadding";

        private static synchronized SecretKey getOrCreateKey() throws Exception {
            KeyStore ks = KeyStore.getInstance(ANDROID_KEYSTORE);
            ks.load(null);
            if (ks.containsAlias(ALIAS)) {
                KeyStore.Entry entry = ks.getEntry(ALIAS, null);
                if (entry instanceof KeyStore.SecretKeyEntry) {
                    return ((KeyStore.SecretKeyEntry) entry).getSecretKey();
                }
            }
            KeyGenerator gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE);
            KeyGenParameterSpec spec = new KeyGenParameterSpec.Builder(
                    ALIAS,
                    KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build();
            gen.init(spec);
            return gen.generateKey();
        }

        static String encrypt(String plain) {
            if (plain == null || plain.isEmpty()) return "";
            if (plain.startsWith(PREFIX)) return plain;
            try {
                Cipher cipher = Cipher.getInstance(TRANSFORMATION);
                cipher.init(Cipher.ENCRYPT_MODE, getOrCreateKey());
                byte[] iv = cipher.getIV();
                byte[] encrypted = cipher.doFinal(plain.getBytes(StandardCharsets.UTF_8));
                return PREFIX
                        + Base64.encodeToString(iv, Base64.NO_WRAP)
                        + ":"
                        + Base64.encodeToString(encrypted, Base64.NO_WRAP);
            } catch (Exception ignored) {
                // Fail-soft only if KeyStore is unavailable in headless test environments.
                return plain;
            }
        }

        static String decrypt(String stored) {
            if (stored == null || stored.isEmpty()) return "";
            if (!stored.startsWith(PREFIX)) return stored;
            try {
                String body = stored.substring(PREFIX.length());
                int sep = body.indexOf(':');
                if (sep <= 0) return "";
                byte[] iv = Base64.decode(body.substring(0, sep), Base64.NO_WRAP);
                byte[] encrypted = Base64.decode(body.substring(sep + 1), Base64.NO_WRAP);
                Cipher cipher = Cipher.getInstance(TRANSFORMATION);
                cipher.init(Cipher.DECRYPT_MODE, getOrCreateKey(), new GCMParameterSpec(128, iv));
                byte[] plain = cipher.doFinal(encrypted);
                return new String(plain, StandardCharsets.UTF_8);
            } catch (Exception ignored) {
                return "";
            }
        }
    }

    static final class SessionBinding {
        final String conversationId;
        final String sessionId;

        SessionBinding(String conversationId, String sessionId) {
            this.conversationId = conversationId;
            this.sessionId = sessionId;
        }
    }

    private final SharedPreferences prefs;

    RelayStore(Context context) {
        prefs = context.getApplicationContext().getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    /** Enforces strict HTTPS with no embedded credentials; keeps usesCleartextTraffic=false intact. */
    static String normalizeHttpsUrl(String raw) {
        if (raw == null) return null;
        String trimmed = raw.trim();
        while (trimmed.endsWith("/")) trimmed = trimmed.substring(0, trimmed.length() - 1);
        if (trimmed.isEmpty()) return null;
        try {
            URI uri = URI.create(trimmed);
            if (!"https".equalsIgnoreCase(uri.getScheme())) return null;
            if (uri.getHost() == null || uri.getHost().isEmpty()) return null;
            if (uri.getUserInfo() != null) return null;
            return trimmed;
        } catch (IllegalArgumentException e) {
            return null;
        }
    }

    /** Normalizes a 64-char hex SHA-256 certificate fingerprint; returns empty string if invalid. */
    static String normalizeSha256(String raw) {
        if (raw == null) return "";
        String cleaned = raw.replace(":", "").replace(" ", "").trim().toLowerCase(java.util.Locale.US);
        if (cleaned.length() != 64) return "";
        for (int i = 0; i < cleaned.length(); i++) {
            char c = cleaned.charAt(i);
            boolean hex = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f');
            if (!hex) return "";
        }
        return cleaned;
    }

    static String defaultBackendForRole(String roleId) {
        if (roleId == null) return "codex";
        switch (roleId) {
            case "gpt": return "codex";
            case "gemini": return "gemini";
            case "claude": return "claude";
            case "deepseek": return "deepseek";
            case "qwen": return "qwen";
            case "kimi": return "kimi";
            default: return "";
        }
    }

    static String backendDisplayName(String backendId) {
        if (backendId == null || backendId.isEmpty()) return "未选择";
        switch (backendId) {
            case "codex": return "Codex";
            case "gemini": return "Antigravity";
            case "claude": return "Claude Code";
            case "deepseek": return "DeepSeek";
            case "qwen": return "Qwen Code";
            case "kimi": return "Kimi CLI";
            case "cursor": return "Cursor";
            case "opencode": return "OpenCode";
            case "trae": return "Trae";
            case "copilot": return "Copilot";
            case "workbuddy": return "WorkBuddy";
            case "codebuddy": return "CodeBuddy";
            default: return backendId;
        }
    }

    void saveKeepworkToken(String token) {
        String clean = token == null ? "" : token.trim();
        if ((!clean.isEmpty() && clean.length() < 16) || clean.equals(keepworkToken())) return;
        if (clean.isEmpty()) prefs.edit().remove(KEY_KEEPWORK_TOKEN).apply();
        else prefs.edit().putString(KEY_KEEPWORK_TOKEN, TokenCipher.encrypt(clean)).apply();
        CompanionSession.configurationChanged();
    }

    boolean hasSavedLogin() {
        return prefs.contains(KEY_KEEPWORK_TOKEN);
    }

    String keepworkToken() {
        String stored = prefs.getString(KEY_KEEPWORK_TOKEN, "");
        if (stored == null || stored.isEmpty()) return "";
        return TokenCipher.decrypt(stored).trim();
    }

    List<HostProfile> hosts() {
        String raw = prefs.getString(KEY_HOSTS, "[]");
        List<HostProfile> list = new ArrayList<>();
        try {
            JSONArray array = new JSONArray(raw);
            for (int i = 0; i < array.length(); i++) {
                HostProfile profile = HostProfile.fromJson(array.optJSONObject(i));
                if (profile != null) list.add(profile);
            }
        } catch (JSONException ignored) {
        }
        return Collections.unmodifiableList(list);
    }

    HostProfile activeHost() {
        try {
            String raw = prefs.getString(KEY_HOSTS, "[]");
            if (raw == null || raw.isEmpty()) return null;
            JSONArray rows = new JSONArray(raw);
            String activeId = prefs.getString(KEY_ACTIVE_HOST, "");
            return selectHost(rows.length(), activeId, i -> {
                JSONObject row = rows.optJSONObject(i);
                return row == null ? null : row.optString("id", "");
            }, i -> HostProfile.fromJson(rows.optJSONObject(i)));
        } catch (JSONException | ClassCastException malformed) {
            return null;
        }
    }

    // Read IDs before touching AndroidKeyStore. Exhaust matching rows in order,
    // then consider other rows for the first valid fallback. Never retry a bad token.
    static HostProfile selectHost(int count, String activeId, IntFunction<String> idAt,
                                  IntFunction<HostProfile> decode) {
        for (int pass = 0; pass < 2; pass++) {
            boolean selectedOnly = pass == 0;
            if (selectedOnly && (activeId == null || activeId.isEmpty())) continue;
            for (int i = 0; i < count; i++) {
                String id = idAt.apply(i);
                if (id == null) continue;
                id = id.trim();
                if (id.isEmpty() || id.equals(activeId) != selectedOnly) continue;
                HostProfile profile = decode.apply(i);
                if (profile != null) return profile;
            }
        }
        return null;
    }

    HostProfile saveHost(String existingId, String label, String baseUrl, String token) {
        String normalized = normalizeHttpsUrl(baseUrl);
        if (normalized == null) throw new IllegalArgumentException("请输入合法的 https:// 地址");
        String preservedPin = "";
        String preservedDeviceId = "";
        String preservedFallback = "";
        String preservedTunnel = "";
        if (existingId != null && !existingId.trim().isEmpty()) {
            for (HostProfile h : hosts()) {
                if (h.id.equals(existingId.trim())) {
                    if (h.baseUrl.equals(normalized)) {
                        preservedPin = h.certSha256;
                        preservedDeviceId = h.deviceId;
                        preservedFallback = h.fallbackUrl;
                        preservedTunnel = h.tunnelUrl;
                    }
                    break;
                }
            }
        }
        return saveHostWithPin(existingId, label, normalized, token, preservedPin, preservedDeviceId, preservedFallback, preservedTunnel);
    }

    HostProfile saveHostWithPin(String existingId, String label, String baseUrl, String token,
                                String certSha256, String deviceId, String fallbackUrl) {
        return saveHostWithPin(existingId, label, baseUrl, token, certSha256, deviceId, fallbackUrl, "");
    }

    HostProfile saveHostWithPin(String existingId, String label, String baseUrl, String token,
                                String certSha256, String deviceId, String fallbackUrl, String tunnelUrl) {
        String normalized = normalizeHttpsUrl(baseUrl);
        if (normalized == null) throw new IllegalArgumentException("请输入合法的 https:// 地址");
        String cleanToken = token == null ? "" : token.trim();
        if (cleanToken.length() < 24) throw new IllegalArgumentException("配对 Token 长度至少 24 位");
        String cleanLabel = (label == null || label.trim().isEmpty())
                ? URI.create(normalized).getHost()
                : label.trim();
        String id = (existingId == null || existingId.trim().isEmpty())
                ? "host-" + UUID.randomUUID().toString().substring(0, 8)
                : existingId.trim();

        List<HostProfile> current = new ArrayList<>(hosts());
        HostProfile updated = new HostProfile(id, cleanLabel, normalized, cleanToken,
                certSha256, deviceId, fallbackUrl, tunnelUrl);
        boolean replaced = false;
        for (int i = 0; i < current.size(); i++) {
            if (current.get(i).id.equals(id)) {
                current.set(i, updated);
                replaced = true;
                break;
            }
        }
        if (!replaced) current.add(updated);
        persistHosts(current, id);
        return updated;
    }

    HostProfile updateHostEndpoints(String hostId, String fallbackUrl, String tunnelUrl) {
        if (hostId == null || hostId.isEmpty()) return null;
        List<HostProfile> current = new ArrayList<>(hosts());
        for (int i = 0; i < current.size(); i++) {
            HostProfile h = current.get(i);
            if (!h.id.equals(hostId)) continue;
            String nextFb = normalizeHttpsUrl(fallbackUrl);
            String nextTunnel = normalizeHttpsUrl(tunnelUrl);
            String finalFb = nextFb != null ? nextFb : h.fallbackUrl;
            String finalTunnel = nextTunnel != null ? nextTunnel : h.tunnelUrl;
            if (finalFb.equals(h.fallbackUrl) && finalTunnel.equals(h.tunnelUrl)) return h;
            HostProfile updated = new HostProfile(h.id, h.label, h.baseUrl, h.token,
                    h.certSha256, h.deviceId, finalFb, finalTunnel);
            current.set(i, updated);
            persistHosts(current, prefs.getString(KEY_ACTIVE_HOST, h.id));
            return updated;
        }
        return null;
    }

    HostProfile findByDeviceId(String deviceId) {
        if (deviceId == null || deviceId.trim().isEmpty()) return null;
        String target = deviceId.trim();
        for (HostProfile profile : hosts()) {
            if (target.equals(profile.deviceId)) return profile;
        }
        return null;
    }

    /** Saves a LAN-paired Mac, deduplicating by deviceId + pinned certificate when re-pairing. */
    HostProfile savePairedHost(String label, String baseUrl, String token,
                               String certSha256, String deviceId, String fallbackUrl) {
        String cleanPin = normalizeSha256(certSha256);
        if (cleanPin.isEmpty()) throw new IllegalArgumentException("缺少有效的局域网证书指纹");
        String existingId = null;
        if (deviceId != null && !deviceId.trim().isEmpty()) {
            HostProfile found = findByDeviceId(deviceId);
            if (found != null) existingId = found.id;
        }
        return saveHostWithPin(existingId, label, baseUrl, token, cleanPin, deviceId, fallbackUrl);
    }

    /** Refreshes a paired Mac's DHCP LAN IP only when both deviceId and pinned certSha256 match. */
    HostProfile updateLanUrlForDevice(String deviceId, String newLanUrl, String certSha256) {
        String cleanPin = normalizeSha256(certSha256);
        String normalized = normalizeHttpsUrl(newLanUrl);
        if (deviceId == null || deviceId.trim().isEmpty() || cleanPin.isEmpty() || normalized == null) {
            return null;
        }
        List<HostProfile> current = new ArrayList<>(hosts());
        for (int i = 0; i < current.size(); i++) {
            HostProfile existing = current.get(i);
            if (deviceId.trim().equals(existing.deviceId) && cleanPin.equals(existing.certSha256)) {
                if (normalized.equals(existing.baseUrl)) return existing;
                HostProfile refreshed = new HostProfile(
                        existing.id, existing.label, normalized, existing.token,
                        existing.certSha256, existing.deviceId, existing.fallbackUrl);
                current.set(i, refreshed);
                String activeId = prefs.getString(KEY_ACTIVE_HOST, "");
                persistHosts(current, activeId.isEmpty() ? refreshed.id : activeId);
                return refreshed;
            }
        }
        return null;
    }

    void removeHost(String hostId) {
        List<HostProfile> current = new ArrayList<>();
        for (HostProfile profile : hosts()) {
            if (!profile.id.equals(hostId)) current.add(profile);
        }
        String nextActive = current.isEmpty() ? "" : current.get(0).id;
        persistHosts(current, nextActive);
    }

    void setActiveHost(String hostId) {
        prefs.edit().putString(KEY_ACTIVE_HOST, hostId == null ? "" : hostId).apply();
    }

    private void persistHosts(List<HostProfile> list, String activeId) {
        JSONArray array = new JSONArray();
        for (HostProfile profile : list) {
            try {
                array.put(profile.toJson());
            } catch (JSONException ignored) {
            }
        }
        prefs.edit()
                .putString(KEY_HOSTS, array.toString())
                .putString(KEY_ACTIVE_HOST, activeId == null ? "" : activeId)
                .apply();
    }

    String workspaceId(String hostId) {
        return prefs.getString("ws:" + hostId, "");
    }

    void setWorkspaceId(String hostId, String workspaceId) {
        if (hostId == null || hostId.isEmpty()) return;
        prefs.edit().putString("ws:" + hostId, workspaceId == null ? "" : workspaceId).apply();
    }

    String backendOverride(String hostId, String roleId) {
        return prefs.getString("be:" + hostId + ":" + roleId, "");
    }

    void setBackendOverride(String hostId, String roleId, String backend) {
        if (hostId == null || hostId.isEmpty() || roleId == null || roleId.isEmpty()) return;
        String key = "be:" + hostId + ":" + roleId;
        if (backend == null || backend.isEmpty()) prefs.edit().remove(key).apply();
        else prefs.edit().putString(key, backend).apply();
    }

    private static String sessionKey(String hostId, String roleId, String backend, String workspaceId) {
        return "sess:" + hostId + ":" + roleId + ":" + backend + ":" + workspaceId;
    }

    SessionBinding sessionBinding(String hostId, String roleId, String backend, String workspaceId) {
        String key = sessionKey(hostId, roleId, backend, workspaceId);
        String raw = prefs.getString(key, "");
        if (!raw.isEmpty()) {
            try {
                JSONObject obj = new JSONObject(raw);
                String conv = obj.optString("conversationId", "");
                String sess = obj.optString("sessionId", "");
                if (!conv.isEmpty()) return new SessionBinding(conv, sess);
            } catch (JSONException ignored) {
            }
        }
        String freshConv = newConversationId(roleId);
        saveSessionBinding(hostId, roleId, backend, workspaceId, freshConv, "");
        return new SessionBinding(freshConv, "");
    }

    void saveSessionBinding(String hostId, String roleId, String backend, String workspaceId,
                            String conversationId, String sessionId) {
        try {
            JSONObject obj = new JSONObject()
                    .put("conversationId", conversationId == null ? "" : conversationId)
                    .put("sessionId", sessionId == null ? "" : sessionId);
            prefs.edit().putString(sessionKey(hostId, roleId, backend, workspaceId), obj.toString()).apply();
        } catch (JSONException ignored) {
        }
    }

    SessionBinding resetSession(String hostId, String roleId, String backend, String workspaceId) {
        String fresh = newConversationId(roleId);
        saveSessionBinding(hostId, roleId, backend, workspaceId, fresh, "");
        return new SessionBinding(fresh, "");
    }

    static String newConversationId(String roleId) {
        String cleanRole = (roleId == null || roleId.isEmpty()) ? "pet" : roleId.replaceAll("[^a-zA-Z0-9]", "");
        return "mobile-" + cleanRole + "-" + UUID.randomUUID().toString().replace("-", "").substring(0, 12);
    }

    boolean hasSavedOverlayPosition() {
        return prefs.getBoolean(KEY_OVERLAY_HAS_POS, false);
    }

    int overlayX(int fallback) {
        return prefs.getInt(KEY_OVERLAY_X, fallback);
    }

    int overlayY(int fallback) {
        return prefs.getInt(KEY_OVERLAY_Y, fallback);
    }

    void saveOverlayPosition(int x, int y) {
        prefs.edit()
                .putBoolean(KEY_OVERLAY_HAS_POS, true)
                .putInt(KEY_OVERLAY_X, x)
                .putInt(KEY_OVERLAY_Y, y)
                .apply();
    }

    boolean voiceContinuous() {
        return prefs.getBoolean(KEY_VOICE_CONTINUOUS, true);
    }

    void setVoiceContinuous(boolean enabled) {
        prefs.edit().putBoolean(KEY_VOICE_CONTINUOUS, enabled).apply();
    }

    boolean voiceAutoSend() {
        return prefs.getBoolean(KEY_VOICE_AUTO_SEND, false);
    }

    void setVoiceAutoSend(boolean enabled) {
        prefs.edit().putBoolean(KEY_VOICE_AUTO_SEND, enabled).apply();
    }

    boolean voiceSpeakReply() {
        return prefs.getBoolean(KEY_VOICE_SPEAK_REPLY, false);
    }

    void setVoiceSpeakReply(boolean enabled) {
        prefs.edit().putBoolean(KEY_VOICE_SPEAK_REPLY, enabled).apply();
    }
}
