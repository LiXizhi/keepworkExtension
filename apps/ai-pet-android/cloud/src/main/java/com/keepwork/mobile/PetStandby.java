package com.keepwork.mobile;

import android.Manifest;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.Settings;
import android.text.InputFilter;
import android.text.InputType;
import android.text.method.PasswordTransformationMethod;
import android.view.Gravity;
import android.view.View;
import android.view.inputmethod.InputMethodManager;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Spinner;
import android.widget.TextView;
import android.widget.Toast;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import static com.keepwork.mobile.PhoneUi.GREEN;
import static com.keepwork.mobile.PhoneUi.INK;
import static com.keepwork.mobile.PhoneUi.MINT;
import static com.keepwork.mobile.PhoneUi.MUTED;
import static com.keepwork.mobile.PhoneUi.PAPER;
import static com.keepwork.mobile.PhoneUi.WHITE;
import static com.keepwork.mobile.PhoneUi.button;
import static com.keepwork.mobile.PhoneUi.dp;
import static com.keepwork.mobile.PhoneUi.pad;
import static com.keepwork.mobile.PhoneUi.surface;
import static com.keepwork.mobile.PhoneUi.text;

/**
 * Owns manual night mode, unified PetOverlayService launch/stop controls,
 * and the personal mobile-relay host pairing dialog.
 */
final class PetStandby {
    static final int PET_SIZE_DP = 112;
    static final int REQ_NOTIFICATIONS = 901;

    private final Activity owner;
    private final FrameLayout root;
    private final WorkingPet pet;
    private final Runnable chat;
    private final SharedPreferences prefs;
    private final RelayStore relayStore;
    private final Handler timer = new Handler(Looper.getMainLooper());
    private final ExecutorService tester = Executors.newSingleThreadExecutor();
    private PetAnimView local;
    private boolean pendingOverlayStart, fromStage;
    private View nightView;
    private boolean pendingOverlayPermissionReturn;

    PetStandby(Activity owner, FrameLayout root, WorkingPet pet, Runnable chat) {
        this.owner = owner;
        this.root = root;
        this.pet = pet;
        this.chat = chat;
        this.prefs = owner.getSharedPreferences("working-pet", Activity.MODE_PRIVATE);
        this.relayStore = new RelayStore(owner);
    }

    /** Explicitly starts or stops the draggable cross-app AI Pet overlay service. */
    void toggleOverlay() {
        if (PetOverlayService.isRunning()) {
            pendingOverlayStart = false;
            pendingOverlayPermissionReturn = false;
            PetOverlayService.stop(owner);
            Toast.makeText(owner, "已停止悬浮桌宠", Toast.LENGTH_SHORT).show();
            return;
        }
        if (!Settings.canDrawOverlays(owner)) {
            requestOverlayPermission(true);
            return;
        }
        continueOverlayStart();
    }

    void startFromStage() {
        fromStage = true;
        toggleOverlay();
    }

    private void continueOverlayStart() {
        if (!Settings.canDrawOverlays(owner)) return;
        if (Build.VERSION.SDK_INT >= 33
                && owner.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
                && !prefs.getBoolean("asked-post-notifications", false)) {
            prefs.edit().putBoolean("asked-post-notifications", true).apply();
            new AlertDialog.Builder(owner).setTitle("在通知中快速返回")
                    .setMessage("允许通知后可从状态栏返回悬浮伙伴。跳过也可以继续使用。")
                    .setPositiveButton("允许通知", (d,w) -> {
                        pendingOverlayStart = true;
                        owner.requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS}, REQ_NOTIFICATIONS);
                    }).setNegativeButton("跳过", (d,w) -> launchOverlayService(false))
                    .setOnCancelListener(d -> fromStage = false).show();
            return;
        }
        launchOverlayService(false);
    }

    void onPermissionsResult(int requestCode, int[] grantResults) {
        if (requestCode != REQ_NOTIFICATIONS) return;
        if (pendingOverlayStart) {
            pendingOverlayStart = false;
            // Android 13-15 allows specialUse foreground overlay service even without POST_NOTIFICATIONS;
            // keep starting the overlay as long as SYSTEM_ALERT_WINDOW is granted.
            if (Settings.canDrawOverlays(owner)) launchOverlayService(false);
        }
    }

    private void launchOverlayService(boolean backgroundAfter) {
        backgroundAfter |= fromStage;
        fromStage = false;
        if (!Settings.canDrawOverlays(owner)) return;
        String roleId = pet.role().isEmpty() ? "gpt" : pet.role();
        if (PetOverlayService.start(owner, roleId, false)) {
            String msg = PetOverlayService.notificationsAllowed(owner)
                    ? "悬浮桌宠已开启，轻点展开控制台，长按切角色"
                    : "悬浮桌宠已开启（通知未授权，可在展开面板或主界面关闭）";
            Toast.makeText(owner, msg, Toast.LENGTH_SHORT).show();
            if (backgroundAfter) owner.moveTaskToBack(true);
        }
    }

    private void requestOverlayPermission(boolean startOnReturn) {
        new AlertDialog.Builder(owner)
                .setTitle("需要悬浮窗权限")
                .setMessage("允许「显示在其他应用的上层」后，伙伴可在其他应用上方陪你对话。不授权也能在应用内使用。")
                .setNegativeButton("取消", (d,w) -> fromStage = false)
                .setOnCancelListener(d -> fromStage = false)
                .setPositiveButton("去开启", (d, w) -> {
                    pendingOverlayPermissionReturn = startOnReturn;
                    try {
                        owner.startActivity(new Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                                Uri.parse("package:" + owner.getPackageName())));
                    } catch (ActivityNotFoundException e) {
                        pendingOverlayPermissionReturn = false;
                        Toast.makeText(owner, "请在系统设置中开启悬浮窗权限", Toast.LENGTH_LONG).show();
                    }
                })
                .show();
    }

    void settings() {
        ScrollView scroll = new ScrollView(owner);
        LinearLayout panel = new LinearLayout(owner);
        panel.setOrientation(LinearLayout.VERTICAL);
        pad(panel, 22, 10);
        scroll.addView(panel);

        Button overlayBtn = button(owner,
                PetOverlayService.isRunning() ? "停止常驻悬浮桌宠" : "立即开启常驻悬浮桌宠",
                MINT, GREEN, false);
        LinearLayout.LayoutParams btnLp = new LinearLayout.LayoutParams(-1, -2);
        btnLp.topMargin = dp(owner, 10);
        panel.addView(overlayBtn, btnLp);
        Button companion = button(owner, "悬浮对话与工作区授权", WHITE, GREEN, true);
        panel.addView(companion, btnLp);
        companion.setOnClickListener(v -> owner.startActivity(
                new Intent(owner, CompanionActivity.class).putExtra("settings", true)));

        if (!Settings.canDrawOverlays(owner)) {
            Button allow = button(owner, "授予悬浮窗权限", WHITE, GREEN, true);
            panel.addView(allow, btnLp);
            allow.setOnClickListener(v -> requestOverlayPermission(false));
        }

        // Phase 2: Cloud animation cache & mirror management
        SceneCache cache = pet.cache();
        TextView animHeading = text(owner, "云端动画与缓存管理（零安装包膨胀）", 15, INK, true);
        LinearLayout.LayoutParams secLp = new LinearLayout.LayoutParams(-1, -2);
        secLp.topMargin = dp(owner, 16);
        panel.addView(animHeading, secLp);

        TextView statsView = text(owner, "", 12, MUTED, false);
        panel.addView(statsView, btnLp);

        Runnable refreshStats = () -> {
            if (cache == null) {
                statsView.setText("缓存服务未就绪");
                return;
            }
            SceneCache.CacheStats st = cache.stats();
            double mb = (st.pinnedBytes + st.sceneBytes) / (1024.0 * 1024.0);
            statsView.setText(String.format(java.util.Locale.CHINA,
                    "当前来源：%s\n清单版本：%s\n已缓存：核心动作 %d 个 · 工作场景 %d 个 · 共 %.2f MB",
                    st.sourceLabel, st.manifestVersion, st.pinnedCount, st.sceneCount, mb));
        };
        refreshStats.run();

        CheckBox wifiOnlyBox = new CheckBox(owner);
        wifiOnlyBox.setText("仅 Wi-Fi 自动预下载高频工作动作（基础 7 态允许流量）");
        wifiOnlyBox.setTextSize(13);
        wifiOnlyBox.setTextColor(INK);
        if (cache != null) wifiOnlyBox.setChecked(cache.manifest().isWifiOnlyPrefetch());
        panel.addView(wifiOnlyBox, btnLp);

        TextView mirrorLabel = text(owner, "自定义云端动画镜像地址（可选，仅限 https://）", 12, MUTED, true);
        panel.addView(mirrorLabel, btnLp);
        EditText mirrorInput = styledInput("留空默认使用官方节点（例如 https://cdn.example.com/pet/sha256）",
                InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        if (cache != null) mirrorInput.setText(cache.manifest().customCdnBase());
        panel.addView(mirrorInput);

        TextView prefetchStatus = text(owner, "", 12, GREEN, false);
        prefetchStatus.setVisibility(View.GONE);
        panel.addView(prefetchStatus, btnLp);

        Button prefetchBtn = button(owner, "立即预下载当前角色常用动画", GREEN, WHITE, false);
        panel.addView(prefetchBtn, btnLp);

        LinearLayout actionRow = new LinearLayout(owner);
        panel.addView(actionRow, btnLp);
        Button refreshManifestBtn = button(owner, "刷新云端清单", WHITE, GREEN, true);
        Button clearCacheBtn = button(owner, "清理场景缓存", WHITE, 0xFFB91C1C, true);
        actionRow.addView(refreshManifestBtn, new LinearLayout.LayoutParams(0, -2, 1));
        LinearLayout.LayoutParams gapLp = new LinearLayout.LayoutParams(0, -2, 1);
        gapLp.setMarginStart(dp(owner, 8));
        actionRow.addView(clearCacheBtn, gapLp);

        // Bundled 大肥鱼 multi-expression app icon switcher (manual + official website remote rotation)
        TextView iconHeading = text(owner, "应用图标（大肥鱼表情轮换）", 15, INK, true);
        panel.addView(iconHeading, secLp);
        TextView iconStatusView = text(owner, AppIconManager.statusSummary(owner), 12, MUTED, false);
        panel.addView(iconStatusView, btnLp);

        CheckBox autoIconBox = new CheckBox(owner);
        autoIconBox.setText("跟随官网远程配置定期自动换表情（退后台后无感切换）");
        autoIconBox.setTextSize(13);
        autoIconBox.setTextColor(INK);
        autoIconBox.setChecked(AppIconManager.isAutoSyncEnabled(owner));
        panel.addView(autoIconBox, btnLp);

        AppIconManager.Preset[] iconPresets = AppIconManager.Preset.values();
        String[] iconLabels = new String[iconPresets.length];
        AppIconManager.Preset currentIcon = AppIconManager.activePreset(owner);
        int selectedIconIndex = 0;
        for (int i = 0; i < iconPresets.length; i++) {
            iconLabels[i] = iconPresets[i].label;
            if (iconPresets[i] == currentIcon) selectedIconIndex = i;
        }
        Spinner iconSpinner = new Spinner(owner);
        iconSpinner.setContentDescription("选择大肥鱼图标表情");
        iconSpinner.setAdapter(new ArrayAdapter<>(owner, android.R.layout.simple_spinner_dropdown_item, iconLabels));
        iconSpinner.setSelection(selectedIconIndex);
        panel.addView(iconSpinner, btnLp);

        LinearLayout iconActionRow = new LinearLayout(owner);
        panel.addView(iconActionRow, btnLp);
        Button applyIconBtn = button(owner, "立即切换所选表情", GREEN, WHITE, false);
        Button syncIconBtn = button(owner, "立即同步官网表情", WHITE, GREEN, true);
        iconActionRow.addView(applyIconBtn, new LinearLayout.LayoutParams(0, -2, 1));
        iconActionRow.addView(syncIconBtn, gapLp);

        TextView iconUrlLabel = text(owner, "官网远程表情配置地址（可选，默认官方配置，仅限 https://）", 12, MUTED, true);
        panel.addView(iconUrlLabel, btnLp);
        EditText iconUrlInput = styledInput("留空默认使用官方配置（仅限 https://）",
                InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        iconUrlInput.setText(AppIconManager.customRemoteConfigUrl(owner));
        panel.addView(iconUrlInput);

        AlertDialog dialog = new AlertDialog.Builder(owner).setTitle("悬浮窗与图标设置").setView(scroll)
                .setNegativeButton("取消", null).setPositiveButton("保存", null).create();
        applyIconBtn.setOnClickListener(v -> {
            int idx = iconSpinner.getSelectedItemPosition();
            if (idx < 0 || idx >= iconPresets.length) return;
            AppIconManager.Preset chosen = iconPresets[idx];
            boolean ok = AppIconManager.selectManual(owner, chosen);
            if (ok) autoIconBox.setChecked(false);
            iconStatusView.setText(AppIconManager.statusSummary(owner));
            Toast.makeText(owner,
                    ok ? "已切换桌面图标为「" + chosen.label + "」，桌面将在数秒内刷新"
                            : "切换桌面图标失败，请稍后重试",
                    Toast.LENGTH_LONG).show();
        });
        syncIconBtn.setOnClickListener(v -> {
            if (!AppIconManager.setCustomRemoteConfigUrl(owner, iconUrlInput.getText().toString())) {
                iconUrlInput.setError("请输入合法的 https:// 地址或留空");
                return;
            }
            AppIconManager.setAutoSyncEnabled(owner, true);
            autoIconBox.setChecked(true);
            syncIconBtn.setEnabled(false);
            iconStatusView.setText("正在拉取官网大肥鱼表情配置…");
            AppIconManager.syncRemoteAsync(owner, true, () -> owner.runOnUiThread(() -> {
                syncIconBtn.setEnabled(true);
                iconStatusView.setText(AppIconManager.statusSummary(owner));
            }));
        });
        overlayBtn.setOnClickListener(v -> {
            dialog.dismiss();
            toggleOverlay();
        });
        prefetchBtn.setOnClickListener(v -> {
            if (cache == null) return;
            String currentRole = pet.role().isEmpty() ? "gpt" : pet.role();
            prefetchBtn.setEnabled(false);
            prefetchStatus.setVisibility(View.VISIBLE);
            prefetchStatus.setText("正在拉取当前角色基础动作与高频工作场景…");
            cache.prefetchRolePack(currentRole, (done, total, msg) -> owner.runOnUiThread(() -> {
                prefetchStatus.setText(msg);
                if (done >= total) {
                    prefetchBtn.setEnabled(true);
                    refreshStats.run();
                }
            }));
        });
        refreshManifestBtn.setOnClickListener(v -> {
            if (cache == null) return;
            refreshManifestBtn.setEnabled(false);
            prefetchStatus.setVisibility(View.VISIBLE);
            prefetchStatus.setText("正在同步云端/中继动作清单…");
            cache.refreshManifestAsync(pet.role(), () -> owner.runOnUiThread(() -> {
                refreshManifestBtn.setEnabled(true);
                refreshStats.run();
                prefetchStatus.setText("动作清单已检查更新");
            }));
        });
        clearCacheBtn.setOnClickListener(v -> {
            if (cache == null) return;
            cache.clearScenes();
            refreshStats.run();
            Toast.makeText(owner, "已清理工作场景缓存（基础动作保留）", Toast.LENGTH_SHORT).show();
        });

        dialog.setOnShowListener(d -> dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            String mirror = mirrorInput.getText().toString().trim();
            if (cache != null && !mirror.isEmpty() && RelayStore.normalizeHttpsUrl(mirror) == null) {
                mirrorInput.setError("请输入合法的 https:// 地址或留空");
                return;
            }
            if (!AppIconManager.setCustomRemoteConfigUrl(owner, iconUrlInput.getText().toString())) {
                iconUrlInput.setError("请输入合法的 https:// 地址或留空");
                return;
            }
            if (cache != null) {
                cache.manifest().setCustomCdnBase(mirror);
                cache.manifest().setWifiOnlyPrefetch(wifiOnlyBox.isChecked());
            }
            AppIconManager.setAutoSyncEnabled(owner, autoIconBox.isChecked());
            dialog.dismiss();
        }));
        dialog.show();
    }

    boolean hasPairedHost() {
        return relayStore.activeHost() != null;
    }

    /** Personal mobile-relay pairing UI: 2 Tabs (Wi-Fi Direct default + Manual Config), immediate dismiss + Toast + auto-flow. */
    void remoteSettings() {
        PhoneScreenService.stopSharing();
        connectionEpoch++;
        if (settingsDialog != null) settingsDialog.dismiss();
        LinearLayout container = new LinearLayout(owner);
        container.setOrientation(LinearLayout.VERTICAL);
        pad(container, 18, 10);

        LinearLayout.LayoutParams top8 = new LinearLayout.LayoutParams(-1, -2);
        top8.topMargin = dp(owner, 8);
        LinearLayout.LayoutParams top12 = new LinearLayout.LayoutParams(-1, -2);
        top12.topMargin = dp(owner, 12);

        // Top 2-Tab switcher: Wi-Fi 直连 (default) | 手动配置
        LinearLayout tabBar = new LinearLayout(owner);
        tabBar.setOrientation(LinearLayout.HORIZONTAL);
        tabBar.setBackground(surface(owner, PAPER, 12, true));
        pad(tabBar, 4, 4);
        Button wifiTabBtn = button(owner, "Wi-Fi 直连", GREEN, WHITE, false);
        Button manualTabBtn = button(owner, "手动配置", PAPER, MUTED, false);
        LinearLayout.LayoutParams tabLp1 = new LinearLayout.LayoutParams(0, -2, 1);
        LinearLayout.LayoutParams tabLp2 = new LinearLayout.LayoutParams(0, -2, 1);
        tabLp2.setMarginStart(dp(owner, 4));
        tabBar.addView(wifiTabBtn, tabLp1);
        tabBar.addView(manualTabBtn, tabLp2);
        container.addView(tabBar, new LinearLayout.LayoutParams(-1, -2));

        ScrollView scroll = new ScrollView(owner);
        LinearLayout bodyHost = new LinearLayout(owner);
        bodyHost.setOrientation(LinearLayout.VERTICAL);
        scroll.addView(bodyHost);
        container.addView(scroll, top12);

        // ===== Tab 1: Wi-Fi 直连 (default) =====
        LinearLayout wifiTabPanel = new LinearLayout(owner);
        wifiTabPanel.setOrientation(LinearLayout.VERTICAL);

        LinearLayout lanCard = new LinearLayout(owner);
        lanCard.setOrientation(LinearLayout.VERTICAL);
        lanCard.setBackground(surface(owner, MINT, 14, false));
        pad(lanCard, 12, 10);
        lanCard.addView(text(owner, "自动搜索同一 Wi-Fi 下的电脑", 14, GREEN, true));
        lanCard.addView(text(owner,
                "请选择要配对的电脑。仅当电脑名称和两端的 6 位核对码都一致时，才在电脑上允许连接。",
                12, INK, false));
        TextView lanStatus = text(owner, "正在自动搜索同一 Wi-Fi 下的电脑…", 12, GREEN, true);
        lanCard.addView(lanStatus, top8);
        LinearLayout discoveredList = new LinearLayout(owner);
        discoveredList.setOrientation(LinearLayout.VERTICAL);
        lanCard.addView(discoveredList, top8);
        wifiTabPanel.addView(lanCard);

        LinearLayout wifiSavedList = new LinearLayout(owner);
        wifiSavedList.setOrientation(LinearLayout.VERTICAL);
        wifiTabPanel.addView(wifiSavedList, top12);
        bodyHost.addView(wifiTabPanel);

        // ===== Tab 2: 手动配置 =====
        LinearLayout manualTabPanel = new LinearLayout(owner);
        manualTabPanel.setOrientation(LinearLayout.VERTICAL);
        manualTabPanel.setVisibility(View.GONE);

        LinearLayout manualSavedList = new LinearLayout(owner);
        manualSavedList.setOrientation(LinearLayout.VERTICAL);
        manualTabPanel.addView(manualSavedList);

        manualTabPanel.addView(text(owner, "手动配置 / Tailscale 远程地址", 14, INK, true), top8);
        manualTabPanel.addView(text(owner,
                "异地访问或使用 Tailscale 时，填入 https://*.ts.net:8443 与配对 Token。",
                12, MUTED, false));

        final RelayStore.HostProfile[] editingHost = {null};
        EditText labelInput = styledInput("电脑名称（例如 MacBook Air）", InputType.TYPE_CLASS_TEXT);
        EditText urlInput = styledInput("https://marks-macbook-air-1.tail117efd.ts.net:8443", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        EditText tokenInput = styledInput("配对 Token（64位十六进制）", InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        tokenInput.setSaveEnabled(false);
        TextView pinBadge = text(owner, "", 11, GREEN, false);
        pinBadge.setVisibility(View.GONE);

        manualTabPanel.addView(text(owner, "主机名称", 12, MUTED, true), top8);
        manualTabPanel.addView(labelInput);
        manualTabPanel.addView(text(owner, "中继地址（仅限 https://）", 12, MUTED, true), top8);
        manualTabPanel.addView(urlInput);
        manualTabPanel.addView(pinBadge, top8);
        manualTabPanel.addView(text(owner, "配对 Token", 12, MUTED, true), top8);
        manualTabPanel.addView(tokenInput);
        bodyHost.addView(manualTabPanel);

        final int[] activeTab = {0}; // 0 = Wi-Fi 直连 (default), 1 = 手动配置
        final List<LanDiscovery.DiscoveredMac> latestDiscovered = new java.util.ArrayList<>();
        final AlertDialog[] dialogRef = new AlertDialog[1];
        final Runnable[] rebuildHostListRef = new Runnable[1];

        java.util.function.Consumer<RelayStore.HostProfile> populateForm = (RelayStore.HostProfile h) -> {
            editingHost[0] = h;
            if (h == null) {
                labelInput.setText("");
                urlInput.setText("");
                tokenInput.setText("");
                tokenInput.setHint("输入此电脑的配对 Token");
                pinBadge.setVisibility(View.GONE);
                return;
            }
            labelInput.setText(h.label);
            urlInput.setText(h.baseUrl);
            tokenInput.setText("");
            tokenInput.setHint("原地址可留空，沿用已保存的凭据");
            if (h.isPinnedLan()) {
                pinBadge.setText("🔒 已启用 Wi-Fi 证书固定（SHA-256: " + h.shortPin() + "）");
                pinBadge.setVisibility(View.VISIBLE);
            } else {
                pinBadge.setVisibility(View.GONE);
            }
        };

        Runnable syncTabs = () -> {
            boolean isWifi = activeTab[0] == 0;
            wifiTabPanel.setVisibility(isWifi ? View.VISIBLE : View.GONE);
            manualTabPanel.setVisibility(isWifi ? View.GONE : View.VISIBLE);
            wifiTabBtn.setBackground(surface(owner, isWifi ? GREEN : PAPER, 10, false));
            wifiTabBtn.setTextColor(isWifi ? WHITE : MUTED);
            manualTabBtn.setBackground(surface(owner, isWifi ? PAPER : GREEN, 10, false));
            manualTabBtn.setTextColor(isWifi ? MUTED : WHITE);
        };
        wifiTabBtn.setOnClickListener(v -> { activeTab[0] = 0; syncTabs.run(); });
        manualTabBtn.setOnClickListener(v -> { activeTab[0] = 1; syncTabs.run(); });
        syncTabs.run();

        populateForm.accept(relayStore.activeHost());

        Runnable rebuildHostList = new Runnable() {
            @Override public void run() {
                wifiSavedList.removeAllViews();
                manualSavedList.removeAllViews();
                List<RelayStore.HostProfile> hosts = relayStore.hosts();
                RelayStore.HostProfile current = relayStore.activeHost();
                if (!hosts.isEmpty()) {
                    wifiSavedList.addView(text(owner, "已配对的电脑（轻点直连，长按删除）", 12, MUTED, true));
                    manualSavedList.addView(text(owner, "已保存的电脑（轻点编辑，长按删除）", 12, MUTED, true));
                    for (RelayStore.HostProfile h : hosts) {
                        boolean chosen = current != null && h.id.equals(current.id);
                        String tag = h.isPinnedLan() ? "[Wi-Fi直连] " : "[HTTPS] ";
                        String rowTitle = (chosen ? "✓ " : "") + tag + h.label;

                        Button wifiRow = button(owner, rowTitle,
                                chosen ? MINT : PAPER, chosen ? GREEN : INK, !chosen);
                        wifiRow.setOnClickListener(v -> {
                            RelayStore.HostProfile latest = savedHost(h.id);
                            if (latest == null) return;
                            relayStore.setActiveHost(latest.id);
                            populateForm.accept(latest);
                            if (dialogRef[0] != null) dialogRef[0].dismiss();
                            connectAndProceedWithToast(latest);
                        });
                        wifiRow.setOnLongClickListener(v -> {
                            relayStore.removeHost(h.id);
                            if (editingHost[0] != null && h.id.equals(editingHost[0].id)) populateForm.accept(null);
                            PetOverlayService.refreshConfig(owner);
                            run();
                            return true;
                        });
                        wifiSavedList.addView(wifiRow, top8);

                        Button manualRow = button(owner, rowTitle,
                                chosen ? MINT : PAPER, chosen ? GREEN : INK, !chosen);
                        manualRow.setOnClickListener(v -> {
                            RelayStore.HostProfile latest = savedHost(h.id);
                            if (latest == null) return;
                            relayStore.setActiveHost(latest.id);
                            populateForm.accept(latest);
                            PetOverlayService.refreshConfig(owner);
                            run();
                        });
                        manualRow.setOnLongClickListener(v -> {
                            relayStore.removeHost(h.id);
                            if (editingHost[0] != null && h.id.equals(editingHost[0].id)) populateForm.accept(null);
                            PetOverlayService.refreshConfig(owner);
                            run();
                            return true;
                        });
                        manualSavedList.addView(manualRow, top8);
                    }
                    Button addNew = button(owner, "+ 新增另一台电脑", WHITE, GREEN, true);
                    addNew.setOnClickListener(v -> populateForm.accept(null));
                    manualSavedList.addView(addNew, top8);
                }
            }
        };
        rebuildHostListRef[0] = rebuildHostList;
        rebuildHostList.run();

        LanDiscovery discovery = new LanDiscovery(owner, new LanDiscovery.Listener() {
            @Override public void onHostsChanged(List<LanDiscovery.DiscoveredMac> hosts) {
                if (settingsDialog != dialogRef[0] || !settingsOpen()) return;
                latestDiscovered.clear();
                latestDiscovered.addAll(hosts);
                discoveredList.removeAllViews();
                if (hosts.isEmpty()) return;
                for (LanDiscovery.DiscoveredMac mac : hosts) {
                    RelayStore.HostProfile existing = relayStore.findByDeviceId(mac.deviceId);
                    boolean alreadyPaired = existing != null && mac.certSha256.equals(existing.certSha256);
                    if (alreadyPaired) {
                        RelayStore.HostProfile refreshed = relayStore.updateLanUrlForDevice(
                                mac.deviceId, mac.httpsUrl(), mac.certSha256);
                        if (refreshed != null) existing = refreshed;
                    }
                    final RelayStore.HostProfile pairedProfile = existing;
                    String btnLabel = alreadyPaired
                            ? ("📶 " + mac.hostName + " (" + mac.ip + ") · 已配对（点此直连）")
                            : ("📶 " + mac.hostName + " (" + mac.ip + ") · 一键请求配对");
                    Button macBtn = button(owner, btnLabel,
                            alreadyPaired ? WHITE : GREEN,
                            alreadyPaired ? GREEN : WHITE,
                            alreadyPaired);
                    macBtn.setOnClickListener(v -> {
                        if (settingsDialog != dialogRef[0] || !settingsOpen() || !latestDiscovered.contains(mac)) return;
                        if (alreadyPaired && pairedProfile != null) {
                            if (!sameBinding(pairedProfile, savedHost(pairedProfile.id))) return;
                            relayStore.setActiveHost(pairedProfile.id);
                            if (dialogRef[0] != null) dialogRef[0].dismiss();
                            connectAndProceedWithToast(pairedProfile);
                        } else {
                            showInteractivePairDialog(mac, paired -> {
                                if (dialogRef[0] != null) dialogRef[0].dismiss();
                            });
                        }
                    });
                    discoveredList.addView(macBtn, top8);
                }
            }

            @Override public void onStatus(String message) {
                if (settingsDialog == dialogRef[0] && settingsOpen()) lanStatus.setText(message);
            }
        });

        AlertDialog dialog = new AlertDialog.Builder(owner)
                .setTitle("连接电脑（白饭军团）")
                .setView(container)
                .setNegativeButton("关闭", null)
                .setPositiveButton("连接并保存", null)
                .create();
        settingsDialog = dialogRef[0] = dialog;

        dialog.setOnShowListener(d -> {
            discovery.start();
            Button saveBtn = dialog.getButton(AlertDialog.BUTTON_POSITIVE);
            saveBtn.setOnClickListener(v -> {
                if (activeTab[0] == 0) {
                    RelayStore.HostProfile current = relayStore.activeHost();
                    if (current != null) {
                        dialog.dismiss();
                        connectAndProceedWithToast(current);
                        return;
                    }
                    if (latestDiscovered.size() == 1) {
                        LanDiscovery.DiscoveredMac only = latestDiscovered.get(0);
                        showInteractivePairDialog(only, paired -> dialog.dismiss());
                        return;
                    }
                    if (latestDiscovered.size() > 1) {
                        Toast.makeText(owner, "请在上方列表选择要连接哪一台电脑", Toast.LENGTH_SHORT).show();
                        return;
                    }
                    Toast.makeText(owner, "暂未发现同一 Wi-Fi 下的电脑，请稍候或切换「手动配置」", Toast.LENGTH_SHORT).show();
                    return;
                }

                String label = labelInput.getText().toString().trim();
                String url = urlInput.getText().toString().trim();
                String entered = tokenInput.getText().toString().trim();
                String endpoint = RelayStore.normalizeHttpsUrl(url);
                if (endpoint == null) { urlInput.setError("请输入合法的 https:// 地址"); return; }
                RelayStore.HostProfile previous = editingHost[0];
                String id = previous == null ? null : previous.id;
                if (!sameBinding(previous, savedHost(id))) {
                    Toast.makeText(owner, "电脑已变化，请重新选择", Toast.LENGTH_SHORT).show();
                    return;
                }
                boolean unchanged = previous != null && endpoint.equals(previous.baseUrl);
                if (!unchanged && previous != null && (entered.isEmpty() || entered.equals(previous.token))) {
                    tokenInput.setError("已更改地址，原证书固定和凭据不再沿用，请输入新地址的配对 Token");
                    return;
                }
                String token = unchanged && entered.isEmpty() ? previous.token : entered;
                if (token.length() < 24) { tokenInput.setError("配对 Token 长度至少 24 位"); return; }
                // Match saveHost's pin preservation without committing untested credentials.
                RelayStore.HostProfile candidate = unchanged
                        ? new RelayStore.HostProfile(id, label, endpoint, token, previous.certSha256,
                                previous.deviceId, previous.fallbackUrl, previous.tunnelUrl)
                        : new RelayStore.HostProfile("", label, endpoint, token);
                dialog.dismiss();
                new PairAttempt().verify(candidate, null, () -> {
                    if (!sameBinding(previous, savedHost(id))) return false;
                    relayStore.saveHost(id, label, endpoint, token);
                    return true;
                });
            });
        });
        dialog.setOnDismissListener(d -> {
            discovery.stop();
            if (settingsDialog == dialog) settingsDialog = null;
        });
        dialog.show();
    }

    // Only the main thread owns the dialog, operation epoch and final store write.
    private AlertDialog settingsDialog;
    private interface PairCountdown extends Runnable { void clear(); }
    private PairCountdown visiblePairCode;
    private long connectionEpoch;

    private boolean settingsOpen() {
        return settingsDialog != null && settingsDialog.isShowing() && !owner.isFinishing() && !owner.isDestroyed();
    }

    private RelayStore.HostProfile savedHost(String id) {
        if (id != null) for (RelayStore.HostProfile host : relayStore.hosts())
            if (id.equals(host.id)) return host;
        return null;
    }

    private static boolean sameBinding(RelayStore.HostProfile a, RelayStore.HostProfile b) {
        if (a == null || b == null) return a == b;
        return a.id.equals(b.id) && a.deviceId.equals(b.deviceId) && a.certSha256.equals(b.certSha256)
                && a.token.equals(b.token) && a.baseUrl.equals(b.baseUrl);
    }

    // Older peers may omit the device ID. Every supplied ID must agree.
    private static String checkedDevice(String expected, String reported) {
        if (reported == null || reported.isEmpty()) return expected;
        if (!expected.isEmpty() && !expected.equals(reported))
            throw new IllegalArgumentException("电脑身份不一致，请重新选择电脑");
        return reported;
    }

    private final class PairAttempt {
        final long epoch = ++connectionEpoch;
        final RelayStore.HostProfile original = relayStore.activeHost();

        boolean current() {
            return epoch == connectionEpoch && !owner.isFinishing() && !owner.isDestroyed();
        }

        boolean open(AlertDialog dialog) {
            return current() && settingsOpen() && dialog.isShowing();
        }

        void accept(AlertDialog dialog, LanDiscovery.DiscoveredMac mac, String expectedId,
                    RelayClient.PairResult result, java.util.function.Consumer<RelayStore.HostProfile> onPaired) {
            if (!open(dialog)) return;
            if (!sameBinding(original, relayStore.activeHost()) || !mac.certSha256.equals(result.certSha256)) {
                dialog.dismiss();
                Toast.makeText(owner, "电脑或配对信息已变化，请重新选择", Toast.LENGTH_LONG).show();
                return;
            }
            try {
                String id = checkedDevice(expectedId, result.deviceId);
                String name = result.hostName.isEmpty() ? mac.hostName : result.hostName;
                RelayStore.HostProfile existing = relayStore.findByDeviceId(id);
                RelayStore.HostProfile candidate = new RelayStore.HostProfile("", name, mac.httpsUrl(),
                        result.pairingToken, result.certSha256, id, result.tailscaleUrl);
                verify(candidate, dialog, () -> {
                    if (!sameBinding(existing, relayStore.findByDeviceId(id))) return false;
                    RelayStore.HostProfile saved = relayStore.savePairedHost(
                            name, mac.httpsUrl(), result.pairingToken, result.certSha256, id, result.tailscaleUrl);
                    dialog.dismiss();
                    onPaired.accept(saved);
                    return true;
                });
            } catch (IllegalArgumentException e) {
                dialog.dismiss();
                Toast.makeText(owner, "配对信息不一致，请重新选择电脑", Toast.LENGTH_LONG).show();
            }
        }

        void verify(RelayStore.HostProfile candidate, AlertDialog dialog, java.util.function.BooleanSupplier commit) {
            Toast.makeText(owner, "正在连接 " + candidate.label + "…", Toast.LENGTH_SHORT).show();
            tester.execute(() -> {
                RelayClient.Handshake hs;
                try {
                    hs = RelayClient.handshake(candidate);
                    checkedDevice(candidate.deviceId, hs.deviceId);
                } catch (Exception e) {
                    owner.runOnUiThread(() -> {
                        if (!current() || (dialog != null && !open(dialog))) return;
                        if (dialog != null) dialog.dismiss();
                        Toast.makeText(owner, "连接失败，请核对电脑、凭据和网络后重试", Toast.LENGTH_LONG).show();
                    });
                    return;
                }
                owner.runOnUiThread(() -> {
                    if (!current() || (dialog != null && !open(dialog))) return;
                    if (!sameBinding(original, relayStore.activeHost()) || !commit.getAsBoolean()) {
                        if (dialog != null) dialog.dismiss();
                        Toast.makeText(owner, "配对已变化，请重新选择电脑", Toast.LENGTH_LONG).show();
                        return;
                    }
                    if (hs.supportsPetAssets && pet.cache() != null) pet.cache().prefetchRole(pet.role());
                    String msg = hs.daemonOnline
                            ? ("连接成功 · " + hs.hostName + "（" + hs.availableBackendIds().size()
                                + " 个引擎 · " + hs.workspaces.size() + " 个工作区已就绪）")
                            : ("已连上 " + hs.hostName + "，但电脑端本地 MCP 服务未运行");
                    Toast.makeText(owner, msg, Toast.LENGTH_LONG).show();
                    enterConnectedNextFlow();
                });
            });
        }
    }

    private void connectAndProceedWithToast(RelayStore.HostProfile candidate) {
        PairAttempt attempt = new PairAttempt();
        if (candidate == null || !sameBinding(candidate, attempt.original)) return;
        PetOverlayService.refreshConfig(owner);
        attempt.verify(candidate, null, () -> true);
    }

    private void enterConnectedNextFlow() {
        PetOverlayService.refreshConfig(owner);
        // V5 has its own target picker. Pairing alone must not launch a console or web chat.
        if (V5Stage.enabled(owner) && owner instanceof MainActivity) {
            ((MainActivity)owner).selectPage(CompanionNavigation.HOME);
            return;
        }
        String roleId = pet.role().isEmpty() ? "gpt" : pet.role();
        if (PetOverlayService.isRunning()) {
            PetOverlayService.expand(owner);
        } else if (Settings.canDrawOverlays(owner)) {
            PetOverlayService.start(owner, roleId, true);
        } else if (chat != null) {
            chat.run();
        }
    }

    /** AirDrop-style zero-terminal Wi-Fi pairing: triggers native Mac approval popup and polls once approved. */
    private void showInteractivePairDialog(LanDiscovery.DiscoveredMac mac,
                                           java.util.function.Consumer<RelayStore.HostProfile> onPaired) {
        LinearLayout box = new LinearLayout(owner);
        box.setOrientation(LinearLayout.VERTICAL);
        pad(box, 20, 12);

        box.addView(text(owner, "电脑局域网地址：" + mac.httpsUrl(), 12, INK, false));
        box.addView(text(owner, "证书指纹：" + mac.shortPin(), 12, GREEN, false));

        LinearLayout.LayoutParams top10 = new LinearLayout.LayoutParams(-1, -2);
        top10.topMargin = dp(owner, 10);

        LinearLayout codeCard = new LinearLayout(owner);
        codeCard.setOrientation(LinearLayout.VERTICAL);
        codeCard.setGravity(Gravity.CENTER_HORIZONTAL);
        codeCard.setBackground(surface(owner, MINT, 14, false));
        pad(codeCard, 12, 14);
        codeCard.addView(text(owner, "6 位安全核对码", 12, MUTED, true));
        TextView codeDisplay = text(owner, "", 30, GREEN, true);
        codeCard.setVisibility(View.GONE);
        codeDisplay.setGravity(Gravity.CENTER);
        codeCard.addView(codeDisplay);
        box.addView(codeCard, top10);

        TextView statusText = text(owner, "正在等待电脑返回核对码…", 13, INK, false);
        box.addView(statusText, top10);

        Button fallbackBtn = button(owner, "改用 6 位码手动配对（备选）", WHITE, MUTED, true);
        box.addView(fallbackBtn, top10);

        AlertDialog pairDialog = new AlertDialog.Builder(owner)
                .setTitle("一键配对 · " + mac.hostName)
                .setView(box)
                .setNegativeButton("取消", null)
                .setPositiveButton("重新发送请求", null)
                .create();

        final java.util.concurrent.atomic.AtomicBoolean closed = new java.util.concurrent.atomic.AtomicBoolean(false);
        final String[] activeReqId = {""};
        final String[] activeSecret = {""};
        final Thread[] pollThreadRef = {null};

        Runnable cancelPendingOnMac = () -> {
            String rid = activeReqId[0];
            String sec = activeSecret[0];
            activeReqId[0] = "";
            activeSecret[0] = "";
            if (!tester.isShutdown() && !rid.isEmpty() && !sec.isEmpty()) {
                tester.execute(() -> RelayClient.cancelInteractivePairing(mac.httpsUrl(), mac.certSha256, rid, sec));
            }
        };

        // UI only. A delayed poll must not keep an expired code visible.
        class PairNotice implements PairCountdown {
            long deadline;
            PairAttempt attempt;

            @Override public void clear() {
                if (visiblePairCode == this) visiblePairCode = null;
                timer.removeCallbacks(this);
                codeDisplay.setText("");
                codeCard.setVisibility(View.GONE);
            }

            void pending(long expiresAt) {
                deadline = Math.min(deadline, expiresAt);
                visiblePairCode = this;
                run();
            }

            @Override public void run() {
                if (visiblePairCode != this || closed.get() || !attempt.open(pairDialog)) {
                    clear();
                    return;
                }
                long ms = deadline - SystemClock.elapsedRealtime();
                if (ms <= 0) {
                    clear();
                    statusText.setText("核对码已过期，正在等待配对结果。可取消后重选电脑。");
                    return;
                }
                timer.removeCallbacks(this);
                timer.postDelayed(this, ms);
                statusText.setText("请核对电脑名称和两端的 6 位数字，仅在两者都一致时允许连接。"
                        + "若电脑未弹窗，请取消后重选电脑。（剩余 " + ((ms + 999) / 1000) + " 秒）");
                statusText.setTextColor(INK);
            }

            void fail(String message) {
                clear();
                statusText.setText(message);
                statusText.setTextColor(0xFFB91C1C);
                Button retry = pairDialog.getButton(AlertDialog.BUTTON_POSITIVE);
                if (retry != null) retry.setEnabled(true);
            }
        }
        PairNotice notice = new PairNotice();

        final Runnable[] startRequestRef = new Runnable[1];
        startRequestRef[0] = () -> {
            PairAttempt attempt = new PairAttempt();
            Button retryBtn = pairDialog.getButton(AlertDialog.BUTTON_POSITIVE);
            if (retryBtn != null) retryBtn.setEnabled(false);
            notice.clear();
            statusText.setText("正在等待 " + mac.hostName + " 返回核对码…");
            statusText.setTextColor(MUTED);

            Thread worker = new Thread(() -> {
                try {
                    String deviceLabel = (Build.MANUFACTURER == null ? "" : (Build.MANUFACTURER + " "))
                            + (Build.MODEL == null ? "Android" : Build.MODEL);
                    RelayClient.PairRequestResult req = RelayClient.requestInteractivePairing(
                            mac.httpsUrl(), mac.certSha256, deviceLabel.trim());
                    if (closed.get()) {
                        RelayClient.cancelInteractivePairing(mac.httpsUrl(), mac.certSha256, req.requestId, req.claimSecret);
                        return;
                    }
                    String expectedId = checkedDevice(mac.deviceId, req.deviceId);
                    activeReqId[0] = req.requestId;
                    activeSecret[0] = req.claimSecret;
                    long expiresAt = SystemClock.elapsedRealtime() + req.expiresInSeconds * 1000L;
                    owner.runOnUiThread(() -> {
                        if (closed.get() || !attempt.open(pairDialog)) return;
                        if (req.expiresInSeconds <= 0) {
                            notice.fail("核对码已过期，请重新发送请求");
                            return;
                        }
                        notice.attempt = attempt;
                        notice.deadline = expiresAt;
                        codeDisplay.setText(req.formattedVerifyCode());
                        codeCard.setVisibility(View.VISIBLE);
                        notice.pending(expiresAt);
                    });
                    if (req.expiresInSeconds <= 0) return;

                    while (!closed.get()) {
                        try {
                            Thread.sleep(1100L);
                        } catch (InterruptedException ie) {
                            return;
                        }
                        if (closed.get()) return;
                        RelayClient.PairPollResult poll = RelayClient.pollInteractivePairing(
                                mac.httpsUrl(), mac.certSha256, req.requestId, req.claimSecret);
                        if ("pending".equals(poll.status)) {
                            // Older relays omit the countdown. Keep the existing deadline.
                            long until = poll.remainingSeconds == -1 ? expiresAt
                                    : SystemClock.elapsedRealtime() + poll.remainingSeconds * 1000L;
                            owner.runOnUiThread(() -> {
                                if (closed.get() || !attempt.open(pairDialog)) return;
                                if (poll.remainingSeconds == 0) notice.fail("核对码已过期，请重新发送请求");
                                else notice.pending(until);
                            });
                            if (poll.remainingSeconds == 0) return;
                            continue;
                        }
                        activeReqId[0] = "";
                        activeSecret[0] = "";
                        if ("approved".equals(poll.status) && poll.pairResult != null) {
                            owner.runOnUiThread(() -> {
                                if (closed.get() || !attempt.open(pairDialog)) return;
                                notice.clear();
                                statusText.setText("已获允许，正在核验电脑身份…");
                                attempt.accept(pairDialog, mac, expectedId, poll.pairResult, onPaired);
                            });
                            return;
                        }
                        String msg = "expired".equals(poll.status) ? "核对码已过期，请重新发送请求"
                                : "电脑未批准本次配对。若未弹窗，请取消后重选电脑或改用手动配对。";
                        owner.runOnUiThread(() -> {
                            if (closed.get() || !attempt.open(pairDialog)) return;
                            notice.fail(msg);
                        });
                        return;
                    }
                } catch (RelayClient.RelayException re) {
                    if (closed.get()) return;
                    if (re.statusCode == 501 || "INTERACTIVE_PAIR_UNAVAILABLE".equals(re.code)) {
                        owner.runOnUiThread(() -> {
                            if (closed.get() || !attempt.open(pairDialog)) return;
                            closed.set(true);
                            pairDialog.dismiss();
                            Toast.makeText(owner, "当前主机不支持弹窗授权，已切换 6 位码配对", Toast.LENGTH_SHORT).show();
                            showSixDigitPairDialog(mac, onPaired);
                        });
                        return;
                    }
                    owner.runOnUiThread(() -> {
                        if (closed.get() || !attempt.open(pairDialog)) return;
                        notice.fail(re.statusCode == 429 ? "请求过于频繁或电脑正忙，请稍后重试"
                                : "配对请求失败，请取消后重选电脑或重试");
                    });
                } catch (Exception e) {
                    if (closed.get()) return;
                    owner.runOnUiThread(() -> {
                        if (closed.get() || !attempt.open(pairDialog)) return;
                        notice.fail("连接中断，请核对所选电脑和网络后重试");
                    });
                }
            }, "kw-pair-poll");
            worker.setDaemon(true);
            pollThreadRef[0] = worker;
            worker.start();
        };

        fallbackBtn.setOnClickListener(v -> {
            closed.set(true);
            if (pollThreadRef[0] != null) pollThreadRef[0].interrupt();
            cancelPendingOnMac.run();
            pairDialog.dismiss();
            showSixDigitPairDialog(mac, onPaired);
        });

        pairDialog.setOnShowListener(d -> {
            Button retryBtn = pairDialog.getButton(AlertDialog.BUTTON_POSITIVE);
            retryBtn.setOnClickListener(v -> {
                if (pollThreadRef[0] != null) pollThreadRef[0].interrupt();
                cancelPendingOnMac.run();
                startRequestRef[0].run();
            });
            startRequestRef[0].run();
        });

        pairDialog.setOnDismissListener(d -> {
            notice.clear();
            closed.set(true);
            if (pollThreadRef[0] != null) pollThreadRef[0].interrupt();
            cancelPendingOnMac.run();
        });

        pairDialog.show();
    }

    private void showSixDigitPairDialog(LanDiscovery.DiscoveredMac mac,
                                        java.util.function.Consumer<RelayStore.HostProfile> onPaired) {
        LinearLayout box = new LinearLayout(owner);
        box.setOrientation(LinearLayout.VERTICAL);
        pad(box, 20, 10);

        box.addView(text(owner, "电脑局域网地址：" + mac.httpsUrl(), 12, INK, false));
        box.addView(text(owner, "证书指纹：" + mac.shortPin(), 12, GREEN, false));
        LinearLayout.LayoutParams top8 = new LinearLayout.LayoutParams(-1, -2);
        top8.topMargin = dp(owner, 8);
        box.addView(text(owner,
                "在 Mac 终端执行：\nnode apps/mobile-relay/src/cli.cjs pair\n然后输入显示的 6 位数字配对码（2 分钟内一次有效）：",
                12, MUTED, false), top8);

        EditText codeInput = styledInput("例如 482913", InputType.TYPE_CLASS_NUMBER);
        codeInput.setGravity(Gravity.CENTER);
        codeInput.setTextSize(22);
        codeInput.setFilters(new InputFilter[]{new InputFilter.LengthFilter(6)});
        box.addView(codeInput, top8);

        TextView pairStatus = text(owner, "", 12, MUTED, false);
        pairStatus.setVisibility(View.GONE);
        box.addView(pairStatus, top8);

        AlertDialog pairDialog = new AlertDialog.Builder(owner)
                .setTitle("Wi-Fi 直连配对 · " + mac.hostName)
                .setView(box)
                .setNegativeButton("取消", null)
                .setPositiveButton("立即配对并连接", null)
                .create();

        pairDialog.setOnShowListener(d -> {
            Button okBtn = pairDialog.getButton(AlertDialog.BUTTON_POSITIVE);
            okBtn.setOnClickListener(v -> {
                String code = codeInput.getText().toString().replaceAll("\\s+", "");
                if (!code.matches("\\d{6}")) {
                    codeInput.setError("请输入 6 位数字");
                    return;
                }
                PairAttempt attempt = new PairAttempt();
                okBtn.setEnabled(false);
                pairStatus.setText("正在通过 SHA-256 固定证书 TLS 验证 6 位码…");
                pairStatus.setTextColor(MUTED);
                pairStatus.setVisibility(View.VISIBLE);

                tester.execute(() -> {
                    try {
                        RelayClient.PairResult result = RelayClient.claimPairing(
                                mac.httpsUrl(), mac.certSha256, code, Build.MODEL);
                        owner.runOnUiThread(() -> attempt.accept(pairDialog, mac, mac.deviceId, result, onPaired));
                    } catch (Exception e) {
                        owner.runOnUiThread(() -> {
                            if (!attempt.open(pairDialog)) return;
                            okBtn.setEnabled(true);
                            pairStatus.setText("配对失败：" + (e.getMessage() == null ? "请确认手机与 Mac 在同一 Wi-Fi" : e.getMessage()));
                            pairStatus.setTextColor(0xFFB91C1C);
                        });
                    }
                });
            });
        });
        pairDialog.show();
    }

    private EditText styledInput(String hint, int inputType) {
        EditText edit = new EditText(owner);
        edit.setHint(hint);
        edit.setInputType(inputType);
        edit.setSingleLine(true);
        if ((inputType & InputType.TYPE_TEXT_VARIATION_PASSWORD) == InputType.TYPE_TEXT_VARIATION_PASSWORD) {
            edit.setTransformationMethod(PasswordTransformationMethod.getInstance());
        }
        edit.setTextSize(14);
        edit.setTextColor(INK);
        edit.setHintTextColor(MUTED);
        edit.setBackground(surface(owner, WHITE, 10, true));
        pad(edit, 10, 8);
        return edit;
    }

    void night() {
        if (local != null) return;
        if (owner instanceof MainActivity && ((MainActivity)owner).blocksStandby()) {
            Toast.makeText(owner, "请先结束通话或完成当前操作", Toast.LENGTH_SHORT).show();
            return;
        }
        CompanionPicker.Role role = CompanionPicker.Role.find(pet.role());
        if (role == null || !owner.hasWindowFocus() || owner.isFinishing()) return;
        InputMethodManager imm = owner.getSystemService(InputMethodManager.class);
        if (imm != null) imm.hideSoftInputFromWindow(root.getWindowToken(), 0);
        PetAnimView standbyPet = new PetAnimView(owner, pet.cache());
        standbyPet.setRole(role.id);
        standbyPet.setState(PetState.SLEEPING);
        standbyPet.setContentDescription("与" + role.name + "聊天");
        standbyPet.setFocusable(true);
        int size = dp(owner, PET_SIZE_DP);
        local = standbyPet;
        root.getChildAt(0).setVisibility(View.GONE);
        standbyPet.setOnClickListener(v -> restoreLocal());
        LinearLayout night = new LinearLayout(owner);
        nightView = night;
        night.setBackgroundResource(R.drawable.v5_night);
        night.setOrientation(LinearLayout.VERTICAL);
        night.setGravity(Gravity.CENTER);
        night.addView(standbyPet, new LinearLayout.LayoutParams(size, size));
        Button exit = button(owner, "退出夜间待命", WHITE, GREEN, false);
        exit.setOnClickListener(v -> restoreLocal(false));
        night.addView(exit);
        root.addView(night);
    }

    boolean restoreLocal() { return restoreLocal(true); }
    private boolean restoreLocal(boolean openChat) {
        if (local == null) return false;
        local.destroy();
        root.removeView(nightView);
        nightView = null;
        local = null;
        root.getChildAt(0).setVisibility(View.VISIBLE);
        if (openChat) chat.run();
        else if (owner instanceof MainActivity) ((MainActivity)owner).selectPage(CompanionNavigation.HOME);
        return true;
    }

    void foreground() {
        // Handler delays pause during deep sleep. Recheck the elapsed deadline before display.
        if (visiblePairCode != null) visiblePairCode.run();
        // Keep persistent PetOverlayService alive if the user explicitly enabled it.
        if (pendingOverlayPermissionReturn) {
            pendingOverlayPermissionReturn = false;
            if (Settings.canDrawOverlays(owner) && !PetOverlayService.isRunning()) {
                continueOverlayStart();
            } else fromStage = false;
        }
    }

    void close() {
        connectionEpoch++;
        if (visiblePairCode != null) visiblePairCode.clear();
        if (settingsDialog != null) settingsDialog.dismiss();
        if (local != null) {
            local.destroy();
            local = null;
        }
        tester.shutdownNow();
    }
}
