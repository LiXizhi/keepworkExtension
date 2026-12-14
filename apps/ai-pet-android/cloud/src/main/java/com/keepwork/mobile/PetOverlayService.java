package com.keepwork.mobile;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.content.res.Configuration;
import android.graphics.PixelFormat;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.provider.Settings;
import android.util.Log;
import android.view.Display;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import static com.keepwork.mobile.PhoneUi.GREEN;
import static com.keepwork.mobile.PhoneUi.INK;
import static com.keepwork.mobile.PhoneUi.MINT;
import static com.keepwork.mobile.PhoneUi.PAPER;
import static com.keepwork.mobile.PhoneUi.WHITE;
import static com.keepwork.mobile.PhoneUi.dp;
import static com.keepwork.mobile.PhoneUi.pad;
import static com.keepwork.mobile.PhoneUi.surface;
import static com.keepwork.mobile.PhoneUi.text;

/**
 * Foreground specialUse service owning the cross-app Feiyu AI Pet floating overlay,
 * expandable interactive agent console, approval peek bubble, and mobile-relay stream.
 */
public final class PetOverlayService extends Service {
    static final String ACTION_START = "com.keepwork.mobile.OVERLAY_START";
    static final String ACTION_STOP = "com.keepwork.mobile.OVERLAY_STOP";
    static final String ACTION_EXPAND = "com.keepwork.mobile.OVERLAY_EXPAND";
    static final String ACTION_OPEN_VOICE = "com.keepwork.mobile.OVERLAY_OPEN_VOICE";
    static final String ACTION_SYNC_ROLE = "com.keepwork.mobile.OVERLAY_SYNC_ROLE";
    static final String ACTION_REFRESH = "com.keepwork.mobile.OVERLAY_REFRESH";
    static final String EXTRA_ADMISSION = "admission";
    static final String EXTRA_ROLE = "role";

    static final class LiveState {
        final String roleId;
        final String hostLabel;
        final String backendId;
        final String workspaceId;
        final String workspaceName;
        final boolean hostConfigured;
        final boolean daemonOnline;
        final boolean backendReady;
        final boolean submitting;
        final String statusMessage;
        final RelayClient.SessionSnapshot snapshot;

        LiveState(String roleId, String hostLabel, String backendId, String workspaceId,
                  String workspaceName, boolean hostConfigured, boolean daemonOnline,
                  boolean backendReady, boolean submitting, String statusMessage,
                  RelayClient.SessionSnapshot snapshot) {
            this.roleId = roleId;
            this.hostLabel = hostLabel;
            this.backendId = backendId;
            this.workspaceId = workspaceId;
            this.workspaceName = workspaceName;
            this.hostConfigured = hostConfigured;
            this.daemonOnline = daemonOnline;
            this.backendReady = backendReady;
            this.submitting = submitting;
            this.statusMessage = statusMessage;
            this.snapshot = snapshot;
        }
    }

    interface StateListener {
        void onState(LiveState state);
    }

    private static final String TAG = "PetOverlayService";
    private static final String CHANNEL_ONGOING = "pet-overlay";
    private static final String CHANNEL_APPROVAL = "pet-approval";
    private static final int NOTIF_ONGOING = 51;
    private static final int NOTIF_APPROVAL = 52;

    static final OverlayDragHelper.StartGate GATE = new OverlayDragHelper.StartGate();
    private static volatile boolean running;
    private static volatile PetOverlayService activeInstance;
    private static final java.util.concurrent.CopyOnWriteArrayList<StateListener> STATE_LISTENERS =
            new java.util.concurrent.CopyOnWriteArrayList<>();
    private static final java.util.concurrent.CopyOnWriteArrayList<Runnable> RUNNING_LISTENERS =
            new java.util.concurrent.CopyOnWriteArrayList<>();

    private enum Mode { COLLAPSED, EXPANDED, ROLE_STRIP }

    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService net = Executors.newSingleThreadExecutor();
    private Context uiContext;
    private WindowManager windows;
    private DisplayManager displays;
    private int displayId = -1;
    private SceneCache sceneCache;
    private RelayStore relayStore;
    private SharedPreferences petPrefs;

    private Mode mode = Mode.COLLAPSED;
    private boolean ending;
    private boolean submitting;
    private boolean voiceListening;
    private boolean voiceSpeaking;
    private String roleId = "gpt";
    private String activeBackend = "codex";
    private String activeWorkspaceId = "";
    private String statusMessage = "";
    private String lastNotifiedApprovalId = "";
    private RelayClient.Handshake handshake;
    private List<RelayClient.SessionSummary> remoteSessions = java.util.Collections.emptyList();
    private RelayClient.SessionSnapshot snapshot;
    private RelayClient.StreamHandle streamHandle;
    private final SessionProgress progress = new SessionProgress();
    // A slow native history lookup must not hold up approvals or interrupts.
    private final ExecutorService syncNet = Executors.newSingleThreadExecutor();
    private boolean syncing;
    private boolean disconnected;
    private String stopAcknowledgedFor = "";
    private final java.util.List<RelayClient.MacApproval> macApprovals = new java.util.ArrayList<>();
    private byte[] latestMacScreenshot;
    private boolean macControlPaused;

    static void addMacApprovalFromVoice(RelayClient.MacApproval approval) {
        PetOverlayService svc = activeInstance;
        if (svc == null || approval == null) return;
        svc.main.post(() -> {
            if (svc.ending) return;
            for (RelayClient.MacApproval existing : svc.macApprovals) {
                if (existing.id.equals(approval.id)) return;
            }
            svc.macApprovals.add(0, approval);
            svc.statusMessage = "等待确认 Mac 操控：" + approval.title;
            svc.refreshPanelUi();
        });
    }

    static void setMacScreenshotFromVoice(String imageBase64) {
        PetOverlayService svc = activeInstance;
        if (svc == null || imageBase64 == null || imageBase64.isEmpty()) return;
        try {
            byte[] decoded = android.util.Base64.decode(imageBase64, android.util.Base64.DEFAULT);
            svc.main.post(() -> {
                if (svc.ending) return;
                svc.latestMacScreenshot = decoded;
                svc.refreshPanelUi();
            });
        } catch (Exception ignored) {
        }
    }

    static void respondAnswersFromUi(String pendingId, java.util.Map<String, String> answers) {
        PetOverlayService svc = activeInstance;
        if (svc == null || pendingId == null || pendingId.isEmpty() || answers == null || answers.isEmpty()) return;
        svc.main.post(() -> {
            if (!svc.ending) svc.respondAnswers(pendingId, answers);
        });
    }

    private OverlayPetView petView;
    private WindowManager.LayoutParams petParams;
    private OverlayDragHelper dragHelper;
    private OverlayPanelView panelView;
    private WindowManager.LayoutParams panelParams;
    private View roleStripView;
    private View approvalPeekView;
    private VoiceSessionController inlineVoice;
    private int inlineAutoSendRemaining;
    private String lastSpokenAssistantId = "";

    private final Runnable inlineAutoSendTick = new Runnable() {
        @Override public void run() {
            if (ending || panelView == null || !panelView.isVoiceDeckVisible()) return;
            if (inlineAutoSendRemaining <= 0) {
                cancelInlineAutoSend(false);
                dispatchInlineVoiceDraft();
                return;
            }
            panelView.setAutoSendCountdown(inlineAutoSendRemaining);
            inlineAutoSendRemaining--;
            main.postDelayed(this, 1000L);
        }
    };

    private final Runnable hidePeekTask = this::removeApprovalPeek;
    private final Runnable clearDoneBadgeTask = () -> {
        if (petView != null && (snapshot == null || (!snapshot.isActive() && snapshot.pending.isEmpty()))) {
            petView.setBadge(OverlayPetView.BADGE_IDLE, 0);
        }
    };
    private final Runnable returnToIdleTask = () -> {
        if (petView != null && !voiceListening && !voiceSpeaking
                && (snapshot == null || (!snapshot.isActive() && snapshot.pending.isEmpty()))) {
            petView.setPetState(PetState.IDLE);
        }
    };

    private final DisplayManager.DisplayListener displayListener = new DisplayManager.DisplayListener() {
        @Override public void onDisplayAdded(int id) {}
        @Override public void onDisplayChanged(int id) {}
        @Override public void onDisplayRemoved(int id) { if (id == displayId) shutdown(); }
    };

    private final Runnable watchdog = new Runnable() {
        @Override public void run() {
            if (ending) return;
            if (!Settings.canDrawOverlays(PetOverlayService.this)) {
                Log.w(TAG, "SYSTEM_ALERT_WINDOW revoked; shutting down overlay service");
                shutdown();
                return;
            }
            main.postDelayed(this, 1000L);
        }
    };

    static boolean isRunning() {
        return running;
    }

    static void addRunningListener(Runnable listener) {
        if (listener != null) RUNNING_LISTENERS.addIfAbsent(listener);
    }

    static void removeRunningListener(Runnable listener) {
        if (listener != null) RUNNING_LISTENERS.remove(listener);
    }

    private void notifyRunningListeners() {
        for (Runnable listener : RUNNING_LISTENERS) {
            try {
                listener.run();
            } catch (RuntimeException ignored) {
            }
        }
    }

    static boolean notificationsAllowed(Context context) {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        if (manager == null || !manager.areNotificationsEnabled()) return false;
        NotificationChannel ch = manager.getNotificationChannel(CHANNEL_ONGOING);
        return ch == null || ch.getImportance() != NotificationManager.IMPORTANCE_NONE;
    }

    static boolean start(Context context, String roleId, boolean expand) {
        if (!Settings.canDrawOverlays(context)) return false;
        Intent intent = new Intent(context, PetOverlayService.class)
                .setAction(ACTION_START)
                .putExtra(EXTRA_ADMISSION, GATE.issue())
                .putExtra(EXTRA_ROLE, roleId == null ? "" : roleId)
                .putExtra("expand", expand);
        context.startForegroundService(intent);
        return true;
    }

    static void stop(Context context) {
        GATE.cancel();
        if (!running) return;
        context.startService(new Intent(context, PetOverlayService.class).setAction(ACTION_STOP));
    }

    static void syncRole(Context context, String roleId) {
        if (!running || roleId == null || roleId.isEmpty()) return;
        context.startService(new Intent(context, PetOverlayService.class)
                .setAction(ACTION_SYNC_ROLE)
                .putExtra(EXTRA_ROLE, roleId));
    }

    static void refreshConfig(Context context) {
        if (!running) return;
        context.startService(new Intent(context, PetOverlayService.class).setAction(ACTION_REFRESH));
    }

    static void expand(Context context) {
        if (!running) return;
        context.startService(new Intent(context, PetOverlayService.class).setAction(ACTION_EXPAND));
    }

    static void setVoiceSheetOpen(boolean open) {
        PetOverlayService svc = activeInstance;
        if (svc != null) {
            svc.main.post(() -> {
                if (svc.ending || svc.petView == null) return;
                if (open) {
                    svc.petView.setVisibility(View.GONE);
                    svc.petView.setAnimVisible(false);
                } else if (svc.mode == Mode.COLLAPSED) {
                    svc.petView.setVisibility(View.VISIBLE);
                    svc.petView.setAnimVisible(true);
                }
            });
        }
    }

    static void addStateListener(StateListener listener) {
        if (listener == null) return;
        STATE_LISTENERS.addIfAbsent(listener);
        PetOverlayService svc = activeInstance;
        if (svc != null) {
            svc.main.post(() -> listener.onState(svc.buildLiveState()));
        }
    }

    static void removeStateListener(StateListener listener) {
        if (listener != null) STATE_LISTENERS.remove(listener);
    }

    static LiveState currentLiveState() {
        PetOverlayService svc = activeInstance;
        return svc != null ? svc.buildLiveState() : null;
    }

    static void setVoiceListening(boolean listening) {
        setVoiceState(listening, false);
    }

    static void setVoiceState(boolean listening, boolean speaking) {
        PetOverlayService svc = activeInstance;
        if (svc != null) {
            svc.main.post(() -> svc.applyVoiceState(listening, speaking));
        }
    }

    static void setVoiceLevel(float normalizedLevel) {
        PetOverlayService svc = activeInstance;
        if (svc != null) {
            svc.main.post(() -> {
                if (!svc.ending && svc.petView != null) svc.petView.setVoiceLevel(normalizedLevel);
            });
        }
    }

    static boolean submitTaskFromVoice(String textValue) {
        PetOverlayService svc = activeInstance;
        if (svc == null || textValue == null || textValue.trim().isEmpty()) return false;
        svc.main.post(() -> svc.submitTask(textValue.trim(), "voice"));
        return true;
    }

    static void interruptFromUi() {
        PetOverlayService svc = activeInstance;
        if (svc != null) svc.main.post(svc::interruptActiveSession);
    }

    static void respondApprovalFromUi(String pendingId, String decision) {
        PetOverlayService svc = activeInstance;
        if (svc != null) svc.main.post(() -> svc.respondApproval(pendingId, decision));
    }

    static void openVoiceSheet(Context context) {
        Intent launch = new Intent(context, VoiceInputActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        context.startActivity(launch);
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public void onCreate() {
        super.onCreate();
        relayStore = new RelayStore(this);
        petPrefs = getSharedPreferences("working-pet", MODE_PRIVATE);
        String savedRole = petPrefs.getString("role", "gpt");
        roleId = CompanionPicker.Role.find(savedRole) != null ? savedRole : "gpt";
        try {
            sceneCache = SceneCache.shared(this);
        } catch (Exception ignored) {
            sceneCache = null;
        }
        try {
            displays = getSystemService(DisplayManager.class);
            Display display = displays != null ? displays.getDisplay(Display.DEFAULT_DISPLAY) : null;
            if (display == null) { shutdown(); return; }
            displayId = display.getDisplayId();
            if (Build.VERSION.SDK_INT >= 30) {
                uiContext = createDisplayContext(display)
                        .createWindowContext(WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY, null);
            } else {
                uiContext = this;
            }
            windows = uiContext.getSystemService(WindowManager.class);
            if (windows == null) { shutdown(); return; }
            displays.registerDisplayListener(displayListener, main);
        } catch (RuntimeException e) {
            Log.w(TAG, "Failed to initialize overlay window context", e);
            shutdown();
        }
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        String action = intent == null ? null : intent.getAction();
        if (ACTION_STOP.equals(action)) {
            GATE.cancel();
            shutdown();
            return START_NOT_STICKY;
        }
        if (ACTION_SYNC_ROLE.equals(action) && running) {
            String nextRole = intent.getStringExtra(EXTRA_ROLE);
            if (CompanionPicker.Role.find(nextRole) != null) applyRoleSelection(nextRole);
            return START_NOT_STICKY;
        }
        if (ACTION_REFRESH.equals(action) && running) {
            performHandshake();
            return START_NOT_STICKY;
        }
        if (ACTION_EXPAND.equals(action) && running) {
            showExpandedPanel();
            return START_NOT_STICKY;
        }
        if (ACTION_OPEN_VOICE.equals(action) && running) {
            if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
                showExpandedPanel();
                toggleInlineVoiceDeck(true);
            } else {
                collapseToPet();
                openVoiceSheet(this);
            }
            return START_NOT_STICKY;
        }

        if (!ACTION_START.equals(action) || !GATE.consume(intent.getStringExtra(EXTRA_ADMISSION))) {
            // Never resurrect a killed overlay service from OS-redelivered intents.
            if (!running) shutdown();
            return START_NOT_STICKY;
        }
        if (ending || windows == null || !Settings.canDrawOverlays(this)) {
            shutdown();
            return START_NOT_STICKY;
        }

        String requestedRole = intent.getStringExtra(EXTRA_ROLE);
        if (CompanionPicker.Role.find(requestedRole) != null) {
            roleId = requestedRole;
            petPrefs.edit().putString("role", roleId).apply();
        }
        boolean startExpanded = intent.getBooleanExtra("expand", false);

        try {
            ensureChannels();
            Notification notif = buildOngoingNotification();
            if (Build.VERSION.SDK_INT >= 34) {
                startForeground(NOTIF_ONGOING, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
            } else {
                startForeground(NOTIF_ONGOING, notif);
            }
            running = true;
            activeInstance = this;
            attachPetWindow();
            notifyRunningListeners();
            if (startExpanded) showExpandedPanel();
            main.removeCallbacks(watchdog);
            main.postDelayed(watchdog, 1000L);
            performHandshake();
        } catch (RuntimeException e) {
            Log.w(TAG, "Failed to start foreground overlay service", e);
            shutdown();
        }
        return START_NOT_STICKY;
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        if (ending || windows == null) return;
        if (petView != null && petParams != null && dragHelper != null) {
            OverlayDragHelper.Bounds b = dragHelper.safeBounds();
            petParams.x = b.clampX(petParams.x);
            petParams.y = b.clampY(petParams.y);
            safeUpdateLayout(petView, petParams);
        }
        if (panelView != null && panelParams != null) {
            panelParams.width = Math.min(dp(uiContext, 380),
                    uiContext.getResources().getDisplayMetrics().widthPixels - dp(uiContext, 20));
            safeUpdateLayout(panelView, panelParams);
        }
    }

    private void attachPetWindow() {
        if (petView != null) {
            petView.setRole(roleId);
            return;
        }
        int size = dp(uiContext, OverlayPetView.SIZE_DP);
        petParams = new WindowManager.LayoutParams(
                size,
                size,
                WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL,
                PixelFormat.TRANSLUCENT);
        petParams.gravity = Gravity.TOP | Gravity.START;
        petParams.setTitle("白饭军团 AI 桌宠");

        petView = new OverlayPetView(uiContext, sceneCache);
        petView.setRole(roleId);
        petView.setStatusListener(note -> {
            if (!ending && note != null && !note.isEmpty()) {
                statusMessage = note;
                refreshPanelUi();
            }
        });

        dragHelper = new OverlayDragHelper(uiContext, windows, petParams, size, size, new OverlayDragHelper.Callbacks() {
            @Override public void onMove(int x, int y) {
                removeApprovalPeek();
                safeUpdateLayout(petView, petParams);
            }
            @Override public void onDragDelta(float dxPx) {
                if (petView != null) petView.onDragMove(dxPx);
            }
            @Override public void onDragEnd(int finalX, int finalY) {
                relayStore.saveOverlayPosition(finalX, finalY);
                safeUpdateLayout(petView, petParams);
                if (petView != null) petView.onDragEnd();
            }
            @Override public void onTap() {
                if (petView != null) petView.playTapBounce();
                showExpandedPanel();
            }
            @Override public void onLongPress() {
                showRoleStrip();
            }
        });

        OverlayDragHelper.Bounds b = dragHelper.safeBounds();
        int initialX = relayStore.hasSavedOverlayPosition() ? relayStore.overlayX(b.right) : b.right;
        int initialY = relayStore.hasSavedOverlayPosition() ? relayStore.overlayY(b.top + (b.bottom - b.top) / 3)
                : (b.top + (b.bottom - b.top) / 3);
        petParams.x = b.clampX(initialX);
        petParams.y = b.clampY(initialY);

        petView.setOnTouchListener(dragHelper.listener());
        windows.addView(petView, petParams);
        mode = Mode.COLLAPSED;
    }

    private void showExpandedPanel() {
        removeRoleStrip();
        removeApprovalPeek();
        if (panelView != null) {
            refreshPanelUi();
            return;
        }
        if (petView != null) {
            petView.setVisibility(View.GONE);
            petView.setAnimVisible(false);
        }
        panelView = new OverlayPanelView(uiContext, new OverlayPanelView.Actions() {
            @Override public void onSelectRole(String nextRole) { applyRoleSelection(nextRole); }
            @Override public void onSelectHost(String hostId) {
                relayStore.setActiveHost(hostId);
                closeStream();
                snapshot = null;
                handshake = null;
                performHandshake();
            }
            @Override public void onSelectBackend(String backendId) {
                RelayStore.HostProfile host = relayStore.activeHost();
                if (host != null) relayStore.setBackendOverride(host.id, roleId, backendId);
                activeBackend = backendId;
                statusMessage = "已切换为 " + RelayStore.backendDisplayName(backendId);
                reconnectActiveSession();
            }
            @Override public void onSelectWorkspace(String workspaceId) {
                RelayStore.HostProfile host = relayStore.activeHost();
                if (host != null) relayStore.setWorkspaceId(host.id, workspaceId);
                activeWorkspaceId = workspaceId;
                reconnectActiveSession();
            }
            @Override public void onSelectSession(RelayClient.SessionSummary summary) {
                attachRemoteSession(summary);
            }
            @Override public void onRefreshHandshake() { performHandshake(); }
            @Override public void onSyncSession() { syncActiveSession(); }
            @Override public void onSendTask(String textValue) {
                cancelInlineAutoSend(false);
                String mode = (panelView != null && panelView.isVoiceDeckVisible()) ? "voice" : "text";
                if (inlineVoice != null && inlineVoice.isListening()) {
                    inlineVoice.stopByUser("任务已派发");
                }
                submitTask(textValue, mode);
            }
            @Override public void onOpenVoice() {
                if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
                    toggleInlineVoiceDeck(false);
                } else {
                    Toast.makeText(PetOverlayService.this,
                            "需要麦克风权限：正在请求授权（如未弹出请点「主界面」并在系统权限中允许麦克风）",
                            Toast.LENGTH_LONG).show();
                    collapseToPet();
                    openVoiceSheet(PetOverlayService.this);
                }
            }
            @Override public void onToggleInlineVoiceListen() {
                toggleInlineVoiceListeningState();
            }
            @Override public void onCloseInlineVoice() {
                closeInlineVoiceDeck();
            }
            @Override public void onCancelAutoSend() {
                cancelInlineAutoSend(true);
            }
            @Override public void onSendNowFromAutoSend() {
                cancelInlineAutoSend(false);
                dispatchInlineVoiceDraft();
            }
            @Override public void onToggleVoiceContinuous(boolean enabled) {
                relayStore.setVoiceContinuous(enabled);
                if (inlineVoice != null) inlineVoice.setContinuousMode(enabled);
            }
            @Override public void onToggleVoiceAutoSend(boolean enabled) {
                relayStore.setVoiceAutoSend(enabled);
                if (!enabled) cancelInlineAutoSend(true);
            }
            @Override public void onToggleVoiceSpeakReply(boolean enabled) {
                relayStore.setVoiceSpeakReply(enabled);
                if (!enabled && inlineVoice != null) inlineVoice.stopSpeaking();
            }
            @Override public void onInterrupt() { interruptActiveSession(); }
            @Override public void onNewSession() { resetActiveSession(); }
            @Override public void onRespondApproval(String pendingId, String decision) { respondApproval(pendingId, decision); }
            @Override public void onRespondAnswers(String pendingId, java.util.Map<String, String> answers) { respondAnswers(pendingId, answers); }
            @Override public void onCaptureMacScreenshot() { captureMacScreenshot(); }
            @Override public void onRespondMacApproval(String approvalId, String decision) { respondMacApproval(approvalId, decision); }
            @Override public void onEmergencyStopMac() { emergencyStopMac(); }
            @Override public void onResumeMacControl() { resumeMacControl(); }
            @Override public void onDismissMacScreenshot() {
                latestMacScreenshot = null;
                refreshPanelUi();
            }
            @Override public void onOpenMainApp(boolean openRemoteSettings) {
                collapseToPet();
                Intent launch = new Intent(PetOverlayService.this, MainActivity.class)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_REORDER_TO_FRONT | Intent.FLAG_ACTIVITY_SINGLE_TOP)
                        .putExtra("openRemoteSettings", openRemoteSettings);
                startActivity(launch);
            }
            @Override public void onCollapse() { collapseToPet(); }
            @Override public void onStopOverlay() {
                GATE.cancel();
                shutdown();
            }
        });

        int width = Math.min(dp(uiContext, 380), uiContext.getResources().getDisplayMetrics().widthPixels - dp(uiContext, 20));
        WindowManager.LayoutParams lp = new WindowManager.LayoutParams(
                width,
                WindowManager.LayoutParams.WRAP_CONTENT,
                WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
                WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL,
                PixelFormat.TRANSLUCENT);
        lp.gravity = Gravity.CENTER_HORIZONTAL | Gravity.BOTTOM;
        lp.y = dp(uiContext, 24);
        lp.softInputMode = WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE;
        lp.setTitle("白饭军团面板");
        panelView.setOnTouchListener((v, ev) -> {
            if (ev.getActionMasked() == MotionEvent.ACTION_OUTSIDE) {
                panelView.hideIme();
                collapseToPet();
                return true;
            }
            return false;
        });
        try {
            windows.addView(panelView, lp);
            panelParams = lp;
            mode = Mode.EXPANDED;
            refreshPanelUi();
        } catch (RuntimeException e) {
            Log.w(TAG, "Failed to attach expanded overlay panel", e);
            panelView = null;
            panelParams = null;
            collapseToPet();
        }
    }

    private void collapseToPet() {
        stopAndReleaseInlineVoice();
        removeRoleStrip();
        if (panelView != null) {
            panelView.hideIme();
            safeRemoveView(panelView);
            panelView = null;
            panelParams = null;
        }
        if (petView != null) {
            petView.setVisibility(View.VISIBLE);
            petView.setAnimVisible(true);
        }
        mode = Mode.COLLAPSED;
    }

    private void ensureInlineVoiceController() {
        if (inlineVoice != null) return;
        inlineVoice = new VoiceSessionController(this, new VoiceSessionController.Listener() {
            @Override public void onStateChanged(VoiceSessionController.State state, String message) {
                main.post(() -> {
                    if (ending) return;
                    applyVoiceState(
                            state == VoiceSessionController.State.LISTENING,
                            state == VoiceSessionController.State.SPEAKING);
                    if (panelView != null) {
                        panelView.updateVoiceState(state, message);
                    }
                });
            }

            @Override public void onPartialTranscript(String partial) {
                main.post(() -> {
                    if (!ending && panelView != null) panelView.updateVoicePartial(partial);
                });
            }

            @Override public void onFinalUtterance(String utterance) {
                main.post(() -> {
                    if (ending || panelView == null) return;
                    panelView.appendVoiceUtterance(utterance);
                    if (relayStore.voiceAutoSend() && canDispatchInlineVoiceNow()) {
                        startInlineAutoSendCountdown();
                    }
                });
            }

            @Override public void onLevelChanged(float normalizedLevel) {
                main.post(() -> {
                    if (!ending && panelView != null) panelView.updateVoiceLevel(normalizedLevel);
                });
            }
        });
        inlineVoice.setContinuousMode(relayStore.voiceContinuous());
    }

    private void toggleInlineVoiceDeck(boolean forceOpen) {
        if (panelView == null) return;
        if (!forceOpen && panelView.isVoiceDeckVisible()) {
            closeInlineVoiceDeck();
            return;
        }
        ensureInlineVoiceController();
        panelView.updateVoiceToggles(
                relayStore.voiceContinuous(),
                relayStore.voiceAutoSend(),
                relayStore.voiceSpeakReply());
        panelView.setVoiceDeckVisible(true);
        if (!inlineVoice.isSpeechServiceAvailable()) {
            panelView.updateVoiceState(VoiceSessionController.State.UNAVAILABLE,
                    "未检测到系统语音识别服务，请直接使用键盘语音输入或安装 Google 语音服务");
            return;
        }
        if (!inlineVoice.isListening()) {
            inlineVoice.startByUser();
        }
    }

    private void toggleInlineVoiceListeningState() {
        if (panelView == null) return;
        ensureInlineVoiceController();
        cancelInlineAutoSend(false);
        if (inlineVoice.state() == VoiceSessionController.State.SPEAKING) {
            inlineVoice.stopSpeaking();
            panelView.updateVoiceState(VoiceSessionController.State.IDLE, "已停止播报");
            return;
        }
        if (inlineVoice.isListening()) {
            inlineVoice.stopByUser("已暂停收音，轻点「开始说话」继续");
        } else {
            inlineVoice.startByUser();
        }
    }

    private void closeInlineVoiceDeck() {
        stopAndReleaseInlineVoice();
        if (panelView != null) {
            panelView.setVoiceDeckVisible(false);
        }
    }

    private void stopAndReleaseInlineVoice() {
        cancelInlineAutoSend(false);
        if (inlineVoice != null) {
            inlineVoice.destroy();
            inlineVoice = null;
        }
        if (voiceListening || voiceSpeaking) {
            applyVoiceState(false, false);
        }
    }

    private boolean canDispatchInlineVoiceNow() {
        RelayStore.HostProfile host = relayStore.activeHost();
        return host != null
                && handshake != null
                && handshake.daemonOnline
                && isBackendReady(activeBackend)
                && !activeWorkspaceId.isEmpty()
                && !submitting
                && (snapshot == null || !snapshot.blocksSubmission());
    }

    private void startInlineAutoSendCountdown() {
        cancelInlineAutoSend(false);
        if (inlineVoice != null) inlineVoice.setPausedForAutoSend(true);
        inlineAutoSendRemaining = 3;
        main.post(inlineAutoSendTick);
    }

    private void cancelInlineAutoSend(boolean resumeIfListening) {
        main.removeCallbacks(inlineAutoSendTick);
        inlineAutoSendRemaining = 0;
        if (panelView != null) panelView.setAutoSendCountdown(0);
        if (resumeIfListening && inlineVoice != null) {
            inlineVoice.setPausedForAutoSend(false);
        }
    }

    private void dispatchInlineVoiceDraft() {
        if (panelView == null || !canDispatchInlineVoiceNow()) return;
        String payload = panelView.currentInputText();
        if (payload.isEmpty()) return;
        panelView.clearInputText();
        if (inlineVoice != null && inlineVoice.isListening()) {
            inlineVoice.stopByUser("语音任务已派发");
        }
        submitTask(payload, "voice");
    }

    private void showRoleStrip() {
        if (mode == Mode.EXPANDED) return;
        removeApprovalPeek();
        removeRoleStrip();

        LinearLayout container = new LinearLayout(uiContext);
        container.setOrientation(LinearLayout.VERTICAL);
        container.setBackground(surface(uiContext, PAPER, 16, true));
        container.setElevation(dp(uiContext, 8));
        pad(container, 8, 6);

        HorizontalScrollView roleScroll = new HorizontalScrollView(uiContext);
        roleScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout roleRow = new LinearLayout(uiContext);
        roleRow.setGravity(Gravity.CENTER_VERTICAL);
        roleScroll.addView(roleRow);
        container.addView(roleScroll, new LinearLayout.LayoutParams(-1, -2));

        for (CompanionPicker.Role r : CompanionPicker.Role.values()) {
            boolean chosen = r.id.equals(roleId);
            Button btn = new Button(uiContext);
            btn.setText(r.name);
            btn.setTextSize(12);
            btn.setAllCaps(false);
            btn.setMinWidth(0);
            btn.setMinimumWidth(0);
            btn.setMinHeight(dp(uiContext, 34));
            btn.setTextColor(chosen ? WHITE : INK);
            btn.setBackground(surface(uiContext, chosen ? GREEN : WHITE, 10, !chosen));
            pad(btn, 10, 4);
            btn.setOnClickListener(v -> {
                removeRoleStrip();
                applyRoleSelection(r.id);
            });
            LinearLayout.LayoutParams itemLp = new LinearLayout.LayoutParams(-2, -2);
            if (roleRow.getChildCount() > 0) itemLp.setMarginStart(dp(uiContext, 6));
            roleRow.addView(btn, itemLp);
        }

        HorizontalScrollView actionScroll = new HorizontalScrollView(uiContext);
        actionScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout actionRow = new LinearLayout(uiContext);
        actionRow.setGravity(Gravity.CENTER_VERTICAL);
        actionScroll.addView(actionRow);
        LinearLayout.LayoutParams actionRowLp = new LinearLayout.LayoutParams(-1, -2);
        actionRowLp.topMargin = dp(uiContext, 6);
        container.addView(actionScroll, actionRowLp);

        addStripActionChip(actionRow, "随机动作", true, () -> {
            removeRoleStrip();
            if (petView != null) petView.playRandomShowcaseAction();
        });
        java.util.Map<String, String> actionLabels = loadActionLabelsForRole(roleId);
        PetManifestStore.DshRotationPool dshPool = sceneCache != null
                ? sceneCache.manifest().dshPoolForRole(roleId)
                : null;
        List<String> hotActions = sceneCache != null
                ? sceneCache.manifest().hotActionsForRole(roleId)
                : java.util.Arrays.asList("coding", "debugging", "research", "writing");
        int hotLimit = Math.min(hotActions.size(), 8);
        for (int i = 0; i < hotLimit; i++) {
            final String slug = hotActions.get(i);
            String label = dshPool != null ? dshPool.labelFor(slug) : slug;
            if (label.equals(slug) && actionLabels.containsKey(slug)) label = actionLabels.get(slug);
            addStripActionChip(actionRow, label, false, () -> {
                removeRoleStrip();
                if (petView != null) petView.playShowcaseAction(slug);
            });
        }
        addStripActionChip(actionRow, "开心", false, () -> {
            removeRoleStrip();
            if (petView != null) petView.playShowcasePose(PetState.HAPPY);
        });
        addStripActionChip(actionRow, "思考", false, () -> {
            removeRoleStrip();
            if (petView != null) petView.playShowcasePose(PetState.THINKING);
        });
        addStripActionChip(actionRow, "倾听", false, () -> {
            removeRoleStrip();
            if (petView != null) petView.playShowcasePose(PetState.LISTENING);
        });
        addStripActionChip(actionRow, "说话", false, () -> {
            removeRoleStrip();
            if (petView != null) petView.playShowcasePose(PetState.SPEAKING);
        });
        addStripActionChip(actionRow, "打盹", false, () -> {
            removeRoleStrip();
            if (petView != null) petView.playShowcasePose(PetState.SLEEPING);
        });
        addStripActionChip(actionRow, "待机", false, () -> {
            removeRoleStrip();
            if (petView != null) petView.playShowcasePose(PetState.IDLE);
        });

        int screenH = uiContext.getResources().getDisplayMetrics().heightPixels;
        int maxY = Math.max(dp(uiContext, 64), screenH - dp(uiContext, 168));
        int desiredY = petParams != null ? Math.max(dp(uiContext, 64), petParams.y - dp(uiContext, 96)) : dp(uiContext, 120);
        WindowManager.LayoutParams lp = new WindowManager.LayoutParams(
                Math.min(dp(uiContext, 356), uiContext.getResources().getDisplayMetrics().widthPixels - dp(uiContext, 20)),
                WindowManager.LayoutParams.WRAP_CONTENT,
                WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH,
                PixelFormat.TRANSLUCENT);
        lp.gravity = Gravity.TOP | Gravity.CENTER_HORIZONTAL;
        lp.y = Math.min(maxY, desiredY);
        container.setOnTouchListener((v, ev) -> {
            if (ev.getActionMasked() == MotionEvent.ACTION_OUTSIDE) {
                removeRoleStrip();
                return true;
            }
            return false;
        });
        try {
            windows.addView(container, lp);
            roleStripView = container;
            mode = Mode.ROLE_STRIP;
        } catch (RuntimeException ignored) {
        }
    }

    private void addStripActionChip(LinearLayout row, String label, boolean accent, Runnable onClick) {
        Button chip = new Button(uiContext);
        chip.setText(label);
        chip.setTextSize(12);
        chip.setAllCaps(false);
        chip.setMinWidth(0);
        chip.setMinimumWidth(0);
        chip.setMinHeight(dp(uiContext, 32));
        chip.setTextColor(accent ? GREEN : INK);
        chip.setBackground(surface(uiContext, accent ? MINT : WHITE, 10, !accent));
        pad(chip, 9, 3);
        chip.setOnClickListener(v -> onClick.run());
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-2, -2);
        if (row.getChildCount() > 0) lp.setMarginStart(dp(uiContext, 6));
        row.addView(chip, lp);
    }

    private static java.util.Map<String, String> loadActionLabelsForRole(String targetRole) {
        java.util.Map<String, String> labels = new java.util.HashMap<>();
        try {
            String json = WorkingPet.queryScene(new org.json.JSONObject().put("role", targetRole).put("list", true));
            if (json == null) return labels;
            org.json.JSONArray arr = new org.json.JSONArray(json);
            for (int i = 0; i < arr.length(); i++) {
                org.json.JSONObject item = arr.optJSONObject(i);
                if (item != null) {
                    String id = item.optString("id", "");
                    String label = item.optString("label", "");
                    if (!id.isEmpty() && !label.isEmpty()) labels.put(id, label);
                }
            }
        } catch (Exception ignored) {
        }
        return labels;
    }

    private void removeRoleStrip() {
        if (roleStripView != null) {
            safeRemoveView(roleStripView);
            roleStripView = null;
        }
        if (mode == Mode.ROLE_STRIP) mode = Mode.COLLAPSED;
    }

    private void showApprovalPeek(RelayClient.PendingApproval pending) {
        if (mode == Mode.EXPANDED || pending == null) return;
        removeApprovalPeek();

        LinearLayout bubble = new LinearLayout(uiContext);
        bubble.setOrientation(LinearLayout.VERTICAL);
        android.graphics.drawable.GradientDrawable bg = new android.graphics.drawable.GradientDrawable();
        bg.setColor(0xFFFFF6E5);
        bg.setCornerRadius(dp(uiContext, 14));
        bg.setStroke(dp(uiContext, 1), 0xFFD97706);
        bubble.setBackground(bg);
        bubble.setElevation(dp(uiContext, 8));
        pad(bubble, 12, 8);

        CompanionPicker.Role role = CompanionPicker.Role.find(roleId);
        String who = role != null ? role.name : "桌宠";
        bubble.addView(text(uiContext, "⚠ " + who + "等待审批：" + pending.title, 12, 0xFF8A4B08, true));
        TextView detail = text(uiContext, pending.detail, 11, INK, false);
        detail.setMaxLines(2);
        bubble.addView(detail);
        TextView cta = text(uiContext, "轻点查看并允许 / 拒绝", 11, GREEN, true);
        bubble.addView(cta);
        bubble.setOnClickListener(v -> showExpandedPanel());

        WindowManager.LayoutParams lp = new WindowManager.LayoutParams(
                dp(uiContext, 240),
                WindowManager.LayoutParams.WRAP_CONTENT,
                WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL,
                PixelFormat.TRANSLUCENT);
        lp.gravity = Gravity.TOP | Gravity.CENTER_HORIZONTAL;
        lp.y = Math.max(dp(uiContext, 64), (petParams != null ? petParams.y : dp(uiContext, 120)) - dp(uiContext, 20));
        try {
            windows.addView(bubble, lp);
            approvalPeekView = bubble;
            main.removeCallbacks(hidePeekTask);
            main.postDelayed(hidePeekTask, 10000L);
        } catch (RuntimeException ignored) {
        }
    }

    private void removeApprovalPeek() {
        main.removeCallbacks(hidePeekTask);
        if (approvalPeekView != null) {
            safeRemoveView(approvalPeekView);
            approvalPeekView = null;
        }
    }

    private void applyRoleSelection(String nextRole) {
        roleId = nextRole;
        petPrefs.edit().putString("role", roleId).apply();
        if (petView != null) petView.setRole(roleId);
        resolveRoutingForCurrentRole();
        updateOngoingNotification();
        reconnectActiveSession();
    }

    private void performHandshake() {
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host == null) {
            handshake = null;
            snapshot = null;
            closeStream();
            statusMessage = "未配对电脑 · 点「配置电脑」绑定 Tailscale 中继";
            resolveRoutingForCurrentRole();
            refreshPanelUi();
            updateOngoingNotification();
            return;
        }
        statusMessage = "正在连接 " + host.label + "…";
        refreshPanelUi();
        net.execute(() -> {
            try {
                RelayClient.Handshake hs = RelayClient.handshake(host);
                main.post(() -> {
                    if (ending) return;
                    handshake = hs;
                    resolveRoutingForCurrentRole();
                    if (!hs.daemonOnline) {
                        statusMessage = "已连上中继，但电脑端本地 MCP 服务未运行（127.0.0.1:" + BuildConfig.MCP_PORT + "）";
                    } else if (!isBackendReady(activeBackend)) {
                        String want = RelayStore.backendDisplayName(activeBackend);
                        List<String> avail = hs.availableBackendIds();
                        statusMessage = avail.isEmpty()
                                ? "电脑端未检测到可用 Agent CLI（请安装 codex / agy / claude）"
                                : (want + " 在当前电脑未安装 · 点上方引擎徽章可改派给 " + RelayStore.backendDisplayName(avail.get(0)));
                    } else {
                        String routeBadge = RelayClient.activeRouteBadge(host.id);
                        String routeTag = routeBadge.isEmpty() ? "" : ("（" + routeBadge + "）");
                        statusMessage = "已连接 " + hs.hostName + routeTag + " · " + RelayStore.backendDisplayName(activeBackend) + " 就绪";
                    }
                    if (!hs.tailscaleUrl.isEmpty() || !hs.cloudTunnelUrl.isEmpty()) {
                        relayStore.updateHostEndpoints(host.id, hs.tailscaleUrl, hs.cloudTunnelUrl);
                    }
                    if (hs.supportsMacControl) {
                        refreshMacStatus();
                    }
                    updateOngoingNotification();
                    if (hs.supportsPetAssets && sceneCache != null) {
                        sceneCache.prefetchRole(roleId);
                        if (petView != null && (snapshot == null || !snapshot.isActive())) {
                            petView.setPetState(PetState.IDLE);
                            main.postDelayed(() -> {
                                if (!ending && petView != null) petView.retryCorePose();
                            }, 2500L);
                        }
                    }
                    reconnectActiveSession();
                    if (hs.daemonOnline) {
                        fetchRemoteSessions(host);
                    }
                });
            } catch (Exception e) {
                main.post(() -> {
                    if (ending) return;
                    statusMessage = "连接失败：" + (e.getMessage() == null ? "请检查 Tailscale 与中继服务" : e.getMessage());
                    refreshPanelUi();
                    updateOngoingNotification();
                });
            }
        });
    }

    private void resolveRoutingForCurrentRole() {
        RelayStore.HostProfile host = relayStore.activeHost();
        String hostId = host != null ? host.id : "";
        String override = hostId.isEmpty() ? "" : relayStore.backendOverride(hostId, roleId);
        if (!override.isEmpty()) {
            activeBackend = override;
        } else if (handshake != null && handshake.roleDefaultBackends.containsKey(roleId)
                && !handshake.roleDefaultBackends.get(roleId).isEmpty()) {
            activeBackend = handshake.roleDefaultBackends.get(roleId);
        } else {
            String localDefault = RelayStore.defaultBackendForRole(roleId);
            if (!localDefault.isEmpty()) activeBackend = localDefault;
            else if (handshake != null && !handshake.availableBackendIds().isEmpty()) {
                activeBackend = handshake.availableBackendIds().get(0);
            } else {
                activeBackend = "codex";
            }
        }

        String savedWs = hostId.isEmpty() ? "" : relayStore.workspaceId(hostId);
        activeWorkspaceId = savedWs;
        if (handshake != null && !handshake.workspaces.isEmpty()) {
            boolean found = false;
            for (RelayClient.WorkspaceItem w : handshake.workspaces) {
                if (w.id.equals(activeWorkspaceId) && w.exists) { found = true; break; }
            }
            if (!found) {
                for (RelayClient.WorkspaceItem w : handshake.workspaces) {
                    if (w.exists) {
                        activeWorkspaceId = w.id;
                        if (!hostId.isEmpty()) relayStore.setWorkspaceId(hostId, activeWorkspaceId);
                        break;
                    }
                }
            }
        }
    }

    private boolean isBackendReady(String backendId) {
        if (handshake == null || !handshake.daemonOnline || backendId == null || backendId.isEmpty()) return false;
        RelayClient.BackendInfo info = handshake.backends.get(backendId);
        return info != null && info.available && info.protocolSupported;
    }

    private void reconnectActiveSession() {
        closeStream();
        snapshot = null;
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host == null || activeBackend.isEmpty() || activeWorkspaceId.isEmpty()) {
            refreshPanelUi();
            return;
        }
        RelayStore.SessionBinding binding = relayStore.sessionBinding(host.id, roleId, activeBackend, activeWorkspaceId);
        if (binding.sessionId.isEmpty()) {
            refreshPanelUi();
            return;
        }
        attachStream(host, binding.sessionId);
        refreshPanelUi();
    }

    private void submitTask(String textValue, String inputMode) {
        if (submitting || (snapshot != null && snapshot.blocksSubmission())) return;
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host == null) {
            statusMessage = "请先配置远程电脑中继地址与 Token";
            refreshPanelUi();
            return;
        }
        if (handshake == null || !handshake.daemonOnline) {
            statusMessage = "电脑端本地 MCP 服务未在线，请先启动后重试";
            refreshPanelUi();
            return;
        }
        if (!isBackendReady(activeBackend)) {
            statusMessage = RelayStore.backendDisplayName(activeBackend) + " 未在当前电脑安装，请点上方引擎徽章改派可用后端";
            refreshPanelUi();
            return;
        }
        if (activeWorkspaceId.isEmpty()) {
            statusMessage = "请先在电脑 mobile-relay 配置至少一个白名单工作区";
            refreshPanelUi();
            return;
        }

        submitting = true;
        statusMessage = "正在派发给 " + RelayStore.backendDisplayName(activeBackend) + "…";
        if (petView != null) {
            petView.setBadge(OverlayPetView.BADGE_RUNNING, 0);
            petView.playTaskText(textValue);
        }
        refreshPanelUi();

        final String targetRole = roleId;
        final String targetBackend = activeBackend;
        final String targetWs = activeWorkspaceId;
        final long sourceGeneration = progress.generation();
        final String effectiveApprovalMode = (handshake != null && handshake.supportsApprovalPolicies) ? "ask" : null;
        final String requestId = "m-" + UUID.randomUUID().toString().replace("-", "").substring(0, 16);

        net.execute(() -> {
            try {
                RelayStore.SessionBinding binding = relayStore.sessionBinding(host.id, targetRole, targetBackend, targetWs);
                String sessionId = binding.sessionId;
                if (sessionId.isEmpty()) {
                    RelayClient.SessionSnapshot created = RelayClient.createSession(
                            host, binding.conversationId, targetRole, targetBackend, targetWs, "craft",
                            null, effectiveApprovalMode);
                    sessionId = created.id;
                    relayStore.saveSessionBinding(host.id, targetRole, targetBackend, targetWs, binding.conversationId, sessionId);
                }
                final String resolvedSessionId = sessionId;
                final RelayClient.SessionSnapshot finalSnap = RelayClient.sendTurn(
                        host, resolvedSessionId, requestId, textValue, inputMode, null, effectiveApprovalMode);
                main.post(() -> {
                    if (ending) return;
                    submitting = false;
                    if (sourceGeneration != progress.generation()) {
                        refreshPanelUi();
                        return;
                    }
                    if (!progress.current(sourceGeneration, resolvedSessionId)) attachStream(host, resolvedSessionId);
                    applySnapshot(progress.generation(), finalSnap);
                    refreshPanelUi();
                });
            } catch (Exception e) {
                main.post(() -> {
                    if (ending) return;
                    submitting = false;
                    if (sourceGeneration != progress.generation()) {
                        refreshPanelUi();
                        return;
                    }
                    // Any failure after sending is reconciled by reading only. An
                    // ambiguous 404 (including a missing route) is not permission
                    // to submit a new turn against another session or account.
                    if (e instanceof RelayClient.RelayException && !((RelayClient.RelayException) e).acceptanceUnknown) {
                        RelayClient.RelayException failure = (RelayClient.RelayException) e;
                        statusMessage = failure.statusCode == 404 ? "原会话不可用，请检查会话列表（未重发）"
                                : "派发失败：" + failure.getMessage();
                        if (petView != null) petView.setBadge(OverlayPetView.BADGE_ERROR, 0);
                    } else {
                        statusMessage = "任务是否提交未知（未自动重发），正在同步状态…";
                        reconnectActiveSession();
                    }
                    refreshPanelUi();
                });
            }
        });
    }

    private void syncActiveSession() {
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host == null || snapshot == null || snapshot.id.isEmpty() || syncing) return;
        long generation = progress.generation();
        String sid = snapshot.id;
        boolean supported = handshake != null && handshake.supportsProgressSync && "codex".equals(snapshot.backend);
        syncing = true;
        statusMessage = supported ? "正在同步最新执行结果…" : "正在读取电脑端最新状态…";
        refreshPanelUi();
        syncNet.execute(() -> {
            try {
                RelayClient.SessionSnapshot refreshed = RelayClient.syncSession(host, sid, supported);
                main.post(() -> {
                    syncing = false;
                    if (ending || !progress.current(generation, sid)) return;
                    if (sid.equals(refreshed.id)) applySnapshot(generation, refreshed);
                    else {
                        statusMessage = "未能确认会话，请检查连接后重新同步";
                        refreshPanelUi();
                    }
                });
            } catch (Exception e) {
                main.post(() -> {
                    syncing = false;
                    if (ending || !progress.current(generation, sid)) return;
                    statusMessage = "同步失败，已保留原结果（未重发任务）";
                    refreshPanelUi();
                });
            }
        });
    }

    private void interruptActiveSession() {
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host == null || snapshot == null || snapshot.id.isEmpty()) return;
        String sid = snapshot.id;
        String requestId = snapshot.lastRequestId;
        long generation = progress.generation();
        statusMessage = "正在请求中断…";
        refreshPanelUi();
        net.execute(() -> {
            try {
                RelayClient.SessionSnapshot updated = RelayClient.interrupt(host, sid);
                main.post(() -> {
                    if (ending || !progress.current(generation, sid)) return;
                    if (sid.equals(updated.id) && requestId.equals(updated.lastRequestId)) {
                        stopAcknowledgedFor = requestId;
                    }
                    applySnapshot(generation, updated);
                });
            } catch (Exception e) {
                main.post(() -> {
                    if (ending || !progress.current(generation, sid)) return;
                    statusMessage = "中断失败：" + e.getMessage();
                    refreshPanelUi();
                });
            }
        });
    }

    private void respondApproval(String pendingId, String decision) {
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host == null || snapshot == null || snapshot.id.isEmpty()) return;
        String sid = snapshot.id;
        long generation = progress.generation();
        statusMessage = "accept".equals(decision) ? "已允许，继续执行…" : "已发送审批决定…";
        refreshPanelUi();
        net.execute(() -> {
            try {
                RelayClient.SessionSnapshot updated = RelayClient.respond(host, sid, pendingId, decision);
                main.post(() -> applySnapshot(generation, updated));
            } catch (Exception e) {
                main.post(() -> {
                    if (ending || !progress.current(generation, sid)) return;
                    statusMessage = "审批提交失败：" + e.getMessage();
                    refreshPanelUi();
                });
            }
        });
    }

    private void respondAnswers(String pendingId, java.util.Map<String, String> answers) {
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host == null || snapshot == null || snapshot.id.isEmpty()) return;
        String sid = snapshot.id;
        long generation = progress.generation();
        statusMessage = "正在提交补充回答…";
        refreshPanelUi();
        net.execute(() -> {
            try {
                RelayClient.SessionSnapshot updated = RelayClient.respondAnswers(host, sid, pendingId, answers);
                main.post(() -> applySnapshot(generation, updated));
            } catch (Exception e) {
                main.post(() -> {
                    if (ending || !progress.current(generation, sid)) return;
                    statusMessage = "回答提交失败：" + e.getMessage();
                    refreshPanelUi();
                });
            }
        });
    }

    private void refreshMacStatus() {
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host == null) return;
        net.execute(() -> {
            try {
                org.json.JSONObject st = RelayClient.fetchMacStatus(host);
                boolean paused = st.optBoolean("stopped", false);
                java.util.List<RelayClient.MacApproval> parsed = new java.util.ArrayList<>();
                org.json.JSONArray arr = st.optJSONArray("pendingApprovals");
                if (arr != null) {
                    for (int i = 0; i < arr.length(); i++) {
                        RelayClient.MacApproval item = RelayClient.MacApproval.fromJson(arr.optJSONObject(i));
                        if (item != null) parsed.add(item);
                    }
                }
                main.post(() -> {
                    if (ending) return;
                    macControlPaused = paused;
                    macApprovals.clear();
                    macApprovals.addAll(parsed);
                    refreshPanelUi();
                });
            } catch (Exception ignored) {
            }
        });
    }

    private void captureMacScreenshot() {
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host == null) return;
        statusMessage = "正在截取 Mac 屏幕…";
        refreshPanelUi();
        net.execute(() -> {
            try {
                org.json.JSONObject res = RelayClient.captureMacScreenshot(host);
                String b64 = res.optString("imageBase64", res.optString("dataBase64", ""));
                byte[] bytes = b64.isEmpty() ? null : android.util.Base64.decode(b64, android.util.Base64.DEFAULT);
                int w = res.optInt("width", 0);
                int h = res.optInt("height", 0);
                main.post(() -> {
                    if (ending) return;
                    latestMacScreenshot = bytes;
                    statusMessage = bytes != null ? ("已获取 Mac 截图（" + w + "×" + h + "）") : "截图数据为空";
                    refreshPanelUi();
                });
            } catch (Exception e) {
                main.post(() -> {
                    if (ending) return;
                    statusMessage = "截图失败：" + e.getMessage();
                    refreshPanelUi();
                });
            }
        });
    }

    private void respondMacApproval(String approvalId, String decision) {
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host == null) return;
        statusMessage = "accept".equals(decision) ? "已批准 Mac 操控，正在执行…" : "已拒绝 Mac 操控";
        refreshPanelUi();
        net.execute(() -> {
            try {
                org.json.JSONObject res = RelayClient.respondMacApproval(host, approvalId, decision);
                org.json.JSONObject inner = res.optJSONObject("result");
                String afterB64 = inner != null ? inner.optString("afterScreenshotBase64", "") : "";
                byte[] afterBytes = afterB64.isEmpty() ? null : android.util.Base64.decode(afterB64, android.util.Base64.DEFAULT);
                main.post(() -> {
                    if (ending) return;
                    for (int i = macApprovals.size() - 1; i >= 0; i--) {
                        if (macApprovals.get(i).id.equals(approvalId)) macApprovals.remove(i);
                    }
                    if (afterBytes != null) latestMacScreenshot = afterBytes;
                    statusMessage = "accept".equals(decision) ? "Mac 操控已执行" : "已拒绝 Mac 操控";
                    refreshPanelUi();
                });
            } catch (Exception e) {
                main.post(() -> {
                    if (ending) return;
                    statusMessage = "Mac 审批提交失败：" + e.getMessage();
                    refreshPanelUi();
                });
            }
        });
    }

    private void emergencyStopMac() {
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host == null) return;
        net.execute(() -> {
            try {
                RelayClient.emergencyStopMac(host, "android_emergency_stop");
                main.post(() -> {
                    if (ending) return;
                    macControlPaused = true;
                    macApprovals.clear();
                    statusMessage = "已触发 Mac 急停，所有待审批操控已取消";
                    refreshPanelUi();
                });
            } catch (Exception e) {
                main.post(() -> {
                    if (ending) return;
                    statusMessage = "急停失败：" + e.getMessage();
                    refreshPanelUi();
                });
            }
        });
    }

    private void resumeMacControl() {
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host == null) return;
        net.execute(() -> {
            try {
                RelayClient.resumeMacControl(host);
                main.post(() -> {
                    if (ending) return;
                    macControlPaused = false;
                    statusMessage = "已恢复 Mac 远程控制";
                    refreshPanelUi();
                });
            } catch (Exception e) {
                main.post(() -> {
                    if (ending) return;
                    statusMessage = "恢复失败：" + e.getMessage();
                    refreshPanelUi();
                });
            }
        });
    }

    private void resetActiveSession() {
        RelayStore.HostProfile host = relayStore.activeHost();
        closeStream();
        snapshot = null;
        if (host != null && !activeBackend.isEmpty() && !activeWorkspaceId.isEmpty()) {
            relayStore.resetSession(host.id, roleId, activeBackend, activeWorkspaceId);
        }
        if (petView != null) {
            petView.stopAnimation();
            petView.setBadge(OverlayPetView.BADGE_IDLE, 0);
        }
        statusMessage = "已开启新会话";
        refreshPanelUi();
        updateOngoingNotification();
    }

    private void attachStream(RelayStore.HostProfile host, String sessionId) {
        closeStream();
        if (snapshot != null && !snapshot.id.equals(sessionId)) snapshot = null;
        long generation = progress.attach(sessionId);
        streamHandle = RelayClient.subscribeEvents(host, sessionId, new RelayClient.StreamListener() {
            // Coalesce full snapshots before posting work to the UI. This bounds
            // Android's message queue even while the overlay is slow to render.
            private RelayClient.SessionSnapshot latest;
            private boolean immediate;
            private final Runnable draw = () -> {
                RelayClient.SessionSnapshot frame;
                synchronized (this) {
                    frame = latest;
                    latest = null;
                    immediate = false;
                }
                if (frame != null) applySnapshot(generation, frame);
            };

            @Override public synchronized void onSnapshot(RelayClient.SessionSnapshot next) {
                if (!sessionId.equals(next.id) || (latest != null && next.cursor < latest.cursor)) return;
                boolean scheduled = latest != null;
                latest = next;
                if (immediate) return;
                if (!next.pending.isEmpty() || !"running".equals(next.status)) {
                    immediate = true;
                    if (scheduled) main.removeCallbacks(draw);
                    main.post(draw);
                } else if (!scheduled) {
                    main.postDelayed(draw, 80L);
                }
            }

            @Override public synchronized void onStreamError(String message) {
                if (latest != null && !immediate) {
                    immediate = true;
                    main.removeCallbacks(draw);
                    main.post(draw);
                }
                main.post(() -> {
                    if (ending || !progress.current(generation, sessionId)) return;
                    disconnected = true;
                    statusMessage = message;
                    refreshPanelUi();
                });
            }
        });
    }

    private void closeStream() {
        progress.close();
        stopAcknowledgedFor = "";
        disconnected = false;
        if (streamHandle != null) {
            streamHandle.close();
            streamHandle = null;
        }
    }

    private void fetchRemoteSessions(RelayStore.HostProfile host) {
        if (host == null) return;
        net.execute(() -> {
            try {
                List<RelayClient.SessionSummary> list = RelayClient.listSessions(host);
                main.post(() -> {
                    if (ending) return;
                    remoteSessions = list;
                    refreshPanelUi();
                });
            } catch (Exception ignored) {
            }
        });
    }

    private void attachRemoteSession(RelayClient.SessionSummary summary) {
        RelayStore.HostProfile host = relayStore.activeHost();
        if (host == null || summary == null) return;
        long sourceGeneration = progress.generation();
        statusMessage = "正在接入会话「" + summary.title + "」…";
        refreshPanelUi();
        final String targetRole = roleId;
        net.execute(() -> {
            try {
                RelayClient.SessionSnapshot attached = RelayClient.attachSession(
                        host,
                        summary.isNative() ? "" : summary.id,
                        summary.isNative() ? summary.nativeThreadId : "",
                        summary.backend,
                        targetRole);
                main.post(() -> {
                    if (ending || sourceGeneration != progress.generation()) return;
                    if (!attached.backend.isEmpty()) {
                        activeBackend = attached.backend;
                        relayStore.setBackendOverride(host.id, targetRole, activeBackend);
                    }
                    if (!attached.workspaceId.isEmpty()) {
                        activeWorkspaceId = attached.workspaceId;
                        relayStore.setWorkspaceId(host.id, activeWorkspaceId);
                    }
                    String convId = attached.conversationId.isEmpty() ? ("attached-" + attached.id) : attached.conversationId;
                    if (!activeBackend.isEmpty() && !activeWorkspaceId.isEmpty()) {
                        relayStore.saveSessionBinding(host.id, targetRole, activeBackend, activeWorkspaceId, convId, attached.id);
                    }
                    attachStream(host, attached.id);
                    applySnapshot(progress.generation(), attached);
                    fetchRemoteSessions(host);
                });
            } catch (Exception e) {
                main.post(() -> {
                    if (ending || sourceGeneration != progress.generation()) return;
                    statusMessage = "接入会话失败：" + (e.getMessage() == null ? "请刷新后重试" : e.getMessage());
                    refreshPanelUi();
                });
            }
        });
    }

    private String sessionBanner(RelayClient.SessionSnapshot value) {
        if ("interrupted".equals(value.status) && value.error.isEmpty() && !stopAcknowledgedFor.isEmpty()
                && value.lastRequestId.equals(stopAcknowledgedFor)) return "任务已停止";
        return value.banner();
    }

    private void applySnapshot(long generation, RelayClient.SessionSnapshot next) {
        if (ending) return;
        SessionProgress.Change change = progress.accept(generation, next.id, next.cursor);
        if (change == SessionProgress.Change.STALE) return;
        boolean wasDisconnected = disconnected;
        disconnected = false;
        if (change == SessionProgress.Change.REPEAT && snapshot != null && next.cursor != 0) {
            statusMessage = (wasDisconnected ? "已重新连接 · " : "") + sessionBanner(snapshot);
            refreshPanelUi();
            return;
        }
        snapshot = next;
        statusMessage = (wasDisconnected ? "已重新连接 · " : "") + sessionBanner(next);
        if (next.pending.isEmpty() && !lastNotifiedApprovalId.isEmpty()) {
            lastNotifiedApprovalId = "";
            removeApprovalPeek();
            NotificationManager manager = getSystemService(NotificationManager.class);
            if (manager != null) manager.cancel(NOTIF_APPROVAL);
        }
        String dialogueHint = extractContextHint(next);

        if (petView != null) {
            main.removeCallbacks(clearDoneBadgeTask);
            main.removeCallbacks(returnToIdleTask);
            if (!next.pending.isEmpty()) {
                petView.setBadge(OverlayPetView.BADGE_APPROVAL, next.pending.size());
                RelayClient.PendingApproval top = next.pending.get(0);
                petView.setWorkContext("waiting", top.title + " " + top.detail, false);
                if (!top.id.equals(lastNotifiedApprovalId)) {
                    lastNotifiedApprovalId = top.id;
                    showApprovalPeek(top);
                    postApprovalNotification(top);
                }
            } else if (next.isActive()) {
                petView.setBadge(OverlayPetView.BADGE_RUNNING, 0);
                String slot = !next.workAction.isEmpty() ? "working" : "thinking";
                petView.setWorkContext(slot, next.workAction + " " + dialogueHint, false);
            } else if ("error".equals(next.status) || "failed".equals(next.status)
                    || "interrupted".equals(next.status) || "uncertain".equals(next.status)) {
                petView.setBadge(OverlayPetView.BADGE_ERROR, 0);
                petView.setWorkContext("error", next.error + " " + dialogueHint, true);
                main.postDelayed(returnToIdleTask, 5500L);
            } else if ("completed".equals(next.status)) {
                petView.setBadge(OverlayPetView.BADGE_DONE, 0);
                petView.setWorkContext("success", dialogueHint, true);
                main.postDelayed(returnToIdleTask, 5500L);
                main.postDelayed(clearDoneBadgeTask, 6500L);
                maybeSpeakInlineReply(next);
            } else {
                petView.setBadge(OverlayPetView.BADGE_IDLE, 0);
                petView.setWorkContext("", "", false);
            }
        }
        refreshPanelUi();
        updateOngoingNotification();
    }

    private void maybeSpeakInlineReply(RelayClient.SessionSnapshot snap) {
        if (inlineVoice == null || panelView == null || !panelView.isVoiceDeckVisible() || !relayStore.voiceSpeakReply()) {
            return;
        }
        if (snap == null || snap.messages == null) return;
        for (int i = snap.messages.size() - 1; i >= 0; i--) {
            RelayClient.ChatMessage m = snap.messages.get(i);
            if (m != null && "assistant".equals(m.role) && m.text != null && !m.text.trim().isEmpty()) {
                if (m.id != null && !m.id.isEmpty() && m.id.equals(lastSpokenAssistantId)) return;
                lastSpokenAssistantId = m.id == null ? "" : m.id;
                inlineVoice.speakReply(m.text.trim());
                return;
            }
        }
    }

    private static String extractContextHint(RelayClient.SessionSnapshot snap) {
        if (snap == null) return "";
        StringBuilder sb = new StringBuilder();
        if (snap.workSummary != null && !snap.workSummary.isEmpty()) sb.append(snap.workSummary).append(' ');
        if (snap.messages != null && !snap.messages.isEmpty()) {
            int start = Math.max(0, snap.messages.size() - 2);
            for (int i = start; i < snap.messages.size(); i++) {
                RelayClient.ChatMessage m = snap.messages.get(i);
                if (m == null) continue;
                if (m.title != null && !m.title.isEmpty()) sb.append(m.title).append(' ');
                if (m.text != null && !m.text.isEmpty()) {
                    sb.append(m.text.length() > 120 ? m.text.substring(0, 120) : m.text).append(' ');
                }
            }
        }
        return sb.toString().trim();
    }

    private void applyVoiceState(boolean listening, boolean speaking) {
        if (ending) return;
        voiceListening = listening;
        voiceSpeaking = speaking;
        if (petView != null) {
            main.removeCallbacks(returnToIdleTask);
            if (listening) {
                petView.setBadge(OverlayPetView.BADGE_LISTENING, 0);
                petView.setPetState(PetState.LISTENING);
            } else if (speaking) {
                petView.setBadge(OverlayPetView.BADGE_SPEAKING, 0);
                petView.setPetState(PetState.SPEAKING);
            } else if (snapshot != null && !snapshot.pending.isEmpty()) {
                petView.setBadge(OverlayPetView.BADGE_APPROVAL, snapshot.pending.size());
                petView.setPetState(PetState.WAITING_APPROVAL);
            } else if (snapshot != null && snapshot.isActive()) {
                petView.setBadge(OverlayPetView.BADGE_RUNNING, 0);
                if (!snapshot.workAction.isEmpty()) petView.playAction(snapshot.workAction);
                else petView.setPetState(PetState.THINKING);
            } else {
                petView.setBadge(OverlayPetView.BADGE_IDLE, 0);
                petView.setPetState(PetState.IDLE);
            }
        }
        updateOngoingNotification();
        broadcastLiveState();
    }

    private LiveState buildLiveState() {
        RelayStore.HostProfile host = relayStore != null ? relayStore.activeHost() : null;
        String wsName = activeWorkspaceId;
        if (handshake != null && !activeWorkspaceId.isEmpty()) {
            for (RelayClient.WorkspaceItem w : handshake.workspaces) {
                if (w.id.equals(activeWorkspaceId)) {
                    wsName = w.name;
                    break;
                }
            }
        }
        return new LiveState(
                roleId,
                host != null ? host.label : "",
                activeBackend,
                activeWorkspaceId,
                wsName,
                host != null,
                handshake != null && handshake.daemonOnline,
                isBackendReady(activeBackend),
                submitting,
                statusMessage,
                snapshot);
    }

    private void broadcastLiveState() {
        if (STATE_LISTENERS.isEmpty()) return;
        LiveState state = buildLiveState();
        for (StateListener listener : STATE_LISTENERS) {
            try {
                listener.onState(state);
            } catch (RuntimeException ignored) {
            }
        }
    }

    private void refreshPanelUi() {
        broadcastLiveState();
        if (panelView == null) return;
        panelView.updateState(
                roleId,
                relayStore.hosts(),
                relayStore.activeHost(),
                handshake,
                activeBackend,
                activeWorkspaceId,
                remoteSessions,
                snapshot,
                statusMessage,
                submitting,
                macApprovals,
                latestMacScreenshot,
                macControlPaused);
    }

    private void ensureChannels() {
        NotificationManager nm = getSystemService(NotificationManager.class);
        if (nm == null) return;
        nm.createNotificationChannel(new NotificationChannel(
                CHANNEL_ONGOING, "AI 桌宠悬浮层", NotificationManager.IMPORTANCE_LOW));
        nm.createNotificationChannel(new NotificationChannel(
                CHANNEL_APPROVAL, "AI 远程任务审批提醒", NotificationManager.IMPORTANCE_HIGH));
    }

    private Notification buildOngoingNotification() {
        CompanionPicker.Role role = CompanionPicker.Role.find(roleId);
        String name = role != null ? role.name : "AI 桌宠";
        String body = snapshot != null
                ? snapshot.safeSummary()
                : (RelayStore.backendDisplayName(activeBackend) + " · 轻点悬浮宠交互");

        PendingIntent expandPi = PendingIntent.getService(this, 11,
                new Intent(this, PetOverlayService.class).setAction(ACTION_EXPAND),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent voicePi = PendingIntent.getActivity(this, 14,
                new Intent(this, VoiceInputActivity.class)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent stopPi = PendingIntent.getService(this, 12,
                new Intent(this, PetOverlayService.class).setAction(ACTION_STOP),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent openPi = PendingIntent.getActivity(this, 13,
                new Intent(this, MainActivity.class)
                        .addFlags(Intent.FLAG_ACTIVITY_REORDER_TO_FRONT | Intent.FLAG_ACTIVITY_SINGLE_TOP),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);

        return new Notification.Builder(this, CHANNEL_ONGOING)
                .setSmallIcon(R.drawable.nav_chat)
                .setContentTitle(name + (voiceListening ? " · 语音收音中" : " · 悬浮桌宠运行中"))
                .setContentText(body)
                .setContentIntent(openPi)
                .setOngoing(true)
                .addAction(new Notification.Action.Builder(null, "语音指令", voicePi).build())
                .addAction(new Notification.Action.Builder(null, "展开面板", expandPi).build())
                .addAction(new Notification.Action.Builder(null, "停止浮层", stopPi).build())
                .build();
    }

    private void updateOngoingNotification() {
        if (!running || ending || !notificationsAllowed(this)) return;
        NotificationManager nm = getSystemService(NotificationManager.class);
        if (nm != null) nm.notify(NOTIF_ONGOING, buildOngoingNotification());
    }

    private void postApprovalNotification(RelayClient.PendingApproval pending) {
        NotificationManager nm = getSystemService(NotificationManager.class);
        if (nm == null || !nm.areNotificationsEnabled()) return;
        PendingIntent expandPi = PendingIntent.getService(this, 21,
                new Intent(this, PetOverlayService.class).setAction(ACTION_EXPAND),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification n = new Notification.Builder(this, CHANNEL_APPROVAL)
                .setSmallIcon(R.drawable.nav_work)
                .setContentTitle("远程任务等待确认")
                .setContentText("展开白饭军团查看请求详情")
                .setAutoCancel(true)
                .setContentIntent(expandPi)
                .build();
        nm.notify(NOTIF_APPROVAL, n);
    }

    private void safeUpdateLayout(View view, WindowManager.LayoutParams lp) {
        if (windows == null || view == null || lp == null) return;
        try {
            windows.updateViewLayout(view, lp);
        } catch (RuntimeException e) {
            Log.w(TAG, "Failed to update overlay window layout", e);
            shutdown();
        }
    }

    private void safeRemoveView(View view) {
        if (windows == null || view == null) return;
        try {
            windows.removeViewImmediate(view);
        } catch (IllegalArgumentException ignored) {
        }
    }

    private void shutdown() {
        if (ending) return;
        ending = true;
        boolean wasRunning = running;
        running = false;
        if (activeInstance == this) activeInstance = null;
        GATE.cancel();
        main.removeCallbacks(watchdog);
        main.removeCallbacks(hidePeekTask);
        main.removeCallbacks(clearDoneBadgeTask);
        main.removeCallbacks(returnToIdleTask);
        stopAndReleaseInlineVoice();
        closeStream();
        if (dragHelper != null) dragHelper.cancelPending();
        removeRoleStrip();
        removeApprovalPeek();
        if (panelView != null) {
            panelView.hideIme();
            safeRemoveView(panelView);
            panelView = null;
            panelParams = null;
        }
        if (petView != null) {
            safeRemoveView(petView);
            petView.destroy();
            petView = null;
        }
        if (wasRunning) notifyRunningListeners();
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
    }

    @Override
    public void onDestroy() {
        if (displays != null) displays.unregisterDisplayListener(displayListener);
        shutdown();
        net.shutdownNow();
        syncNet.shutdownNow();
        super.onDestroy();
    }
}
