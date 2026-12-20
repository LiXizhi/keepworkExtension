package com.keepwork.mobile;

import android.content.ComponentName;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import org.json.JSONArray;
import org.json.JSONObject;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.time.Instant;
import java.time.OffsetDateTime;
import java.util.EnumSet;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import javax.net.ssl.HttpsURLConnection;

/**
 * Manages bundled 大肥鱼 multi-expression app launcher icons via Android <activity-alias>.
 * Supports:
 * - Manual switching among bundled expression presets.
 * - Automatic periodic switching driven by official website remote JSON config (ETag/304 + schedule),
 *   deferred until backgrounding (onStop) so OEM launchers do not interrupt active user interaction.
 * - Forward-compatible handling: unknown preset IDs from newer remote configs are safely ignored.
 */
final class AppIconManager {
    static final String DEFAULT_REMOTE_CONFIG_URL = BuildConfig.APP_ICON_CONFIG_URL;
    private static final String PREFS = "baifan-app-icon";
    private static final String KEY_AUTO = "auto-sync";
    private static final String KEY_MANUAL_ID = "manual-id";
    private static final String KEY_PENDING_ID = "pending-id";
    private static final String KEY_REMOTE_URL = "remote-url";
    private static final String KEY_REMOTE_ETAG = "remote-etag";
    private static final String KEY_REMOTE_ICON = "remote-icon";
    private static final String KEY_REMOTE_CAMPAIGN = "remote-campaign";
    private static final String KEY_REMOTE_JSON = "remote-json";
    private static final String KEY_LAST_SYNC_MS = "last-sync-ms";
    private static final String KEY_LAST_STATUS = "last-status";
    private static final long SYNC_COOLDOWN_MS = 6L * 60L * 60L * 1000L;
    private static final int MAX_CONFIG_BYTES = 64 * 1024;

    private static final ExecutorService IO = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "baifan-icon-sync");
        t.setDaemon(true);
        return t;
    });
    // Compare by identity so A -> B -> A cannot revive a request from the first A.
    private static volatile Object source = new Object();
    private static Object syncing;

    enum Preset {
        DEFAULT("default", "糖醋大厨（默认）", ".LauncherDefault"),
        HAPPY("happy", "开心送花", ".LauncherHappy"),
        THINKING("thinking", "认真搬砖", ".LauncherThinking"),
        SLEEPING("sleeping", "摸鱼打盹", ".LauncherSleeping"),
        CAKE("cake", "干饭吃蛋糕", ".LauncherCake"),
        DETERMINED("determined", "加油鼓劲", ".LauncherDetermined");

        final String id;
        final String label;
        final String aliasSuffix;

        Preset(String id, String label, String aliasSuffix) {
            this.id = id;
            this.label = label;
            this.aliasSuffix = aliasSuffix;
        }

        static Preset byId(String raw) {
            if (raw == null) return null;
            String normalized = raw.trim().toLowerCase(Locale.ROOT);
            for (Preset preset : values()) {
                if (preset.id.equals(normalized)) return preset;
            }
            return null;
        }
    }

    private AppIconManager() {}

    private static SharedPreferences prefs(Context ctx) {
        return ctx.getApplicationContext().getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    static boolean isAutoSyncEnabled(Context ctx) {
        return prefs(ctx).getBoolean(KEY_AUTO, true);
    }

    static synchronized void setAutoSyncEnabled(Context ctx, boolean enabled) {
        prefs(ctx).edit().putBoolean(KEY_AUTO, enabled).apply();
        if (enabled) {
            reevaluateCachedSchedule(ctx);
        } else {
            prefs(ctx).edit().remove(KEY_PENDING_ID).apply();
        }
    }

    static String remoteConfigUrl(Context ctx) {
        String custom = prefs(ctx).getString(KEY_REMOTE_URL, "");
        return (custom != null && custom.startsWith("https://")) ? custom : DEFAULT_REMOTE_CONFIG_URL;
    }

    static String customRemoteConfigUrl(Context ctx) {
        String custom = prefs(ctx).getString(KEY_REMOTE_URL, "");
        return custom == null ? "" : custom;
    }

    static synchronized boolean setCustomRemoteConfigUrl(Context ctx, String raw) {
        String trimmed = raw == null ? "" : raw.trim();
        if (!trimmed.isEmpty() && (!trimmed.startsWith("https://") || RelayStore.normalizeHttpsUrl(trimmed) == null))
            return false;
        String next = trimmed.isEmpty() ? DEFAULT_REMOTE_CONFIG_URL : trimmed;
        SharedPreferences.Editor editor = prefs(ctx).edit();
        if (trimmed.isEmpty()) editor.remove(KEY_REMOTE_URL);
        else editor.putString(KEY_REMOTE_URL, trimmed);
        if (!next.equals(remoteConfigUrl(ctx))) {
            source = new Object();
            editor.remove(KEY_REMOTE_ETAG).remove(KEY_REMOTE_JSON).remove(KEY_REMOTE_ICON)
                    .remove(KEY_REMOTE_CAMPAIGN).remove(KEY_PENDING_ID)
                    .remove(KEY_LAST_SYNC_MS).remove(KEY_LAST_STATUS);
        }
        editor.apply();
        return true;
    }

    static String lastStatus(Context ctx) {
        String s = prefs(ctx).getString(KEY_LAST_STATUS, "");
        return s == null ? "" : s;
    }

    private static ComponentName alias(Context app, Preset preset) {
        // The package is the installed application ID (possibly suffixed). The alias
        // class is resolved against the manifest namespace, just like MainActivity.
        return new ComponentName(app.getPackageName(), MainActivity.class.getPackage().getName() + preset.aliasSuffix);
    }

    private static boolean enabled(Context app, Preset preset) {
        int state = app.getPackageManager().getComponentEnabledSetting(alias(app, preset));
        return state == PackageManager.COMPONENT_ENABLED_STATE_ENABLED ||
                (state == PackageManager.COMPONENT_ENABLED_STATE_DEFAULT && preset == Preset.DEFAULT);
    }

    private static EnumSet<Preset> enabledAliases(Context app) {
        EnumSet<Preset> result = EnumSet.noneOf(Preset.class);
        for (Preset preset : Preset.values()) {
            if (enabled(app, preset)) result.add(preset);
        }
        return result;
    }

    private static Preset preferred(Context app, EnumSet<Preset> active) {
        if (active.size() == 1) return active.iterator().next();
        Preset saved = Preset.byId(prefs(app).getString(KEY_MANUAL_ID, ""));
        if (saved != null && (active.isEmpty() || active.contains(saved))) return saved;
        return active.isEmpty() ? Preset.DEFAULT : active.iterator().next();
    }

    static Preset activePreset(Context ctx) {
        Context app = ctx.getApplicationContext();
        return preferred(app, enabledAliases(app));
    }

    static Preset pendingPreset(Context ctx) {
        return Preset.byId(prefs(ctx).getString(KEY_PENDING_ID, ""));
    }

    static String statusSummary(Context ctx) {
        Preset current = activePreset(ctx);
        Preset pending = pendingPreset(ctx);
        boolean auto = isAutoSyncEnabled(ctx);
        StringBuilder sb = new StringBuilder();
        sb.append("当前桌面图标：").append(current.label)
                .append(" · 模式：").append(auto ? "跟随官网定期切换" : "手动固定");
        if (pending != null && pending != current) {
            sb.append("\n待切换：").append(pending.label).append("（退到后台时自动生效）");
        }
        String status = lastStatus(ctx);
        if (!status.isEmpty()) {
            sb.append("\n最近同步：").append(status);
        }
        return sb.toString();
    }

    /** Manually pins a bundled expression and applies it immediately. */
    static synchronized boolean selectManual(Context ctx, Preset preset) {
        if (preset == null || !applyAliasNow(ctx, preset)) return false;
        prefs(ctx).edit()
                .putBoolean(KEY_AUTO, false)
                .putString(KEY_MANUAL_ID, preset.id)
                .remove(KEY_PENDING_ID)
                .putString(KEY_LAST_STATUS, "已手动切换为「" + preset.label + "」")
                .apply();
        return true;
    }

    /** Schedules an icon switch for next background transition (safe against OEM launcher restarts). */
    static void schedulePreset(Context ctx, Preset preset) {
        if (preset == null) return;
        Preset current = activePreset(ctx);
        if (preset == current) {
            prefs(ctx).edit().remove(KEY_PENDING_ID).apply();
            return;
        }
        prefs(ctx).edit().putString(KEY_PENDING_ID, preset.id).apply();
    }

    /** Applies any pending icon switch; call from MainActivity.onStop(). */
    static synchronized boolean applyPendingIfNeeded(Context ctx) {
        Preset pending = isAutoSyncEnabled(ctx) ? pendingPreset(ctx) : null;
        if (!applyAliasNow(ctx, pending)) return false;
        if (pending != null) prefs(ctx).edit().remove(KEY_PENDING_ID).apply();
        return true;
    }

    /**
     * Enables the target alias FIRST and then disables all sibling aliases so the launcher
     * never observes zero active entries even if interrupted mid-call.
     */
    private static boolean applyAliasNow(Context ctx, Preset target) {
        Context app = ctx.getApplicationContext();
        PackageManager pm = app.getPackageManager();
        try {
            EnumSet<Preset> active = enabledAliases(app);
            // No pending campaign: only repair missing or duplicate launchers.
            if (target == null) {
                if (active.size() == 1) return false;
                target = preferred(app, active);
            }
            if (!active.remove(target)) {
                pm.setComponentEnabledSetting(alias(app, target),
                        PackageManager.COMPONENT_ENABLED_STATE_ENABLED, PackageManager.DONT_KILL_APP);
                if (!enabled(app, target)) throw new IllegalStateException("Launcher did not activate");
            }
            for (Preset other : active) {
                pm.setComponentEnabledSetting(alias(app, other),
                        PackageManager.COMPONENT_ENABLED_STATE_DISABLED, PackageManager.DONT_KILL_APP);
                if (enabled(app, other)) throw new IllegalStateException("Launcher did not deactivate");
            }
            return true;
        } catch (RuntimeException e) {
            prefs(app).edit().putString(KEY_LAST_STATUS, "桌面图标切换失败，请稍后重试").apply();
            return false;
        }
    }

    /** Evaluates optional additive schedule + activeIcon from app-icon.json. */
    static Preset resolveRemotePreset(JSONObject config, long nowEpochMs) {
        if (config == null) return null;
        JSONArray schedule = config.optJSONArray("schedule");
        if (schedule != null) {
            for (int i = 0; i < schedule.length(); i++) {
                JSONObject item = schedule.optJSONObject(i);
                if (item == null) continue;
                Preset candidate = Preset.byId(item.optString("id", ""));
                if (candidate == null) continue; // Forward-compatible: ignore unknown future preset
                long start = parseIsoMillis(item.optString("startAt", ""));
                long end = parseIsoMillis(item.optString("endAt", ""));
                if (start > 0 && end > 0 && nowEpochMs >= start && nowEpochMs <= end) {
                    return candidate;
                }
            }
        }
        return Preset.byId(config.optString("activeIcon", ""));
    }

    private static long parseIsoMillis(String iso) {
        if (iso == null || iso.trim().isEmpty()) return -1L;
        String trimmed = iso.trim();
        try {
            return OffsetDateTime.parse(trimmed).toInstant().toEpochMilli();
        } catch (RuntimeException ignored) {
            try {
                return Instant.parse(trimmed).toEpochMilli();
            } catch (RuntimeException ignored2) {
                return -1L;
            }
        }
    }

    private static void reevaluateCachedSchedule(Context ctx) {
        String cachedJson = prefs(ctx).getString(KEY_REMOTE_JSON, "");
        if (cachedJson == null || cachedJson.isEmpty()) return;
        try {
            JSONObject obj = new JSONObject(cachedJson);
            Preset resolved = resolveRemotePreset(obj, System.currentTimeMillis());
            if (resolved != null) {
                schedulePreset(ctx, resolved);
            }
        } catch (Exception ignored) {
        }
    }

    /**
     * Fetches official website remote icon configuration in background (HTTPS only, ETag/304, 6h throttle).
     * When auto-sync is enabled, schedules any changed supported preset for next onStop().
     */
    static void syncRemoteAsync(Context ctx, boolean force, Runnable onDone) {
        Runnable request = prepareSync(ctx.getApplicationContext(), force, onDone);
        if (request != null) IO.execute(request);
        else if (onDone != null) onDone.run();
    }

    private static synchronized Runnable prepareSync(Context app, boolean force, Runnable onDone) {
        if (!force && !isAutoSyncEnabled(app)) return null;
        long now = System.currentTimeMillis();
        long last = prefs(app).getLong(KEY_LAST_SYNC_MS, 0L);
        if (!force && (now - last) < SYNC_COOLDOWN_MS) {
            reevaluateCachedSchedule(app);
            return null;
        }
        if (syncing == source) return null;
        Object expected = source;
        String url = remoteConfigUrl(app);
        String etag = prefs(app).getString(KEY_REMOTE_ETAG, "");
        syncing = expected;
        return () -> {
            try {
                if (source == expected) syncRemoteBlocking(app, expected, url, etag);
            } finally {
                synchronized (AppIconManager.class) {
                    if (syncing == expected) syncing = null;
                }
                if (onDone != null) onDone.run();
            }
        };
    }

    private static synchronized void commit(Context app, Object expected, SharedPreferences.Editor editor,
                                           boolean updateSchedule) {
        if (source != expected) return;
        editor.apply();
        if (updateSchedule && isAutoSyncEnabled(app)) reevaluateCachedSchedule(app);
    }

    private static void syncRemoteBlocking(Context app, Object expected, String urlText, String etag) {
        if (!urlText.startsWith("https://")) {
            commit(app, expected, prefs(app).edit().putString(KEY_LAST_STATUS, "远程配置地址必须使用 https://"), false);
            return;
        }
        HttpsURLConnection conn = null;
        try {
            URL url = new URL(urlText);
            conn = (HttpsURLConnection) url.openConnection();
            conn.setRequestMethod("GET");
            conn.setConnectTimeout(6000);
            conn.setReadTimeout(6000);
            conn.setInstanceFollowRedirects(false);
            conn.setRequestProperty("Accept", "application/json");
            if (etag != null && !etag.isEmpty()) {
                conn.setRequestProperty("If-None-Match", etag);
            }
            int code = conn.getResponseCode();
            long now = System.currentTimeMillis();
            if (code == 304) {
                commit(app, expected, prefs(app).edit()
                        .putLong(KEY_LAST_SYNC_MS, now)
                        .putString(KEY_LAST_STATUS, "官网表情配置已是最新（304）"), true);
                return;
            }
            if (code != 200) {
                commit(app, expected, prefs(app).edit()
                        .putLong(KEY_LAST_SYNC_MS, now)
                        .putString(KEY_LAST_STATUS, "官网配置暂未发布或不可达（HTTP " + code + "），保留当前图标"), false);
                return;
            }
            byte[] body = readBounded(conn.getInputStream(), MAX_CONFIG_BYTES);
            String jsonText = new String(body, StandardCharsets.UTF_8);
            JSONObject obj = new JSONObject(jsonText);
            String newEtag = conn.getHeaderField("ETag");
            String campaign = obj.optString("campaign", "");
            Preset resolved = resolveRemotePreset(obj, now);

            SharedPreferences.Editor editor = prefs(app).edit()
                    .putLong(KEY_LAST_SYNC_MS, now)
                    .putString(KEY_REMOTE_JSON, jsonText)
                    .putString(KEY_REMOTE_CAMPAIGN, campaign);
            if (newEtag != null && !newEtag.isEmpty()) {
                editor.putString(KEY_REMOTE_ETAG, newEtag);
            }
            if (resolved != null) {
                editor.putString(KEY_REMOTE_ICON, resolved.id);
                editor.putString(KEY_LAST_STATUS, "官网推荐「" + resolved.label + "」"
                        + (campaign.isEmpty() ? "" : "（" + campaign + "）"));
                commit(app, expected, editor, true);
            } else {
                String raw = obj.optString("activeIcon", "");
                editor.putString(KEY_LAST_STATUS, raw.isEmpty()
                        ? "官网配置未指定图标，保留当前图标"
                        : "当前版本未预置「" + raw + "」，已自动保持现有图标");
                commit(app, expected, editor, false);
            }
        } catch (Exception e) {
            commit(app, expected, prefs(app).edit()
                    .putString(KEY_LAST_STATUS, "同步跳过（离线或网络异常），保留当前图标"), false);
        } finally {
            if (conn != null) conn.disconnect();
        }
    }

    private static byte[] readBounded(InputStream in, int maxBytes) throws Exception {
        try (InputStream stream = in; ByteArrayOutputStream out = new ByteArrayOutputStream()) {
            byte[] buf = new byte[4096];
            int total = 0;
            int n;
            while ((n = stream.read(buf)) > 0) {
                total += n;
                if (total > maxBytes) throw new IllegalStateException("Remote icon config too large");
                out.write(buf, 0, n);
            }
            return out.toByteArray();
        }
    }
}
