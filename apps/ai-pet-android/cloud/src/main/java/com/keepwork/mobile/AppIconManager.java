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
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;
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
    static final String DEFAULT_REMOTE_CONFIG_URL = "https://cdn.keepwork.com/keepwork/baifan/app-icon.json";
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
    private static final AtomicBoolean SYNCING = new AtomicBoolean(false);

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

    static void setAutoSyncEnabled(Context ctx, boolean enabled) {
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

    static boolean setCustomRemoteConfigUrl(Context ctx, String raw) {
        String trimmed = raw == null ? "" : raw.trim();
        if (trimmed.isEmpty()) {
            prefs(ctx).edit().remove(KEY_REMOTE_URL).remove(KEY_REMOTE_ETAG).apply();
            return true;
        }
        if (!trimmed.startsWith("https://")) return false;
        prefs(ctx).edit().putString(KEY_REMOTE_URL, trimmed).remove(KEY_REMOTE_ETAG).apply();
        return true;
    }

    static String lastStatus(Context ctx) {
        String s = prefs(ctx).getString(KEY_LAST_STATUS, "");
        return s == null ? "" : s;
    }

    static Preset activePreset(Context ctx) {
        Context app = ctx.getApplicationContext();
        PackageManager pm = app.getPackageManager();
        String pkg = app.getPackageName();
        for (Preset preset : Preset.values()) {
            ComponentName cn = new ComponentName(pkg, pkg + preset.aliasSuffix);
            int state = pm.getComponentEnabledSetting(cn);
            if (state == PackageManager.COMPONENT_ENABLED_STATE_ENABLED) {
                return preset;
            }
        }
        Preset saved = Preset.byId(prefs(app).getString(KEY_MANUAL_ID, ""));
        return saved != null ? saved : Preset.DEFAULT;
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
    static boolean selectManual(Context ctx, Preset preset) {
        if (preset == null) return false;
        prefs(ctx).edit()
                .putBoolean(KEY_AUTO, false)
                .putString(KEY_MANUAL_ID, preset.id)
                .remove(KEY_PENDING_ID)
                .putString(KEY_LAST_STATUS, "已手动切换为「" + preset.label + "」")
                .apply();
        return applyAliasNow(ctx, preset);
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
    static boolean applyPendingIfNeeded(Context ctx) {
        Preset pending = pendingPreset(ctx);
        if (pending == null) return false;
        prefs(ctx).edit().remove(KEY_PENDING_ID).apply();
        return applyAliasNow(ctx, pending);
    }

    /**
     * Enables the target alias FIRST and then disables all sibling aliases so the launcher
     * never observes zero active entries even if interrupted mid-call.
     */
    static boolean applyAliasNow(Context ctx, Preset target) {
        if (target == null) return false;
        Context app = ctx.getApplicationContext();
        PackageManager pm = app.getPackageManager();
        String pkg = app.getPackageName();
        try {
            ComponentName targetCn = new ComponentName(pkg, pkg + target.aliasSuffix);
            pm.setComponentEnabledSetting(
                    targetCn,
                    PackageManager.COMPONENT_ENABLED_STATE_ENABLED,
                    PackageManager.DONT_KILL_APP
            );
            for (Preset other : Preset.values()) {
                if (other == target) continue;
                ComponentName otherCn = new ComponentName(pkg, pkg + other.aliasSuffix);
                int state = pm.getComponentEnabledSetting(otherCn);
                if (state != PackageManager.COMPONENT_ENABLED_STATE_DISABLED) {
                    pm.setComponentEnabledSetting(
                            otherCn,
                            PackageManager.COMPONENT_ENABLED_STATE_DISABLED,
                            PackageManager.DONT_KILL_APP
                    );
                }
            }
            prefs(app).edit().putString(KEY_MANUAL_ID, target.id).apply();
            return true;
        } catch (RuntimeException e) {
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
        final Context app = ctx.getApplicationContext();
        if (!force && !isAutoSyncEnabled(app)) {
            if (onDone != null) onDone.run();
            return;
        }
        long now = System.currentTimeMillis();
        long last = prefs(app).getLong(KEY_LAST_SYNC_MS, 0L);
        if (!force && (now - last) < SYNC_COOLDOWN_MS) {
            reevaluateCachedSchedule(app);
            if (onDone != null) onDone.run();
            return;
        }
        if (!SYNCING.compareAndSet(false, true)) {
            if (onDone != null) onDone.run();
            return;
        }
        IO.execute(() -> {
            try {
                syncRemoteBlocking(app);
            } finally {
                SYNCING.set(false);
                if (onDone != null) onDone.run();
            }
        });
    }

    private static void syncRemoteBlocking(Context app) {
        String urlText = remoteConfigUrl(app);
        if (!urlText.startsWith("https://")) {
            prefs(app).edit().putString(KEY_LAST_STATUS, "远程配置地址必须使用 https://").apply();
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
            String etag = prefs(app).getString(KEY_REMOTE_ETAG, "");
            if (etag != null && !etag.isEmpty()) {
                conn.setRequestProperty("If-None-Match", etag);
            }
            int code = conn.getResponseCode();
            long now = System.currentTimeMillis();
            if (code == 304) {
                prefs(app).edit()
                        .putLong(KEY_LAST_SYNC_MS, now)
                        .putString(KEY_LAST_STATUS, "官网表情配置已是最新（304）")
                        .apply();
                if (isAutoSyncEnabled(app)) reevaluateCachedSchedule(app);
                return;
            }
            if (code != 200) {
                prefs(app).edit()
                        .putLong(KEY_LAST_SYNC_MS, now)
                        .putString(KEY_LAST_STATUS, "官网配置暂未发布或不可达（HTTP " + code + "），保留当前图标")
                        .apply();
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
                editor.apply();
                if (isAutoSyncEnabled(app)) {
                    schedulePreset(app, resolved);
                }
            } else {
                String raw = obj.optString("activeIcon", "");
                editor.putString(KEY_LAST_STATUS, raw.isEmpty()
                        ? "官网配置未指定图标，保留当前图标"
                        : "当前版本未预置「" + raw + "」，已自动保持现有图标");
                editor.apply();
            }
        } catch (Exception e) {
            prefs(app).edit()
                    .putString(KEY_LAST_STATUS, "同步跳过（离线或网络异常），保留当前图标")
                    .apply();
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
