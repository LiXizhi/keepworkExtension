package com.keepwork.mobile;

import android.Manifest;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import static com.keepwork.mobile.PhoneUi.GREEN;
import static com.keepwork.mobile.PhoneUi.INK;
import static com.keepwork.mobile.PhoneUi.MINT;
import static com.keepwork.mobile.PhoneUi.MUTED;
import static com.keepwork.mobile.PhoneUi.PAPER;
import static com.keepwork.mobile.PhoneUi.WHITE;
import static com.keepwork.mobile.PhoneUi.dp;
import static com.keepwork.mobile.PhoneUi.pad;
import static com.keepwork.mobile.PhoneUi.surface;
import static com.keepwork.mobile.PhoneUi.text;

/**
 * Translucent foreground bottom-sheet Activity for Android 14/15-compliant continuous voice input.
 * Always releases microphone and audio focus on onStop(); never records silently in the background.
 */
public final class VoiceInputActivity extends Activity implements CompanionSession.Observer {
    private static final int REQ_RECORD_AUDIO = 942;
    private static final int TEAL_LISTEN = 0xFF0E7490;
    private static final int TEAL_BG = 0xFFE6F6F9;
    private static final int AMBER_BG = 0xFFFFF6E5;
    private static final int AMBER_BORDER = 0xFFD97706;
    private static final int AMBER_TEXT = 0xFF8A4B08;
    private static final int RED_BG = 0xFFFDECEC;
    private static final int RED_TEXT = 0xFFB91C1C;

    private final Handler main = new Handler(Looper.getMainLooper());
    private RelayStore relayStore;
    private CompanionSession sessions;
    private String draftKey = "";
    private long dictationEpoch = -1;
    private boolean resumed;
    private final InlineAutoSend autoSend = new InlineAutoSend();
    private android.app.AlertDialog review;
    private void cancelReview() {
        if (review != null) review.dismiss();
        review = null;
    }
    @Override public void beforeNavigation() {
        dictationEpoch = -1;
        cancelReview();
        cancelAutoSendCountdown(false);
        replies.reset(voice);
        if (voice != null && voice.isListening()) voice.stopByUser("任务目标已切换");
    }

    @Override public void changed() {
        if (isFinishing() || isDestroyed()) return;
        CompanionSession.Target t = sessions.target;
        if (!t.key.equals(draftKey) || (dictationEpoch >= 0 && dictationEpoch != sessions.selectionEpoch())) {
            beforeNavigation();
            draftKey = t.key;
        }
        String saved = sessions.draft(true);
        if (!draftInput.getText().toString().equals(saved)) {
            draftInput.setText(saved);
            draftInput.setSelection(saved.length());
        }
        applyRemoteState(new PetOverlayService.LiveState(t.role, t.host == null ? "" : t.host.label,
                t.backend, t.workspace, sessions.workspaceName(t.workspace), t.host != null,
                sessions.handshake != null && sessions.handshake.daemonOnline, sessions.backendReady(t.backend),
                sessions.busy() || sessions.stale, sessions.status, sessions.snapshot));
        if (autoSend.pending() && !canDispatchNow()) cancelAutoSendCountdown(false);
        replies.update(sessions, voice, resumed && hasWindowFocus() && review == null
                && !autoSend.pending() && speakReplyMode);
    }
    private SceneCache sceneCache;
    private VoiceSessionController voice;
    private VoiceSessionController.State voiceState = VoiceSessionController.State.IDLE;

    private PetAnimView avatar;
    private TextView titleView;
    private TextView routeView;
    private TextView stateBadge;
    private TextView voiceStatusLine;
    private ProgressBar levelBar;
    private TextView partialView;
    private EditText draftInput;
    private LinearLayout autoSendBar;
    private TextView autoSendLabel;
    private Button continuousToggle;
    private Button autoSendToggle;
    private Button speakReplyToggle;
    private LinearLayout approvalBox;
    private TextView remoteStatusView;
    private TextView latestReplyView;
    private Button micButton;
    private Button sendButton;
    private TextView realtimeStatusView;
    private TextView realtimeSubtitleView;
    private Button realtimeCallButton;
    private Button realtimeMuteButton;
    private boolean realtimeActive;
    private boolean realtimeMuted;
    private boolean realtimePaused;

    private final VoiceSessionService.StateListener realtimeListener =
            (st, active, muted, paused, statusLine, liveUser, liveAi, rms) -> runOnUiThread(() -> {
                if (isFinishing() || isDestroyed()) return;
                realtimeActive = active;
                if (active && autoSend.pending()) cancelAutoSendCountdown(false);
                realtimeMuted = muted;
                realtimePaused = paused;
                if (realtimeStatusView != null) {
                    realtimeStatusView.setText(statusLine == null || statusLine.isEmpty() ? "豆包实时语音待命（锁屏/后台可用）" : statusLine);
                }
                if (realtimeSubtitleView != null) {
                    StringBuilder sb = new StringBuilder();
                    if (liveUser != null && !liveUser.isEmpty()) sb.append("你：").append(liveUser);
                    if (liveAi != null && !liveAi.isEmpty()) {
                        if (sb.length() > 0) sb.append("\n");
                        sb.append("桌宠：").append(liveAi);
                    }
                    if (sb.length() > 0) {
                        realtimeSubtitleView.setText(sb.toString());
                        realtimeSubtitleView.setVisibility(View.VISIBLE);
                    } else {
                        realtimeSubtitleView.setVisibility(View.GONE);
                    }
                }
                if (realtimeCallButton != null) {
                    realtimeCallButton.setText(active ? "挂断实时语音" : "开启豆包实时语音");
                    realtimeCallButton.setTextColor(active ? RED_TEXT : WHITE);
                    realtimeCallButton.setBackground(surface(this, active ? RED_BG : TEAL_LISTEN, 10, active));
                }
                if (realtimeMuteButton != null) {
                    realtimeMuteButton.setVisibility(active ? View.VISIBLE : View.GONE);
                    if (paused) realtimeMuteButton.setText("继续通话");
                    else realtimeMuteButton.setText(muted ? "取消静音" : "静音");
                }
                if (active && levelBar != null) {
                    levelBar.setProgress(Math.round(Math.min(1f, Math.max(0f, rms)) * 100f));
                }
            });

    private boolean continuousMode = true;
    private boolean autoSendMode;
    private boolean speakReplyMode;
    private int autoSendRemaining;
    private final TaskReplySpeech replies = new TaskReplySpeech();
    private PetOverlayService.LiveState remoteState;

    private final Runnable autoSendTick = new Runnable() {
        @Override
        public void run() {
            if (!autoSend.pending()) return;
            if (!canDispatchNow()) { cancelAutoSendCountdown(false); return; }
            if (autoSendRemaining <= 0) {
                dispatchAutoSend();
                return;
            }
            autoSendLabel.setText(autoSendRemaining + " 秒后自动发送给电脑…");
            autoSendRemaining--;
            main.postDelayed(this, 1000L);
        }
    };

    private final PetOverlayService.StateListener remoteListener = state -> runOnUiThread(() -> {
        if (!isFinishing() && !isDestroyed()) applyRemoteState(state);
    });

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        relayStore = new RelayStore(this);
        try {
            sceneCache = SceneCache.shared(this);
        } catch (Exception ignored) {
            sceneCache = null;
        }
        continuousMode = relayStore.voiceContinuous();
        autoSendMode = relayStore.voiceAutoSend();
        speakReplyMode = relayStore.voiceSpeakReply();

        sessions = CompanionSession.get(this);
        buildUi();
        draftInput.addTextChangedListener(new android.text.TextWatcher() {
            public void beforeTextChanged(CharSequence c, int b, int e, int i) {}
            public void onTextChanged(CharSequence c, int b, int e, int i) {}
            public void afterTextChanged(android.text.Editable value) {
                cancelReview();
                if (autoSend.pending()) cancelAutoSendCountdown(false);
                if (sessions.target.key.equals(draftKey)) sessions.draft(true, value.toString());
            }
        });
        voice = new VoiceSessionController(this, new VoiceSessionController.Listener() {
            @Override
            public void onStateChanged(VoiceSessionController.State state, String message) {
                runOnUiThread(() -> {
                    if (isFinishing() || isDestroyed()) return;
                    voiceState = state;
                    if (autoSend.pending() && !canDispatchNow()) cancelAutoSendCountdown(false);
                    PetOverlayService.setVoiceState(
                            state == VoiceSessionController.State.LISTENING,
                            voice.replyAudible());
                    syncAvatarState();
                    renderVoiceState(state, message);
                    renderLatestReply(sessions.snapshot);
                });
            }

            @Override
            public void onPartialTranscript(String partial) {
                runOnUiThread(() -> {
                    if (isFinishing() || isDestroyed()) return;
                    if (partial == null || partial.isEmpty()) {
                        partialView.setVisibility(View.GONE);
                    } else {
                        partialView.setText("实时识别：" + partial);
                        partialView.setVisibility(View.VISIBLE);
                    }
                });
            }

            @Override
            public void onFinalUtterance(String utterance) {
                runOnUiThread(() -> {
                    if (!acceptsUtterance(utterance) || !voice.ownsDictation()) return;
                    appendUtterance(utterance);
                    if (canDispatchNow()) startAutoSendCountdown();
                });
            }

            @Override
            public void onRecoveredUtterance(String utterance) {
                runOnUiThread(() -> {
                    if (!acceptsUtterance(utterance)) return;
                    // Recognition failed. Keep the partial text for manual review only.
                    dictationEpoch = -1;
                    appendUtterance(utterance);
                });
            }

            @Override
            public void onLevelChanged(float normalizedLevel) {
                runOnUiThread(() -> {
                    if (!isFinishing() && !isDestroyed()) {
                        levelBar.setProgress(Math.round(normalizedLevel * 100f));
                        if (avatar != null) avatar.setVoiceLevel(normalizedLevel);
                        PetOverlayService.setVoiceLevel(normalizedLevel);
                    }
                });
            }
        });
        voice.setContinuousMode(continuousMode);
        refreshToggleChips();

        if (!voice.isSpeechServiceAvailable()) {
            renderVoiceState(VoiceSessionController.State.UNAVAILABLE,
                    "当前设备未检测到系统语音识别服务，可直接输入或粘贴文字任务");
        } else {
            renderVoiceState(VoiceSessionController.State.IDLE,
                    "轻点下方「开始说话」启动连续语音输入（仅前台收音，切后台自动释放麦克风）");
        }
        PetOverlayService.LiveState current = PetOverlayService.currentLiveState();
        if (current != null) applyRemoteState(current);
        else renderFallbackRoute();
    }

    @Override
    protected void onStart() {
        super.onStart();
        PetOverlayService.setVoiceSheetOpen(true);
        if (avatar != null) avatar.setAnimVisible(true);
        sessions.observe(this);
        VoiceSessionService.setListener(realtimeListener);
    }

    @Override
    protected void onResume() {
        super.onResume();
        resumed = true;
    }

    @Override
    protected void onPause() {
        resumed = false;
        dictationEpoch = -1;
        cancelReview();
        cancelAutoSendCountdown(false);
        replies.reset(voice);
        if (voice != null) voice.pauseForBackground();
        super.onPause();
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (!hasFocus && autoSend.pending()) cancelAutoSendCountdown(false);
    }

    @Override
    protected void onStop() {
        cancelReview();
        cancelAutoSendCountdown(false);
        sessions.detach(this);
        VoiceSessionService.setListener(null);
        if (voice != null) voice.pauseForBackground();
        PetOverlayService.setVoiceState(false, false);
        PetOverlayService.setVoiceSheetOpen(false);
        if (avatar != null) avatar.setAnimVisible(false);
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        cancelAutoSendCountdown(false);
        if (voice != null) voice.destroy();
        if (avatar != null) avatar.destroy();
        PetOverlayService.setVoiceState(false, false);
        PetOverlayService.setVoiceSheetOpen(false);
        super.onDestroy();
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode != REQ_RECORD_AUDIO) return;
        boolean granted = grantResults != null && grantResults.length > 0
                && grantResults[0] == PackageManager.PERMISSION_GRANTED;
        if (granted) {
            renderVoiceState(VoiceSessionController.State.IDLE, "已授权，点「开始说话」后听写");
        } else {
            boolean showRationale = shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO);
            renderVoiceState(VoiceSessionController.State.PAUSED,
                    showRationale ? "未授予麦克风权限，仍可手动输入文字任务"
                            : "麦克风权限已被系统禁止，请在应用设置中开启");
            if (!showRationale) {
                new AlertDialog.Builder(this)
                        .setTitle("需要麦克风权限")
                        .setMessage("请在系统应用设置中开启「麦克风」权限后，再使用连续语音输入。")
                        .setNegativeButton("取消", null)
                        .setPositiveButton("前往设置", (d, w) -> {
                            try {
                                startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                                        Uri.parse("package:" + getPackageName())));
                            } catch (ActivityNotFoundException ignored) {
                            }
                        })
                        .show();
            }
        }
    }

    private void buildUi() {
        FrameLayout scrim = new FrameLayout(this);
        scrim.setBackgroundColor(0x00000000);
        scrim.setOnClickListener(v -> finish());
        scrim.setOnApplyWindowInsetsListener((view, insets) -> {
            int bottom = 0;
            if (android.os.Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets sys = insets.getInsets(
                        android.view.WindowInsets.Type.systemBars() | android.view.WindowInsets.Type.ime());
                bottom = sys.bottom;
            } else {
                bottom = insets.getSystemWindowInsetBottom();
            }
            view.setPadding(0, 0, 0, bottom);
            return insets;
        });
        setContentView(scrim);

        ScrollView scroll = new ScrollView(this);
        scroll.setFillViewport(false);
        FrameLayout.LayoutParams scrollLp = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.BOTTOM);
        int margin = dp(this, 10);
        scrollLp.setMargins(margin, dp(this, 48), margin, dp(this, 14));
        scrim.addView(scroll, scrollLp);

        LinearLayout sheet = new LinearLayout(this);
        sheet.setOrientation(LinearLayout.VERTICAL);
        sheet.setBackground(surface(this, PAPER, 22, true));
        sheet.setElevation(dp(this, 12));
        pad(sheet, 14, 12);
        sheet.setClickable(true);
        scroll.addView(sheet, new ScrollView.LayoutParams(-1, -2));

        // Header
        LinearLayout header = new LinearLayout(this);
        header.setGravity(Gravity.CENTER_VERTICAL);
        sheet.addView(header, new LinearLayout.LayoutParams(-1, -2));

        avatar = new PetAnimView(this, sceneCache);
        header.addView(avatar, new LinearLayout.LayoutParams(dp(this, 52), dp(this, 52)));

        LinearLayout titles = new LinearLayout(this);
        titles.setOrientation(LinearLayout.VERTICAL);
        titles.setPadding(dp(this, 8), 0, dp(this, 8), 0);
        header.addView(titles, new LinearLayout.LayoutParams(0, -2, 1));
        titleView = text(this, "连续语音指令", 16, INK, true);
        routeView = text(this, "正在同步路由…", 12, MUTED, false);
        titles.addView(titleView);
        titles.addView(routeView);

        stateBadge = text(this, "待命", 11, GREEN, true);
        stateBadge.setBackground(surface(this, MINT, 10, false));
        pad(stateBadge, 8, 4);
        header.addView(stateBadge);

        Button closeBtn = compactChip("收起", WHITE, MUTED, true);
        closeBtn.setOnClickListener(v -> finish());
        header.addView(closeBtn, marginStart(6));

        // Background Doubao S2S 3.0 Pro realtime voice call card
        LinearLayout rtCard = new LinearLayout(this);
        rtCard.setOrientation(LinearLayout.VERTICAL);
        rtCard.setBackground(surface(this, TEAL_BG, 14, false));
        pad(rtCard, 10, 8);
        LinearLayout rtTop = new LinearLayout(this);
        rtTop.setGravity(Gravity.CENTER_VERTICAL);
        realtimeStatusView = text(this, "豆包实时语音通话（支持锁屏/后台持续监听 + Mac 语音操控）", 12, TEAL_LISTEN, true);
        rtTop.addView(realtimeStatusView, new LinearLayout.LayoutParams(0, -2, 1));
        realtimeMuteButton = compactChip("静音", WHITE, TEAL_LISTEN, true);
        realtimeMuteButton.setVisibility(View.GONE);
        realtimeMuteButton.setOnClickListener(v -> {
            sessions.voiceAction(realtimePaused ? VoiceSessionService.ACTION_RESUME : VoiceSessionService.ACTION_TOGGLE_MUTE);
        });
        rtTop.addView(realtimeMuteButton, marginStart(6));
        realtimeCallButton = compactChip("开启豆包实时语音", TEAL_LISTEN, WHITE, false);
        realtimeCallButton.setOnClickListener(v -> handleRealtimeCallToggle());
        rtTop.addView(realtimeCallButton, marginStart(6));
        rtCard.addView(rtTop, new LinearLayout.LayoutParams(-1, -2));

        realtimeSubtitleView = text(this, "", 12, INK, false);
        realtimeSubtitleView.setVisibility(View.GONE);
        rtCard.addView(realtimeSubtitleView, topMargin(4));
        sheet.addView(rtCard, topMargin(8));

        // Audio meter + voice status
        levelBar = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
        levelBar.setMax(100);
        levelBar.setProgress(0);
        LinearLayout.LayoutParams barLp = new LinearLayout.LayoutParams(-1, dp(this, 6));
        barLp.topMargin = dp(this, 10);
        sheet.addView(levelBar, barLp);

        voiceStatusLine = text(this, "", 12, MUTED, false);
        sheet.addView(voiceStatusLine, topMargin(6));

        partialView = text(this, "", 13, TEAL_LISTEN, true);
        partialView.setBackground(surface(this, TEAL_BG, 10, false));
        pad(partialView, 10, 6);
        partialView.setVisibility(View.GONE);
        sheet.addView(partialView, topMargin(6));

        // Continuous editable draft
        draftInput = new EditText(this);
        draftInput.setBackground(surface(this, WHITE, 14, true));
        pad(draftInput, 12, 10);
        draftInput.setTextSize(15);
        draftInput.setTextColor(INK);
        draftInput.setHintTextColor(MUTED);
        draftInput.setHint("说出的内容会连续累积在这里，也可直接手动微调…");
        draftInput.setMinLines(3);
        draftInput.setMaxLines(6);
        draftInput.setGravity(Gravity.TOP | Gravity.START);
        draftInput.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE
                | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
        sheet.addView(draftInput, topMargin(8));

        // Auto-send countdown bar (hidden unless active)
        autoSendBar = new LinearLayout(this);
        autoSendBar.setGravity(Gravity.CENTER_VERTICAL);
        autoSendBar.setBackground(surface(this, MINT, 12, false));
        pad(autoSendBar, 10, 6);
        autoSendBar.setVisibility(View.GONE);
        autoSendLabel = text(this, "", 12, GREEN, true);
        autoSendBar.addView(autoSendLabel, new LinearLayout.LayoutParams(0, -2, 1));
        Button cancelAuto = compactChip("取消", WHITE, RED_TEXT, true);
        cancelAuto.setOnClickListener(v -> cancelAutoSendCountdown(false));
        autoSendBar.addView(cancelAuto, marginStart(6));
        Button nowAuto = compactChip("立即发", GREEN, WHITE, false);
        nowAuto.setOnClickListener(v -> dispatchAutoSend());
        autoSendBar.addView(nowAuto, marginStart(6));
        sheet.addView(autoSendBar, topMargin(6));

        // Toggle chips row
        LinearLayout toggles = new LinearLayout(this);
        toggles.setGravity(Gravity.CENTER_VERTICAL);
        continuousToggle = compactChip("连续监听：开", MINT, GREEN, false);
        continuousToggle.setOnClickListener(v -> {
            continuousMode = !continuousMode;
            relayStore.setVoiceContinuous(continuousMode);
            if (voice != null) voice.setContinuousMode(continuousMode);
            refreshToggleChips();
        });
        toggles.addView(continuousToggle, new LinearLayout.LayoutParams(0, -2, 1));

        autoSendToggle = compactChip("停顿自动发：关", WHITE, MUTED, true);
        autoSendToggle.setOnClickListener(v -> {
            autoSendMode = !autoSendMode;
            relayStore.setVoiceAutoSend(autoSendMode);
            if (!autoSendMode) cancelAutoSendCountdown(true);
            refreshToggleChips();
        });
        LinearLayout.LayoutParams midToggleLp = new LinearLayout.LayoutParams(0, -2, 1);
        midToggleLp.setMarginStart(dp(this, 6));
        toggles.addView(autoSendToggle, midToggleLp);

        speakReplyToggle = compactChip("播报回复：关", WHITE, MUTED, true);
        speakReplyToggle.setOnClickListener(v -> {
            speakReplyMode = !speakReplyMode;
            relayStore.setVoiceSpeakReply(speakReplyMode);
            if (!speakReplyMode && voice != null) voice.stopSpeaking();
            refreshToggleChips();
        });
        toggles.addView(speakReplyToggle, midToggleLp);
        sheet.addView(toggles, topMargin(8));

        // Pending approval card synced from PetOverlayService
        approvalBox = new LinearLayout(this);
        approvalBox.setOrientation(LinearLayout.VERTICAL);
        approvalBox.setVisibility(View.GONE);
        sheet.addView(approvalBox, topMargin(8));

        // Live remote status & latest reply preview
        remoteStatusView = text(this, "", 12, MUTED, false);
        remoteStatusView.setVisibility(View.GONE);
        sheet.addView(remoteStatusView, topMargin(6));

        latestReplyView = text(this, "", 12, INK, false);
        latestReplyView.setBackground(surface(this, WHITE, 12, true));
        pad(latestReplyView, 10, 8);
        latestReplyView.setMaxLines(4);
        latestReplyView.setOnClickListener(v -> {
            if (!resumed || !hasWindowFocus() || voice == null) return;
            if (voice.state() == VoiceSessionController.State.SPEAKING) voice.stopSpeaking();
            else if (TaskReplySpeech.hasReply(sessions) && !autoSend.pending() && review == null)
                replies.replay(sessions, voice);
        });
        latestReplyView.setVisibility(View.GONE);
        sheet.addView(latestReplyView, topMargin(6));

        // Primary bottom action bar
        LinearLayout actions = new LinearLayout(this);
        actions.setGravity(Gravity.CENTER_VERTICAL);
        micButton = compactChip("开始说话", TEAL_LISTEN, WHITE, false);
        micButton.setMinHeight(dp(this, 44));
        micButton.setTextSize(14);
        micButton.setOnClickListener(v -> handleMicButton());
        actions.addView(micButton, new LinearLayout.LayoutParams(0, -2, 1.3f));

        sendButton = compactChip("发送任务", GREEN, WHITE, false);
        sendButton.setMinHeight(dp(this, 44));
        sendButton.setTextSize(14);
        sendButton.setOnClickListener(v -> handleSendOrInterrupt());
        LinearLayout.LayoutParams sendLp = new LinearLayout.LayoutParams(0, -2, 1f);
        sendLp.setMarginStart(dp(this, 8));
        actions.addView(sendButton, sendLp);

        Button clearBtn = compactChip("清空", WHITE, MUTED, true);
        clearBtn.setMinHeight(dp(this, 44));
        clearBtn.setOnClickListener(v -> {
            cancelAutoSendCountdown(true);
            draftInput.setText("");
        });
        actions.addView(clearBtn, marginStart(6));

        sheet.addView(actions, topMargin(10));
    }

    private void handleRealtimeCallToggle() {
        cancelAutoSendCountdown(false);
        if (realtimeActive || VoiceSessionService.isRunning()) {
            sessions.hangup();
            return;
        }
        replies.reset(voice);
        if (voice != null && voice.isListening()) {
            voice.stopByUser("已切换至豆包实时语音通话");
        }
        CompanionActivity.launch(this, true, "");
        finish();
    }

    private void handleMicButton() {
        if (autoSend.pending()) { cancelAutoSendCountdown(false); return; }
        if (voice == null) return;
        if (voice.isListening()) {
            voice.stopByUser("已暂停收音，可继续编辑或发送");
            return;
        }
        if (voice.state() == VoiceSessionController.State.SPEAKING) {
            voice.stopSpeaking();
        }
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, REQ_RECORD_AUDIO);
            return;
        }
        if (!resumed || sessions.switching || !sessions.target.key.equals(draftKey)) return;
        dictationEpoch = sessions.selectionEpoch();
        if (!voice.startByUser()) dictationEpoch = -1;
    }

    private void handleSendOrInterrupt() {
        cancelAutoSendCountdown(false);
        if (!sessions.supportsTargetChecks()) { sessions.notice("请连接支持目标校验的电脑"); return; }
        if (remoteState != null && remoteState.snapshot != null && remoteState.snapshot.isActive()) {
            sessions.interrupt();
            return;
        }
        String value = draftInput.getText().toString().trim();
        if (!V5Stage.enabled(this) || value.isEmpty()) { dispatchCurrentDraft(); return; }
        if (sessions.switching || review != null) return;
        if (voice != null && voice.isListening()) voice.stopByUser("暂停听写，请核对任务");
        long epoch = sessions.selectionEpoch();
        String owner = sessions.target.key;
        String policy = sessions.policy();
        review = new android.app.AlertDialog.Builder(this).setTitle("核对电脑任务")
                .setMessage(sessions.label(sessions.target) + "\n目录标识  " + sessions.target.workspace + "\n\n" + value)
                .setNegativeButton("取消", null)
                .setPositiveButton("确认派发", (dialog, which) -> {
                    if (review == dialog && resumed && !isFinishing() && !isDestroyed()
                            && sessions.currentSelection(epoch, owner) && sessions.supportsTargetChecks()
                            && policy.equals(sessions.policy()) && value.equals(sessions.draft(true).trim())
                            && value.equals(draftInput.getText().toString().trim()))
                        dispatchCurrentDraft();
                    else sessions.notice("任务或目标已变化，请重新核对");
                }).create();
        review.setOnDismissListener(dialog -> { if (review == dialog) review = null; });
        review.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
        review.show();
    }

    private void dispatchCurrentDraft() {
        if (remoteState != null && (remoteState.submitting || (remoteState.snapshot != null
                && remoteState.snapshot.blocksSubmission()))) return;
        String textValue = draftInput.getText().toString().trim();
        if (textValue.isEmpty()) {
            Toast.makeText(this, "请先说出或输入任务内容", Toast.LENGTH_SHORT).show();
            return;
        }
        if (voice != null && voice.isListening()) voice.stopByUser("暂停听写，等待电脑接收");
        sessions.submit(textValue, "voice", null);
    }

    private boolean acceptsUtterance(String utterance) {
        return resumed && !isFinishing() && !isDestroyed() && !autoSend.pending()
                && utterance != null && !utterance.trim().isEmpty()
                && sessions.currentSelection(dictationEpoch, draftKey);
    }

    private boolean canDispatchNow() {
        if (!resumed || !hasWindowFocus() || isFinishing() || isDestroyed() || review != null
                || voice == null || !voice.ownsDictation() || !InlineAutoSend.canContinue(this, voice.state())
                || !InlineAutoSend.allowed(autoSendMode && relayStore.voiceAutoSend(),
                        sessions.supportsTargetChecks(), sessions.blocked())
                || !sessions.hasRemote() || !sessions.backendReady(sessions.target.backend)
                || !sessions.currentSelection(dictationEpoch, draftKey)) return false;
        String value = draftInput.getText().toString().trim();
        return !value.isEmpty() && value.equals(sessions.draft(true).trim())
                && (!autoSend.pending() || autoSend.matches(dictationEpoch, draftKey, sessions.policy(), value));
    }

    private void appendUtterance(String utterance) {
        if (utterance == null || utterance.trim().isEmpty()) return;
        String current = draftInput.getText().toString().trim();
        String merged = current.isEmpty() ? utterance.trim() : (current + "\n" + utterance.trim());
        draftInput.setText(merged);
        draftInput.setSelection(merged.length());
    }

    private void startAutoSendCountdown() {
        main.removeCallbacks(autoSendTick);
        autoSend.arm(dictationEpoch, draftKey, sessions.policy(), draftInput.getText().toString().trim());
        voice.setPausedForAutoSend(true);
        autoSendRemaining = 2;
        autoSendBar.setVisibility(View.VISIBLE);
        autoSendTick.run();
    }

    private void dispatchAutoSend() {
        if (!autoSend.pending()) return;
        String payload = autoSend.take(canDispatchNow(), sessions.selectionEpoch(), sessions.target.key,
                sessions.policy(), sessions.draft(true).trim());
        finishCountdown(false);
        if (payload != null) sessions.submit(payload, "voice", null);
    }

    private void cancelAutoSendCountdown(boolean resumeMicIfListening) {
        if (!autoSend.pending()) return;
        autoSend.cancel();
        finishCountdown(resumeMicIfListening);
    }

    private void finishCountdown(boolean resumeMicIfListening) {
        main.removeCallbacks(autoSendTick);
        autoSendBar.setVisibility(View.GONE);
        if (resumeMicIfListening && resumed && continuousMode && voice.isListening()
                && voice.ownsDictation() && InlineAutoSend.canContinue(this, voice.state())) {
            voice.setPausedForAutoSend(false);
        } else {
            dictationEpoch = -1;
            if (voice.isListening()) voice.stopByUser("已暂停听写");
        }
    }

    private void refreshToggleChips() {
        styleToggle(continuousToggle, "连续监听：" + (continuousMode ? "开" : "关"), continuousMode);
        boolean available = sessions.supportsTargetChecks();
        autoSendToggle.setEnabled(available);
        styleToggle(autoSendToggle, available ? "停顿自动发：" + (autoSendMode ? "开" : "关") : "停顿自动发：不可用",
                available && autoSendMode);
        styleToggle(speakReplyToggle, "播报回复：" + (speakReplyMode ? "开" : "关"), speakReplyMode);
    }

    private void styleToggle(Button btn, String label, boolean on) {
        btn.setText(label);
        btn.setTextColor(on ? GREEN : MUTED);
        btn.setBackground(surface(this, on ? MINT : WHITE, 10, !on));
    }

    private void renderVoiceState(VoiceSessionController.State state, String message) {
        voiceStatusLine.setText(message == null ? "" : message);
        switch (state) {
            case LISTENING:
                stateBadge.setText("收音中");
                stateBadge.setTextColor(WHITE);
                stateBadge.setBackground(surface(this, TEAL_LISTEN, 10, false));
                micButton.setText("暂停收音");
                micButton.setTextColor(RED_TEXT);
                micButton.setBackground(surface(this, RED_BG, 12, true));
                break;
            case SPEAKING:
                stateBadge.setText("播报中");
                micButton.setEnabled(true);
                micButton.setAlpha(1f);
                stateBadge.setTextColor(GREEN);
                stateBadge.setBackground(surface(this, MINT, 10, false));
                micButton.setText("打断并说话");
                micButton.setTextColor(WHITE);
                micButton.setBackground(surface(this, TEAL_LISTEN, 12, false));
                break;
            case UNAVAILABLE:
                stateBadge.setText("无语音服务");
                stateBadge.setTextColor(AMBER_TEXT);
                stateBadge.setBackground(surface(this, AMBER_BG, 10, false));
                micButton.setText("语音服务不可用");
                micButton.setEnabled(false);
                micButton.setAlpha(0.55f);
                break;
            case PAUSED:
                stateBadge.setText("已暂停");
                stateBadge.setTextColor(AMBER_TEXT);
                stateBadge.setBackground(surface(this, AMBER_BG, 10, false));
                micButton.setEnabled(true);
                micButton.setAlpha(1f);
                micButton.setText("继续说话");
                micButton.setTextColor(WHITE);
                micButton.setBackground(surface(this, TEAL_LISTEN, 12, false));
                break;
            default:
                stateBadge.setText("待命");
                stateBadge.setTextColor(GREEN);
                stateBadge.setBackground(surface(this, MINT, 10, false));
                micButton.setEnabled(true);
                micButton.setAlpha(1f);
                micButton.setText("开始说话");
                micButton.setTextColor(WHITE);
                micButton.setBackground(surface(this, TEAL_LISTEN, 12, false));
                break;
        }
    }

    private void renderFallbackRoute() {
        String savedRole = getSharedPreferences("working-pet", MODE_PRIVATE).getString("role", "gpt");
        CompanionPicker.Role role = CompanionPicker.Role.find(savedRole);
        if (role == null) role = CompanionPicker.Role.GPT;
        avatar.setRole(role.id);
        syncAvatarState();
        titleView.setText(role.name + " · 连续语音");
        routeView.setText(PetOverlayService.isRunning() ? "正在同步连接…" : "请先在主界面开启悬浮桌宠");
    }

    private void syncAvatarState() {
        if (avatar == null) return;
        if (voiceState == VoiceSessionController.State.LISTENING) {
            avatar.setState(PetState.LISTENING);
            return;
        }
        if (voiceState == VoiceSessionController.State.SPEAKING) {
            avatar.setState(voice.replyAudible() ? PetState.SPEAKING : PetState.THINKING);
            return;
        }
        if (remoteState != null && remoteState.snapshot != null) {
            RelayClient.SessionSnapshot snap = remoteState.snapshot;
            if (!snap.pending.isEmpty()) {
                avatar.setState(PetState.WAITING_APPROVAL);
                return;
            }
            if (snap.isActive()) {
                avatar.setState(PetState.THINKING);
                return;
            }
            if ("error".equals(snap.status) || "failed".equals(snap.status) || "uncertain".equals(snap.status) || "interrupted".equals(snap.status)) {
                avatar.setState(PetState.ERROR);
                return;
            }
            if ("completed".equals(snap.status)) {
                avatar.setState(PetState.HAPPY);
                return;
            }
        }
        avatar.setState(PetState.IDLE);
    }

    private void applyRemoteState(PetOverlayService.LiveState state) {
        remoteState = state;
        CompanionPicker.Role role = CompanionPicker.Role.find(state.roleId);
        if (role == null) role = CompanionPicker.Role.GPT;
        avatar.setRole(role.id);
        syncAvatarState();
        titleView.setText(role.name + " · 连续语音");

        if (!state.hostConfigured) {
            routeView.setText("未配对电脑 · 请先在主界面配置远程电脑");
        } else {
            String ws = state.workspaceName == null || state.workspaceName.isEmpty() ? "未选工作区" : state.workspaceName;
            routeView.setText(state.hostLabel + " · " + RelayStore.backendDisplayName(state.backendId) + " · " + ws);
        }

        boolean readOnly = state.hostConfigured && !sessions.supportsTargetChecks();
        autoSendMode = relayStore.voiceAutoSend();
        speakReplyMode = relayStore.voiceSpeakReply();
        refreshToggleChips();
        if (readOnly && sessions.handshake != null) {
            remoteStatusView.setText("电脑未提供目标校验，任务只读。可继续听写和编辑草稿。");
            remoteStatusView.setVisibility(View.VISIBLE);
        } else if (state.statusMessage != null && !state.statusMessage.isEmpty()) {
            remoteStatusView.setText("远端状态：" + state.statusMessage);
            remoteStatusView.setVisibility(View.VISIBLE);
        } else {
            remoteStatusView.setVisibility(View.GONE);
        }

        boolean active = state.snapshot != null && state.snapshot.isActive();
        boolean uncertain = state.snapshot != null && "uncertain".equals(state.snapshot.status);
        sendButton.setEnabled(state.hostConfigured && !readOnly && !uncertain && (!state.submitting || active));
        sendButton.setText(readOnly ? "只读" : uncertain ? "待确认" : active ? "中断任务" : (state.submitting ? "发送中" : "发送任务"));
        sendButton.setTextColor(active ? RED_TEXT : WHITE);
        sendButton.setBackground(surface(this, active ? RED_BG : GREEN, 12, active));

        renderApprovals(state.snapshot);
        renderLatestReply(state.snapshot);
    }

    private void renderApprovals(RelayClient.SessionSnapshot snap) {
        approvalBox.removeAllViews();
        if (snap == null || snap.pending.isEmpty()) {
            approvalBox.setVisibility(View.GONE);
            return;
        }
        approvalBox.setVisibility(View.VISIBLE);
        int total = snap.pending.size();
        for (int i = 0; i < total; i++) {
            RelayClient.PendingApproval item = snap.pending.get(i);
            LinearLayout card = new LinearLayout(this);
            card.setOrientation(LinearLayout.VERTICAL);
            GradientDrawable bg = new GradientDrawable();
            bg.setColor(AMBER_BG);
            bg.setCornerRadius(dp(this, 12));
            bg.setStroke(dp(this, 1), AMBER_BORDER);
            card.setBackground(bg);
            pad(card, 10, 8);

            String extra = total > 1 ? "（" + (i + 1) + "/" + total + "）" : "";
            card.addView(text(this, "⚠ " + item.title + extra, 13, AMBER_TEXT, true));
            TextView detail = text(this, item.detail, 12, INK, false);
            detail.setTypeface(Typeface.MONOSPACE);
            detail.setMaxLines(3);
            card.addView(detail, topMargin(4));

            if (!item.hasQuestions && sessions.supportsTargetChecks()) {
                LinearLayout btns = new LinearLayout(this);
                card.addView(btns, topMargin(8));
                Button allow = compactChip("允许", GREEN, WHITE, false);
                allow.setOnClickListener(v -> sessions.answer(item.id, "accept", null));
                btns.addView(allow, new LinearLayout.LayoutParams(0, -2, 1));

                Button decline = compactChip("拒绝", WHITE, RED_TEXT, true);
                decline.setOnClickListener(v -> sessions.answer(item.id, "decline", null));
                LinearLayout.LayoutParams gap = new LinearLayout.LayoutParams(0, -2, 1);
                gap.setMarginStart(dp(this, 6));
                btns.addView(decline, gap);
            }
            LinearLayout.LayoutParams clp = new LinearLayout.LayoutParams(-1, -2);
            if (i > 0) clp.topMargin = dp(this, 6);
            approvalBox.addView(card, clp);
        }
    }

    private void renderLatestReply(RelayClient.SessionSnapshot snap) {
        if (snap == null || snap.messages.isEmpty()) {
            latestReplyView.setVisibility(View.GONE);
            return;
        }
        RelayClient.ChatMessage latestAssistant = null;
        for (int i = snap.messages.size() - 1; i >= 0; i--) {
            RelayClient.ChatMessage m = snap.messages.get(i);
            if ("assistant".equals(m.role) && m.text != null && !m.text.isEmpty()) {
                latestAssistant = m;
                break;
            }
        }
        if (latestAssistant == null) {
            latestReplyView.setVisibility(View.GONE);
            return;
        }
        boolean available = snap == sessions.snapshot && TaskReplySpeech.hasReply(sessions);
        String label = voiceState == VoiceSessionController.State.SPEAKING ? "点按停止播报" : "点按朗读";
        latestReplyView.setText((available ? "最近回复 · " + label + "\n" : "最近回复：") + latestAssistant.text);
        latestReplyView.setClickable(available);
        latestReplyView.setVisibility(View.VISIBLE);
    }

    private Button compactChip(String label, int fill, int color, boolean border) {
        Button b = new Button(this);
        b.setText(label);
        b.setTextSize(12);
        b.setTextColor(color);
        b.setAllCaps(false);
        b.setSingleLine(true);
        b.setMinWidth(0);
        b.setMinimumWidth(0);
        b.setMinHeight(dp(this, 34));
        b.setMinimumHeight(dp(this, 34));
        b.setStateListAnimator(null);
        b.setBackground(surface(this, fill, 10, border));
        pad(b, 10, 4);
        return b;
    }

    private LinearLayout.LayoutParams marginStart(int dpVal) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-2, -2);
        lp.setMarginStart(dp(this, dpVal));
        return lp;
    }

    private LinearLayout.LayoutParams topMargin(int dpVal) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-1, -2);
        lp.topMargin = dp(this, dpVal);
        return lp;
    }
}
