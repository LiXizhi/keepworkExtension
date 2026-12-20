package com.keepwork.mobile;

import android.content.Context;
import android.content.SharedPreferences;
import android.util.Base64;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.security.KeyFactory;
import java.security.PublicKey;
import java.security.Signature;
import java.security.spec.X509EncodedKeySpec;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import javax.net.ssl.HttpsURLConnection;

/**
 * Manages the Phase 2 dynamic cloud animation manifest (manifest.v2.json):
 * - Loads bundled APK baseline metadata (assets/docs/pet-manifest-v2.json + scene-cloud.json).
 * - Refreshes live manifests from authenticated paired mobile-relay (/v1/pet-assets/manifest)
 *   or ECDSA P-256 signed public CDN endpoints with ETag / 304 support.
 * - Resolves multi-source failover download candidates for L1 core poses and L2 work scenes.
 */
final class PetManifestStore {
    private static final String PREFS = "pet-anim-prefs";
    private static final String KEY_WIFI_ONLY_PREFETCH = "wifi-only-prefetch";
    private static final String KEY_CUSTOM_CDN_BASE = "custom-cdn-base";
    private static final String KEY_REMOTE_MANIFEST_URL = "remote-manifest-url";
    private static final String KEY_MANIFEST_PUBKEY = "manifest-pubkey-spki";
    private static final String KEY_ETAG_RELAY = "etag-relay";
    private static final String KEY_ETAG_CDN = "etag-cdn";
    private static final int MAX_MANIFEST_BYTES = 4 * 1024 * 1024;

    static final String[] CORE_POSES = {
            "idle", "listening", "thinking", "speaking", "happy", "sleeping", "error"
    };

    static final class CandidateSource {
        final String url;
        final RelayStore.HostProfile relayHost; // non-null ONLY for paired mobile-relay host
        final String relayPath;
        final boolean dynamicRelayEndpoint; // true for /pose/:role/:pose or /scene/:role/:action
        final String label;

        CandidateSource(String url, String label) {
            this.url = url;
            this.relayHost = null;
            this.relayPath = null;
            this.dynamicRelayEndpoint = false;
            this.label = label;
        }

        CandidateSource(RelayStore.HostProfile relayHost, String relayPath,
                        boolean dynamicRelayEndpoint, String label) {
            this.url = relayHost.baseUrl + relayPath;
            this.relayHost = relayHost;
            this.relayPath = relayPath;
            this.dynamicRelayEndpoint = dynamicRelayEndpoint;
            this.label = label;
        }
    }

    static final class AssetDescriptor {
        final String cacheKey; // e.g. "pose:gpt/idle" or "scene:gpt/coding"
        final String expectedSha256; // 64-hex if known ahead of time, else "" (resolved via X-Asset-Sha256 from authenticated relay)
        final String format; // "webp_anim" or "webp_atlas"
        final boolean pinned; // true for L1 core poses
        final String label;
        final List<CandidateSource> sources;

        AssetDescriptor(String cacheKey, String expectedSha256, String format, boolean pinned,
                        String label, List<CandidateSource> sources) {
            this.cacheKey = cacheKey;
            this.expectedSha256 = expectedSha256 == null ? "" : expectedSha256;
            this.format = format == null || format.isEmpty() ? "webp_anim" : format;
            this.pinned = pinned;
            this.label = label == null ? "" : label;
            this.sources = sources;
        }
    }

    private final Context appContext;
    private final SharedPreferences prefs;
    private final RelayStore relayStore;
    private final File cacheDir;
    private final File cachedRemoteFile;
    private final Map<String, String> legacyUrlsByHash = new LinkedHashMap<>();
    private final Map<String, String> dynamicHashCache = new LinkedHashMap<>();

    private JSONObject baselineManifest;
    private JSONObject remoteManifest;
    private volatile String activeSourceLabel = "内置基线";
    private volatile String manifestVersion = "baseline";

    PetManifestStore(Context context) throws IOException, JSONException {
        this.appContext = context.getApplicationContext();
        this.prefs = appContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        this.relayStore = new RelayStore(appContext);
        this.cacheDir = new File(appContext.getCacheDir(), "pet-manifest");
        this.cachedRemoteFile = new File(cacheDir, "manifest-v2-remote.json");

        // 1. Load legacy hash -> URL map (always required for gallery and legacy fallback).
        try (InputStream in = appContext.getAssets().open("docs/scene-cloud.json")) {
            JSONObject obj = new JSONObject(readText(in, 2 * 1024 * 1024));
            Iterator<String> keys = obj.keys();
            while (keys.hasNext()) {
                String hash = keys.next();
                String url = obj.optString(hash, "");
                if (isHexSha256(hash) && url.startsWith("https://")) {
                    legacyUrlsByHash.put(hash, url);
                }
            }
        }

        // 2. Load bundled v2 baseline manifest if present.
        try (InputStream in = appContext.getAssets().open("docs/pet-manifest-v2.json")) {
            baselineManifest = new JSONObject(readText(in, MAX_MANIFEST_BYTES));
            manifestVersion = baselineManifest.optString("version", "baseline");
        } catch (IOException | JSONException ignored) {
            baselineManifest = new JSONObject();
        }

        // 3. Load last persisted remote/relay manifest if valid.
        if (cachedRemoteFile.isFile()) {
            try (InputStream in = new FileInputStream(cachedRemoteFile)) {
                JSONObject loaded = new JSONObject(readText(in, MAX_MANIFEST_BYTES));
                if (loaded.optInt("schemaVersion", 0) == 2) {
                    remoteManifest = loaded;
                    manifestVersion = loaded.optString("version", manifestVersion);
                    activeSourceLabel = "mobile-relay".equals(loaded.optString("source"))
                            ? "电脑中继加速"
                            : "云端动态清单";
                }
            } catch (Exception ignored) {
                cachedRemoteFile.delete();
            }
        }
    }

    static boolean isHexSha256(String value) {
        return value != null && value.matches("[a-f0-9]{64}");
    }

    boolean isWifiOnlyPrefetch() {
        return prefs.getBoolean(KEY_WIFI_ONLY_PREFETCH, true);
    }

    void setWifiOnlyPrefetch(boolean wifiOnly) {
        prefs.edit().putBoolean(KEY_WIFI_ONLY_PREFETCH, wifiOnly).apply();
    }

    String customCdnBase() {
        return prefs.getString(KEY_CUSTOM_CDN_BASE, "");
    }

    boolean setCustomCdnBase(String raw) {
        if (raw == null || raw.trim().isEmpty()) {
            prefs.edit().remove(KEY_CUSTOM_CDN_BASE).apply();
            return true;
        }
        String normalized = RelayStore.normalizeHttpsUrl(raw);
        if (normalized == null) return false;
        prefs.edit().putString(KEY_CUSTOM_CDN_BASE, normalized).apply();
        return true;
    }

    String remoteManifestUrl() {
        String custom = prefs.getString(KEY_REMOTE_MANIFEST_URL, "");
        return (custom != null && !custom.isEmpty()) ? custom : BuildConfig.PET_MANIFEST_URL;
    }

    boolean setRemoteManifestUrl(String raw) {
        if (raw == null || raw.trim().isEmpty()) {
            prefs.edit().remove(KEY_REMOTE_MANIFEST_URL).apply();
            return true;
        }
        String normalized = RelayStore.normalizeHttpsUrl(raw);
        if (normalized == null) return false;
        prefs.edit().putString(KEY_REMOTE_MANIFEST_URL, normalized).apply();
        return true;
    }

    String activeSourceLabel() {
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host != null) return "电脑中继优先 (" + host.label + ")";
        String custom = customCdnBase();
        if (!custom.isEmpty()) return "自定义镜像 CDN";
        return activeSourceLabel;
    }

    String manifestVersion() {
        return manifestVersion;
    }

    synchronized void recordResolvedHash(String cacheKey, String sha256) {
        if (cacheKey != null && isHexSha256(sha256)) {
            dynamicHashCache.put(cacheKey, sha256);
        }
    }

    synchronized String lastKnownHash(String cacheKey) {
        String h = dynamicHashCache.get(cacheKey);
        return h != null ? h : "";
    }

    synchronized boolean hasKnownHash(String hash) {
        if (!isHexSha256(hash)) return false;
        if (legacyUrlsByHash.containsKey(hash)) return true;
        if (dynamicHashCache.containsValue(hash)) return true;
        if (findHashInManifest(remoteManifest, hash)) return true;
        return findHashInManifest(baselineManifest, hash);
    }

    private static boolean findHashInManifest(JSONObject manifest, String hash) {
        if (manifest == null) return false;
        JSONObject roles = manifest.optJSONObject("roles");
        if (roles != null) {
            Iterator<String> rKeys = roles.keys();
            while (rKeys.hasNext()) {
                JSONObject r = roles.optJSONObject(rKeys.next());
                JSONObject poses = r != null ? r.optJSONObject("poses") : null;
                if (poses == null) continue;
                Iterator<String> pKeys = poses.keys();
                while (pKeys.hasNext()) {
                    JSONObject p = poses.optJSONObject(pKeys.next());
                    if (p != null && hash.equals(p.optString("sha256"))) return true;
                }
            }
        }
        JSONObject scenes = manifest.optJSONObject("scenes");
        if (scenes != null) {
            Iterator<String> sKeys = scenes.keys();
            while (sKeys.hasNext()) {
                JSONObject s = scenes.optJSONObject(sKeys.next());
                if (s != null && (hash.equals(s.optString("sha256")) || hash.equals(s.optString("legacySha256")))) {
                    return true;
                }
            }
        }
        return false;
    }

    /** dsh-pet-inspired contextual animation rotation pools across ~200 AINiangAssets actions. */
    static final class DshRotationPool {
        static final class WeightedCategory {
            final String id;
            final int weight;
            final List<String> actions;

            WeightedCategory(String id, int weight, List<String> actions) {
                this.id = id;
                this.weight = Math.max(1, weight);
                this.actions = actions;
            }
        }

        final List<String> allActions;
        final Map<String, String> actionLabels;
        final List<String> idle;
        final List<String> clicks;
        final List<String> drag;
        final List<WeightedCategory> categories;
        final Map<String, List<String>> workStatus;
        final List<String> whisper;
        final List<String> listening;
        final Map<String, List<String>> keywordPools;
        final int ainiangActionCount;

        DshRotationPool(List<String> allActions, Map<String, String> actionLabels,
                        List<String> idle, List<String> clicks, List<String> drag,
                        List<WeightedCategory> categories, Map<String, List<String>> workStatus,
                        List<String> whisper, List<String> listening,
                        Map<String, List<String>> keywordPools, int ainiangActionCount) {
            this.allActions = allActions;
            this.actionLabels = actionLabels;
            this.idle = idle;
            this.clicks = clicks;
            this.drag = drag;
            this.categories = categories;
            this.workStatus = workStatus;
            this.whisper = whisper;
            this.listening = listening;
            this.keywordPools = keywordPools;
            this.ainiangActionCount = ainiangActionCount;
        }

        String labelFor(String slug) {
            if (slug == null) return "";
            String lbl = actionLabels.get(slug);
            return (lbl != null && !lbl.isEmpty()) ? lbl : slug;
        }

        String pickAmbient(java.util.Random rng, String exclude) {
            // dsh-pet rollKind style: 30% idle pool, 70% weighted category across all ~200 actions.
            if (!idle.isEmpty() && (categories.isEmpty() || rng.nextFloat() < 0.30f)) {
                return pickFrom(idle, rng, exclude);
            }
            if (!categories.isEmpty()) {
                int totalWeight = 0;
                for (WeightedCategory c : categories) totalWeight += c.weight;
                int roll = rng.nextInt(Math.max(1, totalWeight));
                for (WeightedCategory c : categories) {
                    roll -= c.weight;
                    if (roll < 0 && !c.actions.isEmpty()) {
                        return pickFrom(c.actions, rng, exclude);
                    }
                }
            }
            return pickFrom(allActions, rng, exclude);
        }

        String pickClick(java.util.Random rng, String exclude) {
            return pickFrom(!clicks.isEmpty() ? clicks : allActions, rng, exclude);
        }

        String pickDrag(java.util.Random rng, String exclude) {
            return pickFrom(!drag.isEmpty() ? drag : allActions, rng, exclude);
        }

        String pickDialogue(String text, boolean isListening, java.util.Random rng, String exclude) {
            List<String> kw = matchKeywordPool(text);
            if (!kw.isEmpty() && rng.nextFloat() < 0.72f) {
                return pickFrom(kw, rng, exclude);
            }
            List<String> base = isListening ? listening : whisper;
            return pickFrom(!base.isEmpty() ? base : allActions, rng, exclude);
        }

        String pickWorkStatus(String slot, String contextText, java.util.Random rng, String exclude) {
            List<String> kw = matchKeywordPool(contextText);
            if (!kw.isEmpty() && ("working".equals(slot) || "thinking".equals(slot)) && rng.nextFloat() < 0.65f) {
                return pickFrom(kw, rng, exclude);
            }
            List<String> slotPool = workStatus.get(slot);
            if (slotPool != null && !slotPool.isEmpty()) {
                return pickFrom(slotPool, rng, exclude);
            }
            return pickFrom(!kw.isEmpty() ? kw : allActions, rng, exclude);
        }

        List<String> matchKeywordPool(String raw) {
            if (raw == null || raw.trim().isEmpty() || keywordPools.isEmpty()) return Collections.emptyList();
            String s = raw.toLowerCase(java.util.Locale.ROOT);
            String key = null;
            if (containsAny(s, "谢谢", "感谢", "辛苦", "太棒", "赞", "thanks", "thank")) key = "thanks";
            else if (containsAny(s, "抱歉", "对不起", "错了", "sorry", "fail", "error", "报错", "异常")) key = "sorry";
            else if (containsAny(s, "完成", "成功", "搞定", "庆祝", "passed", "success", "done", "生日")) key = "celebrate";
            else if (containsAny(s, "你好", "哈喽", "早安", "晚安", "hello", "hi", "hey")) key = "greet";
            else if (containsAny(s, "调试", "debug", "bug", "排查", "修复", "fix", "crash", "堆栈")) key = "debugging";
            else if (containsAny(s, "测试", "test", "单测", "校验", "verify", "lint", "check")) key = "testing";
            else if (containsAny(s, "搜索", "查", "检索", "分析", "读", "research", "grep", "read", "search")) key = "research";
            else if (containsAny(s, "写", "文档", "总结", "翻译", "文案", "write", "doc", "readme", "markdown")) key = "writing";
            else if (containsAny(s, "设计", "画", "ui", "样式", "图标", "配色", "css", "design", "icon", "svg")) key = "design";
            else if (containsAny(s, "数学", "算", "统计", "表格", "数据", "sql", "math", "chart", "excel")) key = "math";
            else if (containsAny(s, "音乐", "歌", "音频", "视频", "舞", "music", "audio", "video", "dance")) key = "music";
            else if (containsAny(s, "吃", "饭", "茶", "咖啡", "点心", "food", "coffee", "tea", "eat")) key = "food";
            else if (containsAny(s, "运动", "健身", "跑", "拉伸", "跳", "exercise", "run", "stretch")) key = "exercise";
            else if (containsAny(s, "代码", "编程", "开发", "实现", "重构", "构建", "部署", "git", "code", "build", "compile")) key = "coding";
            if (key == null) return Collections.emptyList();
            List<String> matched = keywordPools.get(key);
            return matched != null ? matched : Collections.emptyList();
        }

        private static boolean containsAny(String haystack, String... needles) {
            for (String n : needles) {
                if (haystack.contains(n)) return true;
            }
            return false;
        }

        private static String pickFrom(List<String> pool, java.util.Random rng, String exclude) {
            if (pool == null || pool.isEmpty()) return "";
            if (pool.size() == 1) return pool.get(0);
            int start = rng.nextInt(pool.size());
            for (int i = 0; i < pool.size(); i++) {
                String candidate = pool.get((start + i) % pool.size());
                if (exclude == null || !exclude.equals(candidate)) return candidate;
            }
            return pool.get(start);
        }
    }

    synchronized DshRotationPool dshPoolForRole(String roleId) {
        JSONObject active = activeManifest();
        JSONObject roles = active != null ? active.optJSONObject("roles") : null;
        JSONObject roleObj = roles != null ? roles.optJSONObject(roleId) : null;
        List<String> allActions = jsonStringList(roleObj != null ? roleObj.optJSONArray("allActions") : null);
        if (allActions.isEmpty()) {
            allActions = hotActionsForRole(roleId);
        }
        Map<String, String> labels = new LinkedHashMap<>();
        JSONObject lblObj = roleObj != null ? roleObj.optJSONObject("actionLabels") : null;
        if (lblObj != null) {
            Iterator<String> it = lblObj.keys();
            while (it.hasNext()) {
                String k = it.next();
                String v = lblObj.optString(k, "");
                if (!v.isEmpty()) labels.put(k, v);
            }
        }
        int ainiangCount = roleObj != null ? roleObj.optInt("ainiangActionCount", 0) : 0;
        JSONObject dsh = roleObj != null ? roleObj.optJSONObject("dshConfig") : null;
        List<String> idle = jsonStringList(dsh != null ? dsh.optJSONArray("idle") : null);
        List<String> clicks = jsonStringList(dsh != null ? dsh.optJSONArray("clicks") : null);
        List<String> drag = jsonStringList(dsh != null ? dsh.optJSONArray("drag") : null);

        List<DshRotationPool.WeightedCategory> categories = new ArrayList<>();
        JSONArray catsArr = dsh != null ? dsh.optJSONArray("categories") : null;
        if (catsArr != null) {
            for (int i = 0; i < catsArr.length(); i++) {
                JSONObject c = catsArr.optJSONObject(i);
                if (c == null) continue;
                List<String> acts = jsonStringList(c.optJSONArray("actions"));
                if (!acts.isEmpty()) {
                    categories.add(new DshRotationPool.WeightedCategory(
                            c.optString("id", "cat" + i),
                            c.optInt("weight", 20),
                            acts));
                }
            }
        }
        Map<String, List<String>> workStatus = new LinkedHashMap<>();
        JSONObject events = dsh != null ? dsh.optJSONObject("events") : null;
        JSONObject wsObj = events != null ? events.optJSONObject("workStatus") : null;
        if (wsObj != null) {
            Iterator<String> it = wsObj.keys();
            while (it.hasNext()) {
                String slot = it.next();
                List<String> acts = jsonStringList(wsObj.optJSONArray(slot));
                if (!acts.isEmpty()) workStatus.put(slot, acts);
            }
        }
        List<String> whisper = jsonStringList(events != null ? events.optJSONArray("whisper") : null);
        List<String> listening = jsonStringList(events != null ? events.optJSONArray("listening") : null);

        Map<String, List<String>> keywordPools = new LinkedHashMap<>();
        JSONObject kwObj = dsh != null ? dsh.optJSONObject("keywordPools") : null;
        if (kwObj != null) {
            Iterator<String> it = kwObj.keys();
            while (it.hasNext()) {
                String k = it.next();
                List<String> acts = jsonStringList(kwObj.optJSONArray(k));
                if (!acts.isEmpty()) keywordPools.put(k, acts);
            }
        }

        return new DshRotationPool(
                Collections.unmodifiableList(allActions),
                Collections.unmodifiableMap(labels),
                Collections.unmodifiableList(idle),
                Collections.unmodifiableList(clicks),
                Collections.unmodifiableList(drag),
                Collections.unmodifiableList(categories),
                Collections.unmodifiableMap(workStatus),
                Collections.unmodifiableList(whisper),
                Collections.unmodifiableList(listening),
                Collections.unmodifiableMap(keywordPools),
                ainiangCount);
    }

    private static List<String> jsonStringList(JSONArray arr) {
        if (arr == null || arr.length() == 0) return new ArrayList<>();
        List<String> out = new ArrayList<>(arr.length());
        for (int i = 0; i < arr.length(); i++) {
            String s = arr.optString(i, "").trim();
            if (!s.isEmpty()) out.add(s);
        }
        return out;
    }

    synchronized List<String> hotActionsForRole(String roleId) {
        List<String> out = new ArrayList<>();
        JSONObject active = activeManifest();
        JSONObject roles = active != null ? active.optJSONObject("roles") : null;
        JSONObject roleObj = roles != null ? roles.optJSONObject(roleId) : null;
        JSONArray hot = roleObj != null ? roleObj.optJSONArray("hotActions") : null;
        if (hot != null) {
            for (int i = 0; i < hot.length(); i++) {
                String slug = hot.optString(i, "").trim();
                if (!slug.isEmpty()) out.add(slug);
            }
        }
        if (out.isEmpty()) {
            Collections.addAll(out, "coding", "debugging", "research", "writing", "testing", "review");
        }
        return out;
    }

    synchronized AssetDescriptor resolvePose(String roleId, String poseName) {
        if (roleId == null || roleId.isEmpty() || poseName == null || poseName.isEmpty()) return null;
        String cacheKey = "pose:" + roleId + "/" + poseName;
        JSONObject entry = lookupPose(remoteManifest, roleId, poseName);
        if (entry == null) entry = lookupPose(baselineManifest, roleId, poseName);

        String hash = entry != null ? entry.optString("sha256", "") : "";
        if (!isHexSha256(hash)) hash = lastKnownHash(cacheKey);
        String format = entry != null ? entry.optString("format", "webp_anim") : "webp_anim";

        List<CandidateSource> candidates = new ArrayList<>();
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host != null) {
            if (isHexSha256(hash)) {
                appendRelayCandidates(candidates, host, "/v1/pet-assets/sha256/" + hash, false, "relay");
            }
            appendRelayCandidates(candidates, host, "/v1/pet-assets/pose/" + roleId + "/" + poseName, true, "relay-pose");
        }
        if (isHexSha256(hash)) {
            appendCdnCandidates(candidates, hash);
        }
        if (candidates.isEmpty()) return null;
        return new AssetDescriptor(cacheKey, hash, format, true, poseName, candidates);
    }

    synchronized boolean bundledScene(String roleId, String slug) {
        return lookupScene(baselineManifest, roleId + "/" + slug) != null;
    }

    synchronized AssetDescriptor resolveScene(String roleId, String actionSlug, String fallbackHash, String label) {
        if (roleId == null || roleId.isEmpty() || actionSlug == null || actionSlug.isEmpty()) return null;
        String key = roleId + "/" + actionSlug;
        String cacheKey = "scene:" + key;
        JSONObject remoteEntry = lookupScene(remoteManifest, key);
        JSONObject baseEntry = lookupScene(baselineManifest, key);
        JSONObject entry = remoteEntry != null ? remoteEntry : baseEntry;

        String format = entry != null ? entry.optString("format", "webp_atlas") : "webp_atlas";
        String animHash = (entry != null && "webp_anim".equals(format) && isHexSha256(entry.optString("sha256")))
                ? entry.optString("sha256")
                : "";
        if (animHash.isEmpty()) {
            String remembered = lastKnownHash(cacheKey);
            if (isHexSha256(remembered)) animHash = remembered;
        }
        String legacyHash = "";
        if (entry != null && isHexSha256(entry.optString("legacySha256"))) {
            legacyHash = entry.optString("legacySha256");
        } else if (isHexSha256(fallbackHash)) {
            legacyHash = fallbackHash;
        } else if (entry != null && isHexSha256(entry.optString("sha256"))) {
            legacyHash = entry.optString("sha256");
        }

        List<CandidateSource> candidates = new ArrayList<>();
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host != null) {
            if (!animHash.isEmpty()) {
                appendRelayCandidates(candidates, host, "/v1/pet-assets/sha256/" + animHash, false, "relay-anim");
            }
            appendRelayCandidates(candidates, host, "/v1/pet-assets/scene/" + roleId + "/" + actionSlug, true, "relay-scene");
        }
        if (!animHash.isEmpty()) {
            appendCdnCandidates(candidates, animHash);
        }
        if (!legacyHash.isEmpty()) {
            appendCdnCandidates(candidates, legacyHash);
            String legacyUrl = entry != null ? entry.optString("legacyUrl", "") : "";
            if (legacyUrl.isEmpty()) legacyUrl = legacyUrlsByHash.getOrDefault(legacyHash, "");
            if (legacyUrl.startsWith("https://")) {
                candidates.add(new CandidateSource(legacyUrl, "github"));
            }
        }
        if (candidates.isEmpty()) return null;

        String primaryHash = !animHash.isEmpty() ? animHash : legacyHash;
        String resolvedFormat = !animHash.isEmpty() || host != null ? "webp_anim" : "webp_atlas";
        return new AssetDescriptor(cacheKey, primaryHash, resolvedFormat, false, label, candidates);
    }

    synchronized AssetDescriptor resolveByHash(String hash) {
        if (!isHexSha256(hash)) return null;
        List<CandidateSource> candidates = new ArrayList<>();
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host != null) {
            appendRelayCandidates(candidates, host, "/v1/pet-assets/sha256/" + hash, false, "relay-hash");
        }
        appendCdnCandidates(candidates, hash);
        String legacyUrl = legacyUrlsByHash.get(hash);
        if (legacyUrl != null && legacyUrl.startsWith("https://")) {
            candidates.add(new CandidateSource(legacyUrl, "github"));
        }
        if (candidates.isEmpty()) return null;
        return new AssetDescriptor("hash:" + hash, hash, "webp_atlas", false, hash.substring(0, 8), candidates);
    }

    private static void appendRelayCandidates(List<CandidateSource> out, RelayStore.HostProfile host,
                                              String path, boolean dynamicEndpoint, String label) {
        out.add(new CandidateSource(host, path, dynamicEndpoint, label));
        if (host.hasFallback() && !host.fallbackUrl.equals(host.baseUrl)) {
            RelayStore.HostProfile fallbackHost = new RelayStore.HostProfile(
                    host.id, host.label, host.fallbackUrl, host.token, "", host.deviceId, "");
            out.add(new CandidateSource(fallbackHost, path, dynamicEndpoint, label + "-fallback"));
        }
    }

    private void appendCdnCandidates(List<CandidateSource> out, String hash) {
        String prefix = hash.substring(0, 2) + "/" + hash + ".webp";
        String custom = customCdnBase();
        if (!custom.isEmpty()) {
            out.add(new CandidateSource(joinBase(custom, prefix), "custom-cdn"));
        }
        appendManifestBaseUrls(out, remoteManifest, "baseUrls", prefix, "cdn");
        appendManifestBaseUrls(out, baselineManifest, "baseUrls", prefix, "cdn-base");
        appendManifestBaseUrls(out, remoteManifest, "fallbackBaseUrls", prefix, "cdn-fallback");
        appendManifestBaseUrls(out, baselineManifest, "fallbackBaseUrls", prefix, "cdn-fallback");
    }

    private static void appendManifestBaseUrls(List<CandidateSource> out, JSONObject manifest,
                                               String field, String suffix, String label) {
        if (manifest == null) return;
        JSONArray arr = manifest.optJSONArray(field);
        if (arr == null) return;
        for (int i = 0; i < arr.length(); i++) {
            String base = RelayStore.normalizeHttpsUrl(arr.optString(i, ""));
            if (base != null) {
                String full = joinBase(base, suffix);
                boolean dup = false;
                for (CandidateSource existing : out) {
                    if (existing.url.equals(full)) { dup = true; break; }
                }
                if (!dup) out.add(new CandidateSource(full, label));
            }
        }
    }

    private static String joinBase(String base, String suffix) {
        if (base.endsWith("/")) return base + suffix;
        return base + "/" + suffix;
    }

    private JSONObject activeManifest() {
        return remoteManifest != null ? remoteManifest : baselineManifest;
    }

    private static JSONObject lookupPose(JSONObject manifest, String roleId, String poseName) {
        if (manifest == null) return null;
        JSONObject roles = manifest.optJSONObject("roles");
        JSONObject roleObj = roles != null ? roles.optJSONObject(roleId) : null;
        JSONObject poses = roleObj != null ? roleObj.optJSONObject("poses") : null;
        return poses != null ? poses.optJSONObject(poseName) : null;
    }

    private static JSONObject lookupScene(JSONObject manifest, String key) {
        if (manifest == null) return null;
        JSONObject scenes = manifest.optJSONObject("scenes");
        return scenes != null ? scenes.optJSONObject(key) : null;
    }

    /**
     * Fetches the dynamic manifest from the active paired mobile-relay (preferred)
     * or configured signed CDN manifest URL using ETag / If-None-Match.
     */
    boolean refreshNow(String focusRole) {
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host != null) {
            if (refreshFromRelay(host, focusRole)) return true;
        }
        String cdnUrl = remoteManifestUrl();
        if (!cdnUrl.isEmpty()) {
            return refreshFromSignedCdn(cdnUrl);
        }
        return false;
    }

    private boolean refreshFromRelay(RelayStore.HostProfile host, String focusRole) {
        String path = "/v1/pet-assets/manifest"
                + (focusRole != null && !focusRole.isEmpty() ? ("?role=" + focusRole) : "");
        HttpsURLConnection con = null;
        try {
            con = RelayClient.openAuthorizedGet(host, path, 8000, 20000);
            String etag = prefs.getString(KEY_ETAG_RELAY, "");
            if (!etag.isEmpty()) con.setRequestProperty("If-None-Match", etag);
            int code = con.getResponseCode();
            if (code == 304) {
                return remoteManifest != null;
            }
            if (code != 200) return false;
            String body = readText(con.getInputStream(), MAX_MANIFEST_BYTES);
            JSONObject parsed = new JSONObject(body);
            if (parsed.optInt("schemaVersion", 0) != 2) return false;
            String nextEtag = con.getHeaderField("ETag");
            persistRemoteManifest(parsed, body, "电脑中继加速", KEY_ETAG_RELAY, nextEtag);
            return true;
        } catch (Exception ignored) {
            return false;
        } finally {
            if (con != null) con.disconnect();
        }
    }

    private boolean refreshFromSignedCdn(String manifestUrl) {
        HttpsURLConnection con = null;
        try {
            URL url = new URL(manifestUrl);
            if (!"https".equals(url.getProtocol()) || url.getUserInfo() != null) return false;
            con = (HttpsURLConnection) url.openConnection();
            con.setInstanceFollowRedirects(false);
            con.setConnectTimeout(8000);
            con.setReadTimeout(15000);
            String etag = prefs.getString(KEY_ETAG_CDN, "");
            if (!etag.isEmpty()) con.setRequestProperty("If-None-Match", etag);
            int code = con.getResponseCode();
            if (code == 304) return remoteManifest != null;
            if (code != 200) return false;
            String body = readText(con.getInputStream(), MAX_MANIFEST_BYTES);
            JSONObject envelope = new JSONObject(body);
            String pubKey = prefs.getString(KEY_MANIFEST_PUBKEY, "");
            if (pubKey == null || pubKey.isEmpty()) pubKey = BuildConfig.PET_MANIFEST_PUBKEY_SPKI;
            if (pubKey == null || pubKey.isEmpty()) return false; // Refuse unsigned/unpinned public manifest.
            JSONObject verified = verifySignedEnvelope(envelope, pubKey);
            if (verified == null || verified.optInt("schemaVersion", 0) != 2) return false;
            String nextEtag = con.getHeaderField("ETag");
            persistRemoteManifest(verified, verified.toString(), "云端签名清单", KEY_ETAG_CDN, nextEtag);
            return true;
        } catch (Exception ignored) {
            return false;
        } finally {
            if (con != null) con.disconnect();
        }
    }

    /**
     * Verifies an ECDSA P-256 (SHA256withECDSA) signed manifest envelope using built-in Android crypto.
     * Returns parsed JSON payload on valid signature, or null on any mismatch/error.
     */
    static JSONObject verifySignedEnvelope(JSONObject envelope, String spkiBase64) {
        if (envelope == null || spkiBase64 == null || spkiBase64.trim().isEmpty()) return null;
        if (!"ecdsa-p256-sha256".equals(envelope.optString("signatureAlg"))) return null;
        String payloadJson = envelope.optString("payloadJson", "");
        String sigB64 = envelope.optString("signature", "");
        if (payloadJson.isEmpty() || sigB64.isEmpty()) return null;
        try {
            byte[] keyBytes = Base64.decode(spkiBase64.trim(), Base64.DEFAULT);
            PublicKey pub = KeyFactory.getInstance("EC").generatePublic(new X509EncodedKeySpec(keyBytes));
            Signature sig = Signature.getInstance("SHA256withECDSA");
            sig.initVerify(pub);
            sig.update(payloadJson.getBytes(StandardCharsets.UTF_8));
            if (!sig.verify(Base64.decode(sigB64, Base64.DEFAULT))) return null;
            return new JSONObject(payloadJson);
        } catch (Exception e) {
            return null;
        }
    }

    private synchronized void persistRemoteManifest(JSONObject parsed, String rawJson,
                                                    String sourceLabel, String etagKey, String etag) throws IOException {
        if (!cacheDir.isDirectory() && !cacheDir.mkdirs()) {
            throw new IOException("Manifest cache dir unavailable");
        }
        File tmp = File.createTempFile("manifest-", ".tmp", cacheDir);
        try (FileOutputStream out = new FileOutputStream(tmp)) {
            out.write(rawJson.getBytes(StandardCharsets.UTF_8));
        }
        Files.move(tmp.toPath(), cachedRemoteFile.toPath(),
                StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING);
        remoteManifest = parsed;
        manifestVersion = parsed.optString("version", "v2");
        activeSourceLabel = sourceLabel;
        if (etag != null && !etag.trim().isEmpty()) {
            prefs.edit().putString(etagKey, etag.trim()).apply();
        }
    }

    private static String readText(InputStream in, int limit) throws IOException {
        try (InputStream src = in; ByteArrayOutputStream out = new ByteArrayOutputStream()) {
            byte[] buf = new byte[16384];
            int total = 0;
            for (int n; (n = src.read(buf)) != -1; ) {
                total += n;
                if (total > limit) throw new IOException("Manifest exceeds size limit");
                out.write(buf, 0, n);
            }
            return out.toString(StandardCharsets.UTF_8.name());
        }
    }
}
