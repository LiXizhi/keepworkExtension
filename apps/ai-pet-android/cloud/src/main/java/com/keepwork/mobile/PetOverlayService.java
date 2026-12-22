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
public final class PetOverlayService extends Service implements CompanionSession.Observer {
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
    private final String overlayId = UUID.randomUUID().toString();
    private String panelId = UUID.randomUUID().toString();
    private String approvalId;
    private String noticeVoice = "";
    private long noticeSelection = -1;
    private RelayClient.Handshake handshake;
    private List<RelayClient.SessionSummary> remoteSessions = java.util.Collections.emptyList();
    private RelayClient.SessionSnapshot snapshot;
    private CompanionSession sessions;
    private FloatingCompanion floating;
    private String panelKey = "";
    private boolean observing;

    static void addMacApprovalFromVoice(String hostId, String voiceTarget, RelayClient.MacApproval approval) {
        CompanionSession sessions = CompanionSession.current();
        if (sessions == null || approval == null) return;
        sessions.main.post(() -> {
            if (!sessions.matchesCurrent(voiceTarget) || sessions.target.host == null
                    || !hostId.equals(sessions.target.host.id)) return;
            CompanionMac.get().add(hostId, approval);
        });
    }

    static void setMacScreenshotFromVoice(String hostId, String voiceTarget, String imageBase64) {
        CompanionSession sessions = CompanionSession.current();
        if (sessions == null || imageBase64 == null || imageBase64.isEmpty() || imageBase64.length() > 3 * 1024 * 1024) return;
        long preview = CompanionMac.get().previewVersion();
        try {
            byte[] bytes = android.util.Base64.decode(imageBase64, android.util.Base64.DEFAULT);
            sessions.main.post(() -> {
                if (preview != CompanionMac.get().previewVersion()
                        || !sessions.matchesCurrent(voiceTarget) || sessions.target.host == null
                        || !hostId.equals(sessions.target.host.id)) return;
                CompanionMac.get().screenshot(hostId, bytes);
            });
        } catch (IllegalArgumentException ignored) {}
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
    private boolean dockedLeft;
    private OverlayPanelView panelView;
    private WindowManager.LayoutParams panelParams;
    private View roleStripView;
    private View approvalPeekView;
    private VoiceSessionController inlineVoice;
    private int inlineAutoSendRemaining;
    private InlineVoiceListener inlineVoiceListener;
    private volatile long dictationGeneration;
    private long dictationSelection;
    private final InlineAutoSend inlineAutoSend = new InlineAutoSend();

    private final TaskReplySpeech replies = new TaskReplySpeech();

    private final Runnable inlineAutoSendTick = new Runnable() {
        @Override public void run() {
            if (!inlineAutoSend.pending()) return;
            if (!validInlineCountdown()) {
                pauseInlineAutoSend();
                return;
            }
            if (inlineAutoSendRemaining <= 0) {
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
        PetOverlayService service = activeInstance;
        if (running && service != null) context.startService(service.overlayCommand(ACTION_STOP));
    }

    static void syncRole(Context context, String roleId) {
        if (!running) { CompanionSession.configurationChanged(); return; }
        if (roleId == null || roleId.isEmpty()) return;
        context.startService(new Intent(context, PetOverlayService.class)
                .setAction(ACTION_SYNC_ROLE)
                .putExtra(EXTRA_ROLE, roleId));
    }

    static void refreshConfig(Context context) {
        if (!running) { CompanionSession.configurationChanged(); return; }
        context.startService(new Intent(context, PetOverlayService.class).setAction(ACTION_REFRESH));
    }

    static void openRoleStrip() {
        PetOverlayService instance = activeInstance;
        if (instance != null && !instance.ending) instance.showRoleStrip();
    }

    static void openConsole() {
        PetOverlayService instance = activeInstance;
        if (instance != null && !instance.ending) instance.showExpandedPanel();
    }

    static void expand(Context context) {
        PetOverlayService service = activeInstance;
        if (running && service != null) context.startService(service.overlayCommand(ACTION_EXPAND));
    }

    // Only borrow the existing companion. A late Activity must never start
    // an overlay, change its session, or restore a replacement service.
    static Runnable holdScreenPrompt(CompanionSession session) {
        PetOverlayService svc = activeInstance;
        if (session == null || svc == null || svc.ending || svc.sessions != session
                || svc.mode != Mode.COLLAPSED || svc.floating == null || !session.enabled("overlayV2"))
            return null;
        svc.removeRoleStrip();
        svc.removeApprovalPeek();
        return svc.floating.holdScreenPrompt();
    }

    static void setVoiceSheetOpen(boolean open) {
        PetOverlayService svc = activeInstance;
        if (svc != null) {
            svc.main.post(() -> {
                if (svc.ending || svc.petView == null) return;
                boolean hide = open || V5Stage.visible();
                if (hide) svc.removeRoleStrip();
                if (svc.floating != null) svc.floating.show(!hide && svc.mode == Mode.COLLAPSED);
                if (hide) {
                    svc.petView.setVisibility(View.GONE);
                    svc.petView.setAnimVisible(false);
                } else if (svc.mode == Mode.COLLAPSED && (svc.floating == null || svc.floating.surface.tools == null)) {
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
        sessions = CompanionSession.get(this);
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
        if ((ACTION_STOP.equals(action) || ACTION_EXPAND.equals(action)) && !currentCommand(intent)) {
            if (!running) stopSelf(startId);
            return START_NOT_STICKY;
        }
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
            openMainPanel();
            return START_NOT_STICKY;
        }
        if (ACTION_OPEN_VOICE.equals(action) && running) {
            if (floating != null && sessions.enabled("overlayV2")) {
                collapseToPet();
                floating.surface.askVoice();
                return START_NOT_STICKY;
            }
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
            if (!observing) {
                observing = true;
                sessions.observe(this);
            }
            if (floating == null) {
                floating = new FloatingCompanion(uiContext, sessions, windows, petParams, dragHelper, petView,
                        this::showExpandedPanel, this::shutdown);
                floating.onPetMoved = () -> safeUpdateLayout(petView, petParams);
                if (floating.surface.tools != null) floating.onPetMoved.run();
            }
            notifyRunningListeners();
            if (startExpanded) openMainPanel();
            main.removeCallbacks(watchdog);
            main.postDelayed(watchdog, 1000L);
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
            if (dragHelper.isDragging()) petView.onDragEnd();
            dragHelper.cancelPending();
            OverlayBounds b = dragHelper.safeBounds();
            petParams.x = b.edgeX(dockedLeft);
            petParams.y = b.clampY(petParams.y);
            safeUpdateLayout(petView, petParams);
            if (floating != null) floating.move();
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
            if (floating != null) floating.move();
            return;
        }
        // The old task panel is a separate user choice. The home experiment
        // must not migrate its size or position, or change its gesture model.
        boolean companion = sessions.enabled("overlayV2");
        boolean v5 = V5Stage.enabled(uiContext) && companion;
        int size = dp(uiContext, companion ? V5Placement.size(uiContext, v5, roleId) : OverlayPetView.SIZE_DP);
        petParams = new WindowManager.LayoutParams(
                size,
                size,
                WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL,
                PixelFormat.TRANSLUCENT);
        petParams.gravity = Gravity.TOP | (v5 ? Gravity.LEFT : Gravity.START);
        petParams.setTitle("白饭军团 AI 桌宠");

        petView = new OverlayPetView(uiContext, sceneCache);
        petView.setRole(roleId);
        petView.setStatusListener(note -> {
            if (!ending && note != null && !note.isEmpty()) {
                statusMessage = note;
                refreshPanelUi();
            }
        });

        dragHelper = new OverlayDragHelper(uiContext, windows, petParams, size, size, v5, new OverlayDragHelper.Callbacks() {
            @Override public void onMove(int x, int y) {
                removeApprovalPeek();
                safeUpdateLayout(petView, petParams);
                if (floating != null) floating.move();
            }
            @Override public void onDragDelta(float dxPx) {
                if (petView != null) petView.onDragMove(dxPx);
            }
            @Override public void onDragCancel() {
                if (petView != null) petView.onDragEnd();
                if (floating != null) floating.move();
            }
            @Override public void onDragEnd(int finalX, int finalY) {
                if (v5 && floating != null) {
                    floating.drop(finalX, finalY);
                    if (petView != null) petView.onDragEnd(sessions.enabled("v5-snap"));
                    return;
                }
                dockedLeft = finalX == 0;
                petPrefs.edit().putBoolean("overlay-docked-left", dockedLeft).apply();
                relayStore.saveOverlayPosition(finalX, finalY);
                safeUpdateLayout(petView, petParams);
                if (floating != null) floating.move();
                if (petView != null) petView.onDragEnd();
            }
            @Override public void onTap() {
                // OverlayDragHelper already dispatched performClick on ACTION_UP.
                if (petView != null) petView.playTapBounce();
            }
            @Override public void onLongPress() {
                if (v5 && floating != null) floating.surface.show(CompanionSurface.Page.MORE);
                else showRoleStrip();
            }
        });

        if (companion) {
            OverlayBounds viewport = dragHelper.viewport();
            int edge = Math.max(1, Math.min(size, Math.min(viewport.width, viewport.height)));
            petParams.width = petParams.height = edge;
            dragHelper.resize(edge);
        }
        OverlayBounds b = dragHelper.safeBounds();
        // Previous versions persisted a pixel offset for a larger avatar.
        // Migrate once to an edge so later rotations do not change sides.
        dockedLeft = petPrefs.getBoolean("overlay-docked-left", b.onLeft(relayStore.overlayX(b.maxX)));
        if (v5 && !petPrefs.contains("v5-x")) {
            int oldSize = dp(uiContext, V5OverlayLayout.CLASSIC_DP);
            int mx = b.width - oldSize, my = b.height - oldSize;
            V5OverlayLayout.Anchor a = V5OverlayLayout.Anchor.legacy(relayStore.overlayX(mx),
                    relayStore.overlayY(Math.round(my * .55f)),mx,my,
                    petPrefs.contains("overlay-docked-left") ? dockedLeft : null);
            petPrefs.edit().putFloat("v5-x",a.x).putFloat("v5-y",a.y).putBoolean("v5-left",a.lastLeft).apply();
        }
        if (!v5 && relayStore.hasSavedOverlayPosition() && !petPrefs.contains("overlay-docked-left"))
            petPrefs.edit().putBoolean("overlay-docked-left", dockedLeft).apply();
        petParams.x = b.edgeX(dockedLeft);
        petParams.y = b.clampY(relayStore.overlayY(b.maxY / 3));
        petView.setContentDescription("展开角色对话");
        petView.setOnClickListener(v -> toggleMainPanel());
        petView.setOnTouchListener(dragHelper.listener());
        windows.addView(petView, petParams);
        mode = Mode.COLLAPSED;
    }

    private void toggleMainPanel() {
        if (floating != null && sessions.enabled("overlayV2")) {
            removeRoleStrip();
            removeApprovalPeek();
            if (floating.surface.tools != null) floating.surface.tapPet();
            else floating.surface.toggle();
        } else showExpandedPanel();
    }

    private void openMainPanel() {
        if (floating != null && sessions.enabled("overlayV2")) {
            floating.surface.expanded = true;
            floating.surface.show(CompanionSurface.Page.CHAT);
        } else showExpandedPanel();
    }

    private void showExpandedPanel() {
        if (panelView == null) sessions.browse();
        if (floating != null) floating.show(false);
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
            @Override public void onBrowseTargets() { sessions.browse(); }
            @Override public void onSelectRole(String nextRole) { applyRoleSelection(nextRole); }
            @Override public void onSelectHost(String hostId) {
                sessions.browse();
                relayStore.setActiveHost(hostId);
                performHandshake();
            }
            @Override public void onSelectBackend(String backendId) {
                String account = backendId.equals(activeBackend) ? sessions.target.account : "default";
                if (floating != null && floating.surface.tools != null) {
                    collapseToPet();
                    floating.surface.verifyRoute(activeWorkspaceId,backendId,account);
                } else sessions.choose(activeWorkspaceId, backendId, account);
            }
            @Override public void onSelectWorkspace(String workspaceId) {
                if (floating != null && sessions.enabled("overlayV2")) {
                    collapseToPet();
                    floating.surface.browseWorkspace(workspaceId);
                } else sessions.selectWorkspace(workspaceId);
            }
            @Override public void onSelectSession(RelayClient.SessionSummary summary) {
                if (summary.isNative() || !summary.workspaceId.equals(activeWorkspaceId) || !summary.backend.equals(activeBackend)
                        || !summary.accountId.equals(sessions.target.account)) {
                    collapseToPet();
                    if (floating != null && sessions.enabled("overlayV2")) floating.surface.verify(summary);
                    else Toast.makeText(PetOverlayService.this, "请先切换到对应工作区、引擎和账号", Toast.LENGTH_SHORT).show();
                } else sessions.choose(summary);
            }
            @Override public void onRefreshHandshake() { performHandshake(); }
            @Override public void onSyncSession() { syncActiveSession(); }
            @Override public void onSendTask(String textValue) {
                cancelInlineAutoSend(false);
                String mode = (panelView != null && panelView.isVoiceDeckVisible()) ? "voice" : "text";
                if (inlineVoice != null && inlineVoice.isListening()) {
                    inlineVoice.stopByUser("已暂停听写");
                }
                if (floating != null && floating.surface.tools != null) {
                    collapseToPet();
                    floating.surface.reviewTask(textValue, mode);
                    return;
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
                WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                        | WindowManager.LayoutParams.FLAG_SECURE,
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
            panelKey = sessions.target.key;
            panelView.restoreInput(sessions.draft(true), this::panelEdited);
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
        if (floating != null) { floating.surface.collapse(); floating.show(true); }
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
        inlineVoiceListener = new InlineVoiceListener();
        inlineVoice = new VoiceSessionController(this, inlineVoiceListener);
        inlineVoice.setContinuousMode(relayStore.voiceContinuous());
    }

    private final class InlineVoiceListener implements VoiceSessionController.Listener {
        private boolean current(long generation) {
            return !ending && inlineVoiceListener == this && generation == dictationGeneration
                    && panelView != null && panelView.isVoiceDeckVisible();
        }

        @Override public void onStateChanged(VoiceSessionController.State state, String message) {
            long generation = dictationGeneration;
            main.post(() -> {
                if (!current(generation) || inlineVoice.state() != state) return;
                if (inlineAutoSend.pending() && !canContinueDictation()) pauseInlineAutoSend();
                applyVoiceState(state == VoiceSessionController.State.LISTENING,
                        inlineVoice.replyAudible());
                panelView.updateVoiceState(state, message);
            });
        }

        @Override public void onPartialTranscript(String partial) {
            long generation = dictationGeneration;
            main.post(() -> {
                if (current(generation)) panelView.updateVoicePartial(partial);
            });
        }

        @Override public void onFinalUtterance(String utterance) {
            long generation = dictationGeneration;
            main.post(() -> {
                if (!current(generation) || !canContinueDictation() || inlineAutoSend.pending()
                        || utterance == null || utterance.trim().isEmpty()) return;
                panelView.appendVoiceUtterance(utterance);
                if (canDispatchInlineVoiceNow()) startInlineAutoSendCountdown();
            });
        }

        @Override public void onRecoveredUtterance(String utterance) {
            // SpeechRecognizer delivers on main. Validate while the controller still
            // owns the mic, before it stops this failed cycle and releases dictation.
            if (!current(dictationGeneration) || !canContinueDictation()) return;
            cancelInlineAutoSend(false);
            panelView.appendVoiceUtterance(utterance);
        }

        @Override public void onLevelChanged(float normalizedLevel) {
            long generation = dictationGeneration;
            main.post(() -> {
                if (current(generation)) panelView.updateVoiceLevel(normalizedLevel);
            });
        }
    }

    private void startInlineDictation() {
        cancelInlineAutoSend(false);
        dictationSelection = sessions.selectionEpoch();
        inlineVoice.startByUser();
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
            startInlineDictation();
        }
    }

    private void toggleInlineVoiceListeningState() {
        if (panelView == null) return;
        ensureInlineVoiceController();
        if (inlineVoice.state() == VoiceSessionController.State.SPEAKING) {
            cancelInlineAutoSend(false);
            inlineVoice.stopSpeaking();
            panelView.updateVoiceState(VoiceSessionController.State.IDLE, "已停止播报");
            return;
        }
        if (inlineVoice.isListening()) {
            cancelInlineAutoSend(false);
            inlineVoice.stopByUser("已暂停收音，轻点「开始说话」继续");
        } else {
            startInlineDictation();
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
        replies.reset(inlineVoice);
        if (inlineVoice != null) {
            inlineVoiceListener = null;
            inlineVoice.destroy();
            inlineVoice = null;
        }
        if (voiceListening || voiceSpeaking) {
            applyVoiceState(false, false);
        }
    }

    private void panelEdited(String value) {
        if (!panelKey.equals(sessions.target.key)) return;
        sessions.draft(true, value);
        if (inlineAutoSend.pending()) pauseInlineAutoSend();
    }

    private boolean canContinueDictation() {
        return !ending && panelView != null && panelView.isVoiceDeckVisible()
                && inlineVoice != null && inlineVoice.ownsDictation()
                && InlineAutoSend.canContinue(this, inlineVoice.state())
                && sessions.currentSelection(dictationSelection, panelKey);
    }

    private boolean validInlineCountdown() {
        return canDispatchInlineVoiceNow() && inlineAutoSend.matches(sessions.selectionEpoch(),
                sessions.target.key, sessions.policy(), sessions.draft(true).trim());
    }

    private boolean canDispatchInlineVoiceNow() {
        return canContinueDictation()
                && InlineAutoSend.allowed(relayStore.voiceAutoSend(), sessions.supportsTargetChecks(), sessions.blocked())
                && sessions.hasRemote() && sessions.backendReady(sessions.target.backend)
                && !panelView.currentInputText().isEmpty()
                && panelView.currentInputText().equals(sessions.draft(true).trim());
    }

    private void startInlineAutoSendCountdown() {
        inlineAutoSend.arm(sessions.selectionEpoch(), panelKey, sessions.policy(), panelView.currentInputText());
        if (inlineVoice != null) inlineVoice.setPausedForAutoSend(true);
        inlineAutoSendRemaining = 3;
        main.post(inlineAutoSendTick);
    }

    private void cancelInlineAutoSend(boolean resumeIfListening) {
        dictationGeneration++;
        inlineAutoSend.cancel();
        main.removeCallbacks(inlineAutoSendTick);
        inlineAutoSendRemaining = 0;
        if (panelView != null) panelView.setAutoSendCountdown(0);
        if (resumeIfListening && inlineVoice != null && inlineVoice.isListening()) {
            if (canContinueDictation()) inlineVoice.setPausedForAutoSend(false);
            else inlineVoice.stopByUser("已暂停听写");
        }
    }

    private void pauseInlineAutoSend() {
        cancelInlineAutoSend(false);
        if (inlineVoice != null && inlineVoice.isListening()) inlineVoice.stopByUser("已暂停听写");
    }

    private void dispatchInlineVoiceDraft() {
        if (!inlineAutoSend.pending()) return;
        String payload = inlineAutoSend.take(canDispatchInlineVoiceNow(), sessions.selectionEpoch(),
                sessions.target.key, sessions.policy(), sessions.draft(true).trim());
        pauseInlineAutoSend();
        // Only CompanionSession may clear a matching draft after a receipt.
        // Rejections and uncertain outcomes keep both the editor and its backing draft.
        if (payload != null) submitTask(payload, "voice");
    }

    private void showRoleStrip() {
        if (mode == Mode.EXPANDED) return;
        if (floating != null) floating.surface.collapse();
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
        if (mode == Mode.EXPANDED || pending == null || (floating != null && sessions.enabled("overlayV2"))) return;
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
        bubble.addView(text(uiContext, "⚠ " + who + "有待审批任务", 12, 0xFF8A4B08, true));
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
        if (floating != null && floating.surface.tools != null && sessions.calling()) {
            if (mode == Mode.EXPANDED) collapseToPet();
            floating.surface.chooseRole(nextRole);
        } else sessions.setRole(nextRole);
    }
    private void performHandshake() { sessions.refresh(); }
    private boolean isBackendReady(String backendId) { return sessions.backendReady(backendId); }
    private void submitTask(String textValue, String inputMode) { sessions.submit(textValue, inputMode, null); }
    private void syncActiveSession() { sessions.sync(); }
    private void interruptActiveSession() { sessions.interrupt(); }
    private void respondApproval(String id, String decision) { sessions.answer(id, decision, null); }
    private void respondAnswers(String id, java.util.Map<String,String> answers) { sessions.answer(id, "", answers); }
    private void resetActiveSession() { sessions.newSession(); }

    @Override public void beforeNavigation() {
        cancelInlineAutoSend(false);
        replies.reset(inlineVoice);
        if (inlineVoice != null && inlineVoice.isListening()) inlineVoice.stopByUser("已暂停听写");
    }

    @Override public void sharedUserDraft() {
        if (floating == null || !floating.surface.chat() || inlineVoice != null
                || mode != Mode.COLLAPSED) changed();
    }

    @Override public void changed() {
        if (ending) return;
        CompanionSession.Target next = sessions.target;
        if (noticeSelection != sessions.selectionEpoch() || !noticeVoice.equals(sessions.voiceKey)) {
            noticeSelection = sessions.selectionEpoch();
            noticeVoice = sessions.voiceKey;
            panelId = UUID.randomUUID().toString();
            clearApprovalNotice();
            updateOngoingNotification();
        }
        if (!roleId.equals(next.role)) {
            roleId = next.role;
            if (petView != null) petView.setRole(roleId);
        }
        if (!panelKey.equals(next.key)) {
            beforeNavigation();
            panelKey = next.key;
        }
        if (inlineAutoSend.pending() && !validInlineCountdown()) {
            pauseInlineAutoSend();
        }
        if (panelView != null && !panelView.currentInputText().equals(sessions.draft(true).trim())) {
            panelView.restoreInput(sessions.draft(true), this::panelEdited);
        }
        if (handshake != sessions.handshake && sessions.handshake != null && sessions.handshake.supportsPetAssets
                && sceneCache != null) sceneCache.prefetchRole(roleId);
        handshake = sessions.handshake;
        remoteSessions = sessions.catalog;
        activeWorkspaceId = next.workspace;
        activeBackend = next.backend;
        submitting = sessions.busy();
        statusMessage = sessions.status;
        if (snapshot != sessions.snapshot) {
            snapshot = sessions.snapshot;
            if (snapshot != null) renderSnapshot(snapshot);
            else if (petView != null) {
                clearApprovalNotice();
                removeApprovalPeek();
                petView.setBadge(OverlayPetView.BADGE_IDLE, 0);
                petView.setWorkContext("", "", false);
            }
        }
        replies.update(sessions, inlineVoice, panelView != null && panelView.isVoiceDeckVisible()
                && !inlineAutoSend.pending() && relayStore.voiceSpeakReply());
        boolean listening = sessions.calling() && !sessions.paused && !sessions.muted && ("listening".equals(sessions.state) || "buffering".equals(sessions.state));
        boolean speaking = sessions.calling() && "speaking".equals(sessions.state);
        if ((voiceListening != listening || voiceSpeaking != speaking) && inlineVoice == null) applyVoiceState(listening, speaking);
        if (petView != null && inlineVoice == null) petView.syncDragon(sessions);
        refreshPanelUi();
    }

    private void clearApprovalNotice() {
        if (approvalId == null && lastNotifiedApprovalId.isEmpty()) return;
        approvalId = null;
        lastNotifiedApprovalId = "";
        NotificationManager manager = getSystemService(NotificationManager.class);
        if (manager != null) manager.cancel(NOTIF_APPROVAL);
    }

    private void renderSnapshot(RelayClient.SessionSnapshot next) {
        if (next.pending.isEmpty()) {
            clearApprovalNotice();
            removeApprovalPeek();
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
            } else {
                petView.setBadge(OverlayPetView.BADGE_IDLE, 0);
                petView.setWorkContext("", "", false);
            }
        }
        refreshPanelUi();
        updateOngoingNotification();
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
            if (inlineVoice != null || sessions == null || !sessions.calling() && (listening || speaking))
                petView.legacyVoice(listening, speaking);
            else petView.syncDragon(sessions);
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
                sessions);
    }

    private void ensureChannels() {
        NotificationManager nm = getSystemService(NotificationManager.class);
        if (nm == null) return;
        nm.createNotificationChannel(new NotificationChannel(
                CHANNEL_ONGOING, "AI 桌宠悬浮层", NotificationManager.IMPORTANCE_LOW));
        nm.createNotificationChannel(new NotificationChannel(
                CHANNEL_APPROVAL, "AI 远程任务审批提醒", NotificationManager.IMPORTANCE_HIGH));
    }

    // PendingIntent identity ignores extras. Use opaque data, never account or task IDs.
    private Intent overlayCommand(String action) {
        return new Intent(this, PetOverlayService.class).setAction(action)
                .setData(android.net.Uri.fromParts("kw-overlay", ACTION_STOP.equals(action) ? overlayId : panelId, null));
    }

    private boolean currentCommand(Intent intent) {
        if (!running || ending || activeInstance != this || intent.getData() == null) return false;
        if (ACTION_STOP.equals(intent.getAction())) return overlayCommand(ACTION_STOP).getData().equals(intent.getData());
        if (noticeSelection != sessions.selectionEpoch() || !noticeVoice.equals(sessions.voiceKey)) return false;
        return overlayCommand(ACTION_EXPAND).getData().equals(intent.getData())
                || (approvalId != null && android.net.Uri.fromParts("kw-overlay", approvalId, null).equals(intent.getData()));
    }

    private Notification buildOngoingNotification() {
        CompanionPicker.Role role = CompanionPicker.Role.find(roleId);
        String name = role != null ? role.name : "AI 桌宠";
        String body = snapshot != null
                ? snapshot.safeSummary()
                : "轻点悬浮宠交互";

        PendingIntent expandPi = PendingIntent.getService(this, 11,
                overlayCommand(ACTION_EXPAND),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent voicePi = PendingIntent.getActivity(this, 14,
                new Intent(this, VoiceInputActivity.class)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent stopPi = PendingIntent.getService(this, 12,
                overlayCommand(ACTION_STOP),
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
                .addAction(new Notification.Action.Builder(null, "任务听写", voicePi).build())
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
        approvalId = UUID.randomUUID().toString();
        PendingIntent expandPi = PendingIntent.getService(this, 21,
                new Intent(this, PetOverlayService.class).setAction(ACTION_EXPAND)
                        .setData(android.net.Uri.fromParts("kw-overlay", approvalId, null)),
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
            if (view == petView && floating != null) lp = floating.petLayout();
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
        clearApprovalNotice();
        GATE.cancel();
        main.removeCallbacks(watchdog);
        main.removeCallbacks(hidePeekTask);
        main.removeCallbacks(clearDoneBadgeTask);
        main.removeCallbacks(returnToIdleTask);
        stopAndReleaseInlineVoice();
        if (floating != null) { floating.destroy(); floating = null; }
        if (observing) { sessions.detach(this); observing = false; }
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

        super.onDestroy();
    }
}
