package com.keepwork.mobile;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import org.json.JSONException;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileNotFoundException;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.URL;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.util.Arrays;
import java.util.Comparator;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import javax.net.ssl.HttpsURLConnection;

/**
 * Phase 2 single-flight, tiered, multi-source cloud animation cache.
 * - Pinned tier (16 MiB): L1 core 7 poses stay resident and are never evicted by scene LRU.
 * - Scene tier (96 MiB LRU): L2 work animations with per-hash single-flight concurrency.
 * - Multi-source failover: paired mobile-relay (LAN TLS / Tailscale) -> custom CDN -> CDN -> GitHub fallback.
 * - Every file is verified with native Rust SHA-256 (kw_scene_verify) before atomic commit.
 */
final class SceneCache {
    private static final int MAX_SCENE_BYTES = 8 * 1024 * 1024;
    private static final long MAX_PINNED_CACHE = 16L * 1024L * 1024L;
    private static final long MAX_SCENE_CACHE = 96L * 1024L * 1024L;

    static { System.loadLibrary("keepwork_mobile"); }
    static native boolean chatAllowed(String url);
    private static native boolean verify(String path, String hash);

    private static volatile SceneCache SHARED;

    static SceneCache shared(Context context) throws IOException, JSONException {
        SceneCache instance = SHARED;
        if (instance != null) return instance;
        synchronized (SceneCache.class) {
            if (SHARED == null) {
                SHARED = new SceneCache(context.getApplicationContext());
            }
            return SHARED;
        }
    }

    static final class CacheStats {
        final int pinnedCount;
        final long pinnedBytes;
        final int sceneCount;
        final long sceneBytes;
        final String sourceLabel;
        final String manifestVersion;

        CacheStats(int pinnedCount, long pinnedBytes, int sceneCount, long sceneBytes,
                   String sourceLabel, String manifestVersion) {
            this.pinnedCount = pinnedCount;
            this.pinnedBytes = pinnedBytes;
            this.sceneCount = sceneCount;
            this.sceneBytes = sceneBytes;
            this.sourceLabel = sourceLabel;
            this.manifestVersion = manifestVersion;
        }
    }

    interface ProgressListener {
        void onProgress(int completed, int total, String message);
    }

    private final Context appContext;
    private final File pinnedDir;
    private final File scenesDir;
    private final PetManifestStore manifest;
    private final ConcurrentHashMap<String, CompletableFuture<File>> inFlight = new ConcurrentHashMap<>();
    private final ExecutorService prefetchPool = Executors.newFixedThreadPool(2);
    private final Object pruneLock = new Object();

    SceneCache(Context context) throws IOException, JSONException {
        this.appContext = context.getApplicationContext();
        this.pinnedDir = new File(appContext.getCacheDir(), "pet-pinned");
        this.scenesDir = new File(appContext.getCacheDir(), "pet-scenes");
        this.manifest = new PetManifestStore(appContext);
    }

    PetManifestStore manifest() {
        return manifest;
    }

    /** Legacy WebView gallery API: returns verified WebP stream by pinned SHA-256. */
    InputStream open(String hash) throws IOException {
        if (!PetManifestStore.isHexSha256(hash) || !manifest.hasKnownHash(hash)) {
            throw new FileNotFoundException("Unknown scene hash");
        }
        PetManifestStore.AssetDescriptor desc = manifest.resolveByHash(hash);
        if (desc == null) throw new FileNotFoundException("No source for scene");
        File file = fetch(desc);
        return new FileInputStream(file);
    }

    /** Resolves and downloads (or reads from disk cache) an L1 core pose for the role. */
    File fetchPose(String roleId, String poseName) throws IOException {
        PetManifestStore.AssetDescriptor desc = manifest.resolvePose(roleId, poseName);
        if (desc == null) throw new FileNotFoundException("No cloud source configured for pose " + roleId + "/" + poseName);
        return fetch(desc);
    }

    /** Resolves and downloads (or reads from disk cache) an L2 work scene. */
    File fetchScene(String roleId, String actionSlug, String fallbackHash, String label) throws IOException {
        PetManifestStore.AssetDescriptor desc = manifest.resolveScene(roleId, actionSlug, fallbackHash, label);
        if (desc == null) throw new FileNotFoundException("No cloud source for scene " + roleId + "/" + actionSlug);
        return fetch(desc);
    }

    /** Fast local-only disk check without triggering network I/O. */
    File peekCached(PetManifestStore.AssetDescriptor desc) {
        if (desc == null || !PetManifestStore.isHexSha256(desc.expectedSha256)) return null;
        File dir = desc.pinned ? pinnedDir : scenesDir;
        File candidate = new File(dir, desc.expectedSha256 + ".webp");
        if (candidate.isFile() && verify(candidate.getPath(), desc.expectedSha256)) {
            candidate.setLastModified(System.currentTimeMillis());
            return candidate;
        }
        return null;
    }

    /** Single-flight fetch with multi-source failover, native SHA-256 check, and atomic commit. */
    File fetch(PetManifestStore.AssetDescriptor desc) throws IOException {
        if (desc == null || desc.sources.isEmpty()) throw new FileNotFoundException("Missing asset descriptor");

        // Fast path: already verified on disk.
        File cached = peekCached(desc);
        if (cached != null) return cached;

        final String flightKey = PetManifestStore.isHexSha256(desc.expectedSha256)
                ? desc.expectedSha256
                : desc.cacheKey;

        CompletableFuture<File> created = new CompletableFuture<>();
        CompletableFuture<File> existing = inFlight.putIfAbsent(flightKey, created);
        if (existing != null) {
            try {
                return existing.get();
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                throw new IOException("Asset download interrupted", e);
            } catch (ExecutionException e) {
                Throwable cause = e.getCause();
                if (cause instanceof IOException) throw (IOException) cause;
                throw new IOException("Asset download failed", cause);
            }
        }

        try {
            File result = downloadWithFailover(desc);
            created.complete(result);
            return result;
        } catch (IOException e) {
            created.completeExceptionally(e);
            throw e;
        } catch (RuntimeException e) {
            created.completeExceptionally(e);
            throw new IOException(e.getMessage(), e);
        } finally {
            inFlight.remove(flightKey, created);
        }
    }

    private File downloadWithFailover(PetManifestStore.AssetDescriptor desc) throws IOException {
        File targetDir = desc.pinned ? pinnedDir : scenesDir;
        if (!targetDir.isDirectory() && !targetDir.mkdirs()) {
            throw new IOException("Cache directory unavailable");
        }

        IOException lastError = null;
        for (PetManifestStore.CandidateSource src : desc.sources) {
            try {
                return downloadFromCandidate(desc, src, targetDir);
            } catch (IOException e) {
                lastError = e;
            }
        }
        throw lastError != null ? lastError : new IOException("All cloud animation sources failed");
    }

    private File downloadFromCandidate(PetManifestStore.AssetDescriptor desc,
                                       PetManifestStore.CandidateSource src,
                                       File targetDir) throws IOException {
        HttpsURLConnection con = null;
        File temp = File.createTempFile("fetch-", ".tmp", targetDir);
        try {
            if (src.relayHost != null) {
                con = RelayClient.openAuthorizedGet(src.relayHost, src.relayPath, 6000, 18000);
            } else {
                URL url = new URL(src.url);
                if (!"https".equals(url.getProtocol()) || url.getUserInfo() != null) {
                    throw new IOException("Invalid media URL");
                }
                con = (HttpsURLConnection) url.openConnection();
                con.setInstanceFollowRedirects(false);
                con.setConnectTimeout(8000);
                con.setReadTimeout(18000);
            }

            int code = con.getResponseCode();
            if (code != 200) throw new IOException("HTTP " + code + " from " + src.label);

            String expectedHash = desc.expectedSha256;
            if (src.dynamicRelayEndpoint) {
                // Authenticated mobile-relay supplies exact content digest in X-Asset-Sha256.
                String headerHash = con.getHeaderField("X-Asset-Sha256");
                if (!PetManifestStore.isHexSha256(headerHash)) {
                    throw new IOException("Missing or invalid X-Asset-Sha256 header");
                }
                expectedHash = headerHash.toLowerCase(java.util.Locale.ROOT);
            } else if (!PetManifestStore.isHexSha256(expectedHash)) {
                throw new IOException("Missing expected digest");
            }

            // Re-check disk before writing if dynamic endpoint resolved to an already-cached hash.
            File dest = new File(targetDir, expectedHash + ".webp");
            if (dest.isFile() && verify(dest.getPath(), expectedHash)) {
                dest.setLastModified(System.currentTimeMillis());
                manifest.recordResolvedHash(desc.cacheKey, expectedHash);
                return dest;
            }

            try (InputStream in = con.getInputStream(); OutputStream out = new FileOutputStream(temp)) {
                copyBounded(in, out, MAX_SCENE_BYTES);
            }
            if (!verify(temp.getPath(), expectedHash)) {
                throw new IOException("Integrity check failed for " + src.label);
            }
            Files.move(temp.toPath(), dest.toPath(),
                    StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING);
            dest.setLastModified(System.currentTimeMillis());
            manifest.recordResolvedHash(desc.cacheKey, expectedHash);
            prune(targetDir, dest, desc.pinned ? MAX_PINNED_CACHE : MAX_SCENE_CACHE);
            return dest;
        } finally {
            if (con != null) con.disconnect();
            temp.delete();
        }
    }

    /**
     * Background smart prefetch on role selection/startup:
     * 1. Refreshes dynamic manifest (ETag / 304).
     * 2. Immediately fetches L1 core 7 poses (~300 KB total) into pinned tier.
     * 3. On Wi-Fi (or if cellular prefetch is allowed), pre-warms Top-8 hot work scenes.
     */
    void prefetchRole(String roleId) {
        if (roleId == null || roleId.isEmpty()) return;
        prefetchPool.execute(() -> {
            manifest.refreshNow(roleId);
            for (String pose : PetManifestStore.CORE_POSES) {
                try {
                    fetchPose(roleId, pose);
                } catch (Exception ignored) {
                }
            }
            if (!manifest.isWifiOnlyPrefetch() || isOnWifi()) {
                List<String> hot = manifest.hotActionsForRole(roleId);
                int limit = Math.min(hot.size(), 8);
                for (int i = 0; i < limit; i++) {
                    String slug = hot.get(i);
                    try {
                        fetchScene(roleId, slug, "", slug);
                    } catch (Exception ignored) {
                    }
                }
            }
        });
    }

    /** Explicit user-initiated prefetch for current role (7 core poses + hot work scenes) with progress. */
    void prefetchRolePack(String roleId, ProgressListener listener) {
        if (roleId == null || roleId.isEmpty()) return;
        prefetchPool.execute(() -> {
            manifest.refreshNow(roleId);
            List<String> hot = manifest.hotActionsForRole(roleId);
            int total = PetManifestStore.CORE_POSES.length + hot.size();
            int done = 0;
            int ok = 0;
            for (String pose : PetManifestStore.CORE_POSES) {
                try {
                    fetchPose(roleId, pose);
                    ok++;
                } catch (Exception ignored) {
                }
                done++;
                if (listener != null) listener.onProgress(done, total, "基础动作 " + ok + "/" + done);
            }
            for (String slug : hot) {
                try {
                    fetchScene(roleId, slug, "", slug);
                    ok++;
                } catch (Exception ignored) {
                }
                done++;
                if (listener != null) listener.onProgress(done, total, "高频动作 " + ok + "/" + done);
            }
            if (listener != null) {
                listener.onProgress(total, total, ok > 0
                        ? ("已完成预下载 · 可用 " + ok + "/" + total + " 个动画")
                        : "未连接到电脑中继或云端镜像，请检查网络或配置中继");
            }
        });
    }

    void refreshManifestAsync(String focusRole, Runnable onDone) {
        prefetchPool.execute(() -> {
            manifest.refreshNow(focusRole);
            if (onDone != null) onDone.run();
        });
    }

    /** Background single-flight prewarm of a single upcoming scene (errors ignored). */
    void prefetchSceneAsync(String roleId, String actionSlug, String fallbackHash, String label) {
        if (roleId == null || roleId.isEmpty() || actionSlug == null || actionSlug.isEmpty()) return;
        prefetchPool.execute(() -> {
            try {
                fetchScene(roleId, actionSlug, fallbackHash != null ? fallbackHash : "", label != null ? label : actionSlug);
            } catch (Exception ignored) {
            }
        });
    }

    boolean isOnWifi() {
        try {
            ConnectivityManager cm = appContext.getSystemService(ConnectivityManager.class);
            if (cm == null) return false;
            Network active = cm.getActiveNetwork();
            if (active == null) return false;
            NetworkCapabilities caps = cm.getNetworkCapabilities(active);
            return caps != null && (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                    || caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET));
        } catch (RuntimeException e) {
            return false;
        }
    }

    CacheStats stats() {
        long[] p = dirStats(pinnedDir);
        long[] s = dirStats(scenesDir);
        return new CacheStats((int) p[0], p[1], (int) s[0], s[1],
                manifest.activeSourceLabel(), manifest.manifestVersion());
    }

    void clearScenes() {
        synchronized (pruneLock) {
            deleteChildren(scenesDir);
        }
    }

    void clearAll() {
        synchronized (pruneLock) {
            deleteChildren(pinnedDir);
            deleteChildren(scenesDir);
        }
    }

    private static long[] dirStats(File dir) {
        if (!dir.isDirectory()) return new long[]{0, 0};
        File[] files = dir.listFiles();
        if (files == null) return new long[]{0, 0};
        long count = 0;
        long bytes = 0;
        for (File f : files) {
            if (f.isFile() && f.getName().endsWith(".webp")) {
                count++;
                bytes += f.length();
            }
        }
        return new long[]{count, bytes};
    }

    private static void deleteChildren(File dir) {
        if (!dir.isDirectory()) return;
        File[] files = dir.listFiles();
        if (files == null) return;
        for (File f : files) {
            if (f.isFile()) f.delete();
        }
    }

    private void prune(File dir, File newest, long maxBytes) {
        synchronized (pruneLock) {
            File[] files = dir.listFiles();
            if (files == null) return;
            long bytes = 0;
            for (File f : files) {
                if (f.getName().endsWith(".tmp")) f.delete();
                else if (f.isFile()) bytes += f.length();
            }
            if (bytes <= maxBytes) return;
            Arrays.sort(files, Comparator.comparingLong(File::lastModified));
            for (File f : files) {
                if (bytes <= maxBytes) break;
                long size = f.length();
                if (!f.equals(newest) && f.isFile() && f.delete()) bytes -= size;
            }
        }
    }

    private static void copyBounded(InputStream in, OutputStream out, int limit) throws IOException {
        int total = 0;
        byte[] buf = new byte[32768];
        for (int n; (n = in.read(buf)) != -1; ) {
            total += n;
            if (total > limit) throw new IOException("File exceeds size limit");
            out.write(buf, 0, n);
        }
    }
}
