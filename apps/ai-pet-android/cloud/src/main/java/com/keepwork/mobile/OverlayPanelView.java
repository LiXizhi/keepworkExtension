package com.keepwork.mobile;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Typeface;
import android.text.InputType;
import android.util.Base64;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.Button;
import android.widget.EditText;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.ScrollView;
import android.widget.TextView;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import static com.keepwork.mobile.PhoneUi.GREEN;
import static com.keepwork.mobile.PhoneUi.INK;
import static com.keepwork.mobile.PhoneUi.LINE;
import static com.keepwork.mobile.PhoneUi.MINT;
import static com.keepwork.mobile.PhoneUi.MUTED;
import static com.keepwork.mobile.PhoneUi.PAPER;
import static com.keepwork.mobile.PhoneUi.WHITE;
import static com.keepwork.mobile.PhoneUi.dp;
import static com.keepwork.mobile.PhoneUi.pad;
import static com.keepwork.mobile.PhoneUi.surface;
import static com.keepwork.mobile.PhoneUi.text;

/**
 * Focusable interactive floating panel for switching Feiyu roles, routing to desktop
 * Codex/Antigravity/Claude backends, reading compact output, and approving tool requests.
 */
final class OverlayPanelView extends LinearLayout {
    private static final int AMBER_BG = 0xFFFFF6E5;
    private static final int AMBER_BORDER = 0xFFD97706;
    private static final int AMBER_TEXT = 0xFF8A4B08;
    private static final int RED_BG = 0xFFFDECEC;
    private static final int RED_TEXT = 0xFFB91C1C;
    private static final int TEAL_LISTEN = 0xFF0E7490;
    private static final int TEAL_BG = 0xFFE6F6F9;

    interface Actions {
        void onSelectRole(String roleId);
        void onSelectHost(String hostId);
        void onSelectBackend(String backendId);
        void onSelectWorkspace(String workspaceId);
        void onSelectSession(RelayClient.SessionSummary session);
        void onRefreshHandshake();
        void onSyncSession();
        void onSendTask(String text);
        void onOpenVoice();
        void onToggleInlineVoiceListen();
        void onCloseInlineVoice();
        void onCancelAutoSend();
        void onSendNowFromAutoSend();
        void onToggleVoiceContinuous(boolean enabled);
        void onToggleVoiceAutoSend(boolean enabled);
        void onToggleVoiceSpeakReply(boolean enabled);
        void onInterrupt();
        void onNewSession();
        void onRespondApproval(String pendingId, String decision);
        void onRespondAnswers(String pendingId, Map<String, String> answers);
        void onCaptureMacScreenshot();
        void onRespondMacApproval(String approvalId, String decision);
        void onEmergencyStopMac();
        void onResumeMacControl();
        void onDismissMacScreenshot();
        void onOpenMainApp(boolean openRemoteSettings);
        void onCollapse();
        void onStopOverlay();
    }

    private enum PickerMode { NONE, HOST, BACKEND, WORKSPACE, SESSION }

    private final Actions actions;
    private final ImageView avatar;
    private final TextView title;
    private final TextView subtitle;
    private final LinearLayout roleChipsRow;
    private final Button hostChip;
    private final Button backendChip;
    private final Button workspaceChip;
    private final Button sessionChip;
    private final ScrollView pickerScroll;
    private final LinearLayout pickerDrawer;
    private final TextView statusLine;
    private final LinearLayout progressActions;
    private final Button detailsButton;
    private final Button continueButton;
    private boolean showDetails;
    private final TextView detailsText;
    private final LinearLayout approvalBox;
    private String renderedApprovalSession = "";
    private final List<String> renderedApprovals = new ArrayList<>();
    private final LinearLayout macControlBox;
    private final ScrollView messageScroll;
    private final LinearLayout messageList;
    private final LinearLayout voiceDeck;
    private final TextView voiceBadge;
    private final ProgressBar voiceLevelBar;
    private final Button voiceListenToggleBtn;
    private final TextView voiceStatusView;
    private final TextView voicePartialView;
    private final LinearLayout autoSendBar;
    private final TextView autoSendLabel;
    private final Button continuousToggleBtn;
    private final Button autoSendToggleBtn;
    private final Button speakReplyToggleBtn;
    private final EditText input;
    private final Button voiceBtn;
    private final Button primaryAction;

    private boolean voiceContinuousOn = true;
    private boolean voiceAutoSendOn;
    private boolean voiceSpeakReplyOn;

    private PickerMode pickerMode = PickerMode.NONE;
    private String currentRoleId = "gpt";
    private String currentBackend = "codex";
    private String currentWorkspaceId = "";
    private List<RelayStore.HostProfile> savedHosts = new ArrayList<>();
    private List<RelayClient.SessionSummary> remoteSessions = new ArrayList<>();
    private RelayStore.HostProfile activeHost;
    private RelayClient.Handshake handshake;
    private RelayClient.SessionSnapshot snapshot;
    private List<RelayClient.MacApproval> macApprovals = new ArrayList<>();
    private byte[] latestMacScreenshot;
    private boolean macControlPaused;
    private boolean busySubmitting;

    OverlayPanelView(Context context, Actions actions) {
        super(context);
        this.actions = actions;
        setOrientation(VERTICAL);
        setBackground(surface(context, PAPER, 20, true));
        setElevation(dp(context, 10));
        pad(this, 12, 10);

        // 1. Header row
        LinearLayout header = new LinearLayout(context);
        header.setGravity(Gravity.CENTER_VERTICAL);
        addView(header, new LayoutParams(-1, -2));

        avatar = new ImageView(context);
        avatar.setScaleType(ImageView.ScaleType.FIT_CENTER);
        header.addView(avatar, new LayoutParams(dp(context, 38), dp(context, 38)));

        LinearLayout titles = new LinearLayout(context);
        titles.setOrientation(VERTICAL);
        titles.setPadding(dp(context, 8), 0, dp(context, 6), 0);
        header.addView(titles, new LayoutParams(0, -2, 1));
        title = text(context, "小龙女", 16, INK, true);
        subtitle = text(context, "未连接远程电脑", 12, MUTED, false);
        titles.addView(title);
        titles.addView(subtitle);

        Button openApp = compactChip(context, "主界面", WHITE, GREEN, true);
        openApp.setOnClickListener(v -> actions.onOpenMainApp(false));
        header.addView(openApp, marginStart(context, 4));

        Button collapse = compactChip(context, "收起", MINT, GREEN, false);
        collapse.setOnClickListener(v -> collapseAndHideIme());
        header.addView(collapse, marginStart(context, 4));

        Button stopOverlay = compactChip(context, "关闭", WHITE, RED_TEXT, true);
        stopOverlay.setContentDescription("关闭悬浮桌宠");
        stopOverlay.setOnClickListener(v -> {
            hideIme();
            actions.onStopOverlay();
        });
        header.addView(stopOverlay, marginStart(context, 4));

        // 2. Quick Feiyu 9-role horizontal strip
        HorizontalScrollView roleScroll = new HorizontalScrollView(context);
        roleScroll.setHorizontalScrollBarEnabled(false);
        LayoutParams roleScrollLp = new LayoutParams(-1, -2);
        roleScrollLp.topMargin = dp(context, 8);
        addView(roleScroll, roleScrollLp);
        roleChipsRow = new LinearLayout(context);
        roleScroll.addView(roleChipsRow);

        // 3. Routing strip (Host / Backend / Workspace / Refresh)
        HorizontalScrollView routeScroll = new HorizontalScrollView(context);
        routeScroll.setHorizontalScrollBarEnabled(false);
        LayoutParams routeLp = new LayoutParams(-1, -2);
        routeLp.topMargin = dp(context, 6);
        addView(routeScroll, routeLp);

        LinearLayout routeRow = new LinearLayout(context);
        routeRow.setGravity(Gravity.CENTER_VERTICAL);
        routeScroll.addView(routeRow);

        hostChip = compactChip(context, "配置电脑", WHITE, INK, true);
        hostChip.setOnClickListener(v -> {
            if (savedHosts.isEmpty()) actions.onOpenMainApp(true);
            else togglePicker(PickerMode.HOST);
        });
        routeRow.addView(hostChip);

        backendChip = compactChip(context, "Codex", WHITE, GREEN, true);
        backendChip.setOnClickListener(v -> togglePicker(PickerMode.BACKEND));
        routeRow.addView(backendChip, marginStart(context, 6));

        workspaceChip = compactChip(context, "选择工作区", WHITE, INK, true);
        workspaceChip.setOnClickListener(v -> togglePicker(PickerMode.WORKSPACE));
        routeRow.addView(workspaceChip, marginStart(context, 6));

        sessionChip = compactChip(context, "会话 ⌄", WHITE, GREEN, true);
        sessionChip.setOnClickListener(v -> togglePicker(PickerMode.SESSION));
        routeRow.addView(sessionChip, marginStart(context, 6));

        Button refreshChip = compactChip(context, "刷新", WHITE, MUTED, true);
        refreshChip.setOnClickListener(v -> actions.onRefreshHandshake());
        routeRow.addView(refreshChip, marginStart(context, 6));

        // 4. Inline scrollable picker drawer (bounded height so 15+ workspaces/sessions scroll cleanly)
        pickerScroll = new ScrollView(context);
        pickerScroll.setBackground(surface(context, WHITE, 12, true));
        pickerScroll.setVisibility(GONE);
        pickerDrawer = new LinearLayout(context);
        pickerDrawer.setOrientation(VERTICAL);
        pad(pickerDrawer, 8, 6);
        pickerScroll.addView(pickerDrawer, new ScrollView.LayoutParams(-1, -2));
        LayoutParams drawerLp = new LayoutParams(-1, dp(context, 210));
        drawerLp.topMargin = dp(context, 6);
        addView(pickerScroll, drawerLp);

        // 5. Status banner
        statusLine = text(context, "", 12, MUTED, false);
        LayoutParams statusLp = new LayoutParams(-1, -2);
        statusLp.topMargin = dp(context, 6);
        addView(statusLine, statusLp);

        progressActions = new LinearLayout(context);
        progressActions.setGravity(Gravity.CENTER_VERTICAL);
        progressActions.setVisibility(GONE);
        Button sync = compactChip(context, "重新同步", WHITE, GREEN, true);
        sync.setOnClickListener(v -> actions.onSyncSession());
        progressActions.addView(sync);
        detailsButton = compactChip(context, "执行详情", WHITE, INK, true);
        detailsButton.setOnClickListener(v -> {
            showDetails = !showDetails;
            renderProgress();
        });
        progressActions.addView(detailsButton, marginStart(context, 6));
        continueButton = compactChip(context, "继续对话", WHITE, GREEN, true);
        continueButton.setOnClickListener(v -> focusComposer());
        progressActions.addView(continueButton, marginStart(context, 6));
        addView(progressActions, topMargin(context, 4));

        detailsText = text(context, "", 12, INK, false);
        detailsText.setBackground(surface(context, PAPER, 8, true));
        detailsText.setMaxLines(5);
        detailsText.setVerticalScrollBarEnabled(true);
        detailsText.setMovementMethod(android.text.method.ScrollingMovementMethod.getInstance());
        detailsText.setVisibility(GONE);
        pad(detailsText, 8, 6);
        addView(detailsText, topMargin(context, 4));

        // 6. Pending approval card (visible when pending approvals exist)
        approvalBox = new LinearLayout(context);
        approvalBox.setOrientation(VERTICAL);
        approvalBox.setVisibility(GONE);
        LayoutParams apprLp = new LayoutParams(-1, -2);
        apprLp.topMargin = dp(context, 6);
        addView(approvalBox, apprLp);

        // 6b. Native Mac Control bar, screenshot preview & Tier 2 approval cards
        macControlBox = new LinearLayout(context);
        macControlBox.setOrientation(VERTICAL);
        macControlBox.setVisibility(GONE);
        LayoutParams macLp = new LayoutParams(-1, -2);
        macLp.topMargin = dp(context, 6);
        addView(macControlBox, macLp);

        // 7. Compact scrollable message log
        messageScroll = new ScrollView(context);
        messageScroll.setBackground(surface(context, WHITE, 14, true));
        pad(messageScroll, 8, 8);
        LayoutParams msgScrollLp = new LayoutParams(-1, dp(context, 168));
        msgScrollLp.topMargin = dp(context, 6);
        addView(messageScroll, msgScrollLp);

        messageList = new LinearLayout(context);
        messageList.setOrientation(VERTICAL);
        messageScroll.addView(messageList, new ScrollView.LayoutParams(-1, -2));

        // 7.5 Inline continuous voice input deck (avoids MIUI background-activity restrictions completely)
        voiceDeck = new LinearLayout(context);
        voiceDeck.setOrientation(VERTICAL);
        voiceDeck.setBackground(surface(context, TEAL_BG, 14, true));
        pad(voiceDeck, 10, 8);
        voiceDeck.setVisibility(GONE);
        LayoutParams voiceDeckLp = new LayoutParams(-1, -2);
        voiceDeckLp.topMargin = dp(context, 6);
        addView(voiceDeck, voiceDeckLp);

        LinearLayout voiceTopRow = new LinearLayout(context);
        voiceTopRow.setGravity(Gravity.CENTER_VERTICAL);
        voiceDeck.addView(voiceTopRow, new LayoutParams(-1, -2));

        voiceBadge = text(context, "语音待命", 12, TEAL_LISTEN, true);
        voiceTopRow.addView(voiceBadge);

        voiceLevelBar = new ProgressBar(context, null, android.R.attr.progressBarStyleHorizontal);
        voiceLevelBar.setMax(100);
        voiceLevelBar.setProgress(0);
        LayoutParams lvlLp = new LayoutParams(0, dp(context, 6), 1);
        lvlLp.setMarginStart(dp(context, 8));
        lvlLp.setMarginEnd(dp(context, 8));
        voiceTopRow.addView(voiceLevelBar, lvlLp);

        voiceListenToggleBtn = compactChip(context, "开始说话", TEAL_LISTEN, WHITE, false);
        voiceListenToggleBtn.setOnClickListener(v -> actions.onToggleInlineVoiceListen());
        voiceTopRow.addView(voiceListenToggleBtn);

        Button voiceCloseBtn = compactChip(context, "收起", WHITE, MUTED, true);
        voiceCloseBtn.setOnClickListener(v -> actions.onCloseInlineVoice());
        voiceTopRow.addView(voiceCloseBtn, marginStart(context, 4));

        voiceStatusView = text(context, "轻点「开始说话」即可连续语音转文字", 11, INK, false);
        voiceDeck.addView(voiceStatusView, topMargin(context, 4));

        voicePartialView = text(context, "", 12, TEAL_LISTEN, true);
        voicePartialView.setBackground(surface(context, WHITE, 8, false));
        pad(voicePartialView, 8, 4);
        voicePartialView.setVisibility(GONE);
        voiceDeck.addView(voicePartialView, topMargin(context, 4));

        autoSendBar = new LinearLayout(context);
        autoSendBar.setGravity(Gravity.CENTER_VERTICAL);
        autoSendBar.setBackground(surface(context, MINT, 10, false));
        pad(autoSendBar, 8, 5);
        autoSendBar.setVisibility(GONE);
        autoSendLabel = text(context, "", 11, GREEN, true);
        autoSendBar.addView(autoSendLabel, new LayoutParams(0, -2, 1));
        Button cancelAutoBtn = compactChip(context, "取消", WHITE, MUTED, true);
        cancelAutoBtn.setOnClickListener(v -> actions.onCancelAutoSend());
        autoSendBar.addView(cancelAutoBtn, marginStart(context, 4));
        Button sendNowBtn = compactChip(context, "立即发", GREEN, WHITE, false);
        sendNowBtn.setOnClickListener(v -> actions.onSendNowFromAutoSend());
        autoSendBar.addView(sendNowBtn, marginStart(context, 4));
        voiceDeck.addView(autoSendBar, topMargin(context, 4));

        LinearLayout voiceToggleRow = new LinearLayout(context);
        voiceToggleRow.setGravity(Gravity.CENTER_VERTICAL);
        voiceDeck.addView(voiceToggleRow, topMargin(context, 6));

        continuousToggleBtn = compactChip(context, "连续监听：开", WHITE, GREEN, true);
        continuousToggleBtn.setOnClickListener(v -> {
            voiceContinuousOn = !voiceContinuousOn;
            updateVoiceToggles(voiceContinuousOn, voiceAutoSendOn, voiceSpeakReplyOn);
            actions.onToggleVoiceContinuous(voiceContinuousOn);
        });
        voiceToggleRow.addView(continuousToggleBtn, new LayoutParams(0, -2, 1));

        autoSendToggleBtn = compactChip(context, "停顿自动发：关", WHITE, MUTED, true);
        autoSendToggleBtn.setOnClickListener(v -> {
            voiceAutoSendOn = !voiceAutoSendOn;
            updateVoiceToggles(voiceContinuousOn, voiceAutoSendOn, voiceSpeakReplyOn);
            actions.onToggleVoiceAutoSend(voiceAutoSendOn);
        });
        LayoutParams toggleGap = new LayoutParams(0, -2, 1);
        toggleGap.setMarginStart(dp(context, 4));
        voiceToggleRow.addView(autoSendToggleBtn, toggleGap);

        speakReplyToggleBtn = compactChip(context, "播报回复：关", WHITE, MUTED, true);
        speakReplyToggleBtn.setOnClickListener(v -> {
            voiceSpeakReplyOn = !voiceSpeakReplyOn;
            updateVoiceToggles(voiceContinuousOn, voiceAutoSendOn, voiceSpeakReplyOn);
            actions.onToggleVoiceSpeakReply(voiceSpeakReplyOn);
        });
        LayoutParams toggleGap2 = new LayoutParams(0, -2, 1);
        toggleGap2.setMarginStart(dp(context, 4));
        voiceToggleRow.addView(speakReplyToggleBtn, toggleGap2);

        // 8. Bottom composer row
        LinearLayout composer = new LinearLayout(context);
        composer.setGravity(Gravity.BOTTOM);
        LayoutParams compLp = new LayoutParams(-1, -2);
        compLp.topMargin = dp(context, 8);
        addView(composer, compLp);

        input = new EditText(context);
        input.setBackground(surface(context, WHITE, 12, true));
        pad(input, 10, 8);
        input.setTextSize(14);
        input.setTextColor(INK);
        input.setHintTextColor(MUTED);
        input.setMaxLines(3);
        input.setMinHeight(dp(context, 42));
        input.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
        input.setImeOptions(EditorInfo.IME_ACTION_SEND);
        input.setOnEditorActionListener((v, actionId, event) -> {
            if (actionId == EditorInfo.IME_ACTION_SEND) {
                submitInput();
                return true;
            }
            return false;
        });
        composer.addView(input, new LayoutParams(0, -2, 1));

        voiceBtn = compactChip(context, "语音", MINT, GREEN, false);
        voiceBtn.setContentDescription("打开连续语音输入");
        voiceBtn.setOnClickListener(v -> {
            hideIme();
            actions.onOpenVoice();
        });
        composer.addView(voiceBtn, marginStart(context, 6));

        primaryAction = compactChip(context, "发送", GREEN, WHITE, false);
        primaryAction.setOnClickListener(v -> {
            if (snapshot != null && snapshot.isActive()) actions.onInterrupt();
            else submitInput();
        });
        composer.addView(primaryAction, marginStart(context, 6));

        Button resetBtn = compactChip(context, "新会话", WHITE, MUTED, true);
        resetBtn.setOnClickListener(v -> actions.onNewSession());
        composer.addView(resetBtn, marginStart(context, 4));

        rebuildRoleChips();
        renderMessages();
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (event.getKeyCode() == KeyEvent.KEYCODE_BACK && event.getAction() == KeyEvent.ACTION_UP) {
            if (pickerMode != PickerMode.NONE) {
                pickerMode = PickerMode.NONE;
                pickerScroll.setVisibility(GONE);
                return true;
            }
            collapseAndHideIme();
            return true;
        }
        return super.dispatchKeyEvent(event);
    }

    private void collapseAndHideIme() {
        hideIme();
        actions.onCollapse();
    }

    void hideIme() {
        InputMethodManager imm = (InputMethodManager) getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
        if (imm != null && getWindowToken() != null) {
            imm.hideSoftInputFromWindow(getWindowToken(), 0);
        }
    }

    private void focusComposer() {
        input.requestFocus();
        input.setSelection(input.getText().length());
        InputMethodManager imm = getContext().getSystemService(InputMethodManager.class);
        if (imm != null) imm.showSoftInput(input, InputMethodManager.SHOW_IMPLICIT);
    }

    private void renderProgress() {
        boolean visible = snapshot != null && !snapshot.id.isEmpty();
        progressActions.setVisibility(visible ? VISIBLE : GONE);
        detailsText.setVisibility(visible && showDetails ? VISIBLE : GONE);
        if (!visible) return;
        detailsButton.setText(showDetails ? "收起详情" : "执行详情");
        continueButton.setVisibility(!snapshot.blocksSubmission() && !busySubmitting ? VISIBLE : GONE);
        if (!showDetails) return;
        StringBuilder text = new StringBuilder(snapshot.safeSummary());
        String note = SessionProgress.syncNote(snapshot.syncState);
        if (!note.isEmpty() && !text.toString().contains(note)) text.append("\n").append(note);
        if (!snapshot.error.isEmpty()) text.append("\n").append(snapshot.error);
        for (RelayClient.ChatMessage message : snapshot.messages) {
            if ("tool".equals(message.role)) {
                text.append("\n").append(SessionProgress.toolLabel(message.status, snapshot.status))
                        .append(" · ").append(message.title);
            }
        }
        detailsText.setText(text);
    }

    private void submitInput() {
        if (snapshot != null && snapshot.blocksSubmission()) return;
        String textValue = input.getText().toString().trim();
        if (textValue.isEmpty() || busySubmitting) return;
        input.setText("");
        hideIme();
        actions.onSendTask(textValue);
    }

    boolean isVoiceDeckVisible() {
        return voiceDeck.getVisibility() == VISIBLE;
    }

    void setVoiceDeckVisible(boolean visible) {
        voiceDeck.setVisibility(visible ? VISIBLE : GONE);
        if (!visible) {
            voicePartialView.setVisibility(GONE);
            autoSendBar.setVisibility(GONE);
            voiceLevelBar.setProgress(0);
            voiceBtn.setText("语音");
            voiceBtn.setBackground(surface(getContext(), MINT, 12, false));
            voiceBtn.setTextColor(GREEN);
        }
    }

    void updateVoiceToggles(boolean continuous, boolean autoSend, boolean speakReply) {
        this.voiceContinuousOn = continuous;
        this.voiceAutoSendOn = autoSend;
        this.voiceSpeakReplyOn = speakReply;
        Context ctx = getContext();
        continuousToggleBtn.setText("连续监听：" + (continuous ? "开" : "关"));
        continuousToggleBtn.setBackground(surface(ctx, continuous ? MINT : WHITE, 12, !continuous));
        continuousToggleBtn.setTextColor(continuous ? GREEN : MUTED);

        autoSendToggleBtn.setText("停顿自动发：" + (autoSend ? "开" : "关"));
        autoSendToggleBtn.setBackground(surface(ctx, autoSend ? MINT : WHITE, 12, !autoSend));
        autoSendToggleBtn.setTextColor(autoSend ? GREEN : MUTED);

        speakReplyToggleBtn.setText("播报回复：" + (speakReply ? "开" : "关"));
        speakReplyToggleBtn.setBackground(surface(ctx, speakReply ? MINT : WHITE, 12, !speakReply));
        speakReplyToggleBtn.setTextColor(speakReply ? GREEN : MUTED);
    }

    void updateVoiceState(VoiceSessionController.State state, String message) {
        Context ctx = getContext();
        if (message != null && !message.isEmpty()) {
            voiceStatusView.setText(message);
        }
        if (state == VoiceSessionController.State.LISTENING) {
            voiceBadge.setText("连续收音中");
            voiceBadge.setTextColor(TEAL_LISTEN);
            voiceListenToggleBtn.setText("暂停收音");
            voiceListenToggleBtn.setBackground(surface(ctx, RED_BG, 12, false));
            voiceListenToggleBtn.setTextColor(RED_TEXT);
            voiceBtn.setText("收音中");
            voiceBtn.setBackground(surface(ctx, TEAL_LISTEN, 12, false));
            voiceBtn.setTextColor(WHITE);
        } else if (state == VoiceSessionController.State.SPEAKING) {
            voiceBadge.setText("播报回复中");
            voiceBadge.setTextColor(GREEN);
            voiceListenToggleBtn.setText("停止播报");
            voiceListenToggleBtn.setBackground(surface(ctx, AMBER_BG, 12, false));
            voiceListenToggleBtn.setTextColor(AMBER_TEXT);
            voiceBtn.setText("播报中");
            voiceBtn.setBackground(surface(ctx, GREEN, 12, false));
            voiceBtn.setTextColor(WHITE);
        } else {
            voiceLevelBar.setProgress(0);
            voicePartialView.setVisibility(GONE);
            voiceBadge.setText(state == VoiceSessionController.State.PAUSED ? "已暂停" : "语音待命");
            voiceBadge.setTextColor(state == VoiceSessionController.State.PAUSED ? AMBER_TEXT : MUTED);
            voiceListenToggleBtn.setText(state == VoiceSessionController.State.PAUSED ? "继续说话" : "开始说话");
            voiceListenToggleBtn.setBackground(surface(ctx, TEAL_LISTEN, 12, false));
            voiceListenToggleBtn.setTextColor(WHITE);
            voiceBtn.setText("语音");
            voiceBtn.setBackground(surface(ctx, MINT, 12, false));
            voiceBtn.setTextColor(GREEN);
        }
    }

    void updateVoicePartial(String partial) {
        if (partial == null || partial.trim().isEmpty()) {
            voicePartialView.setVisibility(GONE);
        } else {
            voicePartialView.setText("实时识别：" + partial.trim());
            voicePartialView.setVisibility(VISIBLE);
        }
    }

    void updateVoiceLevel(float normalized) {
        voiceLevelBar.setProgress(Math.max(0, Math.min(100, Math.round(normalized * 100f))));
    }

    void appendVoiceUtterance(String utterance) {
        if (utterance == null) return;
        String clean = utterance.trim();
        if (clean.isEmpty()) return;
        String existing = input.getText() == null ? "" : input.getText().toString().trim();
        String merged = existing.isEmpty() ? clean : (existing + "\n" + clean);
        input.setText(merged);
        input.setSelection(merged.length());
        voicePartialView.setVisibility(GONE);
    }

    String currentInputText() {
        return input.getText() == null ? "" : input.getText().toString().trim();
    }

    void clearInputText() {
        input.setText("");
    }

    void setAutoSendCountdown(int remainingSeconds) {
        if (remainingSeconds <= 0) {
            autoSendBar.setVisibility(GONE);
        } else {
            autoSendLabel.setText(remainingSeconds + " 秒后自动发送给电脑…");
            autoSendBar.setVisibility(VISIBLE);
        }
    }

    void updateState(String roleId, List<RelayStore.HostProfile> hosts, RelayStore.HostProfile host,
                     RelayClient.Handshake hs, String backend, String workspaceId,
                     List<RelayClient.SessionSummary> sessions,
                     RelayClient.SessionSnapshot snap, String statusMessage, boolean submitting,
                     List<RelayClient.MacApproval> macApprovals, byte[] latestMacScreenshot, boolean macControlPaused) {
        this.currentRoleId = roleId == null || roleId.isEmpty() ? "gpt" : roleId;
        this.savedHosts = hosts == null ? new ArrayList<>() : hosts;
        this.activeHost = host;
        this.handshake = hs;
        this.currentBackend = backend == null ? "" : backend;
        this.currentWorkspaceId = workspaceId == null ? "" : workspaceId;
        this.remoteSessions = sessions == null ? new ArrayList<>() : sessions;
        if (snapshot == null || snap == null || !snapshot.id.equals(snap.id)) showDetails = false;
        this.snapshot = snap;
        this.busySubmitting = submitting;
        this.macApprovals = macApprovals == null ? new ArrayList<>() : new ArrayList<>(macApprovals);
        this.latestMacScreenshot = latestMacScreenshot;
        this.macControlPaused = macControlPaused;

        CompanionPicker.Role role = CompanionPicker.Role.find(this.currentRoleId);
        if (role == null) role = CompanionPicker.Role.GPT;
        avatar.setImageResource(role.portrait);
        title.setText(role.name);
        input.setHint("给" + role.name + "发任务…（可用键盘语音输入）");

        String wsLabel = workspaceLabel(this.currentWorkspaceId);
        String beLabel = RelayStore.backendDisplayName(this.currentBackend);
        if (host == null) {
            subtitle.setText("未配对电脑 · 点下方「配置电脑」");
            hostChip.setText("配置电脑");
        } else {
            hostChip.setText(host.label + " ⌄");
            subtitle.setText(beLabel + (wsLabel.isEmpty() ? "" : " · " + wsLabel));
        }

        boolean backendReady = isBackendAvailable(this.currentBackend);
        if (this.currentBackend.isEmpty()) {
            backendChip.setText("选引擎 ⌄");
            backendChip.setTextColor(AMBER_TEXT);
        } else if (hs != null && hs.daemonOnline && !backendReady) {
            backendChip.setText("⚠ " + beLabel + " ⌄");
            backendChip.setTextColor(AMBER_TEXT);
        } else {
            backendChip.setText(beLabel + " ⌄");
            backendChip.setTextColor(GREEN);
        }

        workspaceChip.setText((wsLabel.isEmpty() ? "选工作区" : wsLabel) + " ⌄");
        int sessCount = remoteSessions.size();
        sessionChip.setText(sessCount > 0 ? ("会话 (" + sessCount + ") ⌄") : "会话 ⌄");

        if (statusMessage != null && !statusMessage.isEmpty()) {
            statusLine.setText(statusMessage);
            statusLine.setVisibility(VISIBLE);
        } else if (snap != null && !snap.workSummary.isEmpty()) {
            statusLine.setText(snap.workSummary);
            statusLine.setVisibility(VISIBLE);
        } else {
            statusLine.setVisibility(GONE);
        }

        boolean active = snap != null && snap.isActive();
        boolean uncertain = snap != null && "uncertain".equals(snap.status);
        primaryAction.setText(uncertain ? "待确认" : active ? "中断" : (submitting ? "发送中" : "发送"));
        primaryAction.setEnabled(!uncertain && (!submitting || active));
        primaryAction.setTextColor(active ? RED_TEXT : WHITE);
        primaryAction.setBackground(surface(getContext(), active ? RED_BG : GREEN, 10, active));

        rebuildRoleChips();
        renderPickerDrawer();
        renderProgress();
        renderApprovals();
        renderMacControlBox();
        renderMessages();
    }

    private boolean isBackendAvailable(String backendId) {
        if (handshake == null || backendId == null || backendId.isEmpty()) return false;
        RelayClient.BackendInfo info = handshake.backends.get(backendId);
        return info != null && info.available && info.protocolSupported;
    }

    private String workspaceLabel(String id) {
        if (id == null || id.isEmpty()) return "";
        if (handshake != null) {
            for (RelayClient.WorkspaceItem w : handshake.workspaces) {
                if (w.id.equals(id)) return w.name;
            }
        }
        return id;
    }

    private void rebuildRoleChips() {
        roleChipsRow.removeAllViews();
        Context ctx = getContext();
        for (CompanionPicker.Role role : CompanionPicker.Role.values()) {
            boolean selected = role.id.equals(currentRoleId);
            Button chip = compactChip(ctx, role.name, selected ? GREEN : WHITE, selected ? WHITE : INK, !selected);
            chip.setOnClickListener(v -> {
                pickerMode = PickerMode.NONE;
                pickerScroll.setVisibility(GONE);
                actions.onSelectRole(role.id);
            });
            LayoutParams lp = new LayoutParams(-2, -2);
            if (roleChipsRow.getChildCount() > 0) lp.setMarginStart(dp(ctx, 5));
            roleChipsRow.addView(chip, lp);
        }
    }

    private void togglePicker(PickerMode target) {
        pickerMode = (pickerMode == target) ? PickerMode.NONE : target;
        renderPickerDrawer();
    }

    private void renderPickerDrawer() {
        pickerDrawer.removeAllViews();
        if (pickerMode == PickerMode.NONE) {
            pickerScroll.setVisibility(GONE);
            return;
        }
        Context ctx = getContext();
        pickerScroll.setVisibility(VISIBLE);
        if (pickerMode == PickerMode.HOST) {
            pickerDrawer.addView(text(ctx, "选择目标电脑", 12, MUTED, true));
            for (RelayStore.HostProfile host : savedHosts) {
                boolean selected = activeHost != null && host.id.equals(activeHost.id);
                Button item = drawerRow(ctx, (selected ? "✓ " : "") + host.label + " (" + host.maskedToken() + ")", selected);
                item.setOnClickListener(v -> {
                    pickerMode = PickerMode.NONE;
                    pickerScroll.setVisibility(GONE);
                    actions.onSelectHost(host.id);
                });
                pickerDrawer.addView(item, topMargin(ctx, 4));
            }
            Button manage = drawerRow(ctx, "+ 新增或编辑电脑配置（打开主界面）", false);
            manage.setOnClickListener(v -> {
                pickerMode = PickerMode.NONE;
                pickerScroll.setVisibility(GONE);
                actions.onOpenMainApp(true);
            });
            pickerDrawer.addView(manage, topMargin(ctx, 4));
        } else if (pickerMode == PickerMode.BACKEND) {
            pickerDrawer.addView(text(ctx, "为当前角色选择执行引擎（Codex / DeepSeek / Claude 等）", 12, MUTED, true));
            if (handshake == null || !handshake.daemonOnline) {
                pickerDrawer.addView(text(ctx, "电脑端本地 MCP 服务未在线，请先启动后点刷新。", 13, AMBER_TEXT, false), topMargin(ctx, 4));
                return;
            }
            for (Map.Entry<String, RelayClient.BackendInfo> entry : handshake.backends.entrySet()) {
                RelayClient.BackendInfo b = entry.getValue();
                boolean usable = b.available && b.protocolSupported;
                boolean selected = b.id.equals(currentBackend);
                String label = (selected ? "✓ " : "") + RelayStore.backendDisplayName(b.id)
                        + (usable ? " · 可用" : " · 未安装/不可用");
                Button item = drawerRow(ctx, label, selected);
                item.setEnabled(usable);
                item.setAlpha(usable ? 1f : 0.45f);
                item.setOnClickListener(v -> {
                    pickerMode = PickerMode.NONE;
                    pickerScroll.setVisibility(GONE);
                    actions.onSelectBackend(b.id);
                });
                pickerDrawer.addView(item, topMargin(ctx, 4));
            }
        } else if (pickerMode == PickerMode.WORKSPACE) {
            int count = handshake != null ? handshake.workspaces.size() : 0;
            pickerDrawer.addView(text(ctx, "选择电脑 MCP 授权工作区（共 " + count + " 个）", 12, MUTED, true));
            if (handshake == null || handshake.workspaces.isEmpty()) {
                pickerDrawer.addView(text(ctx, "暂未发现工作区，请确认电脑已配对且本地 MCP 服务在线后点「刷新」。", 13, AMBER_TEXT, false), topMargin(ctx, 4));
                return;
            }
            for (RelayClient.WorkspaceItem w : handshake.workspaces) {
                boolean selected = w.id.equals(currentWorkspaceId);
                String src = w.sourceLabel();
                String label = (selected ? "✓ " : "") + w.name
                        + (src.isEmpty() ? "" : (" · " + src))
                        + (w.exists ? "" : " (目录缺失)");
                Button item = drawerRow(ctx, label, selected);
                item.setEnabled(w.exists);
                item.setAlpha(w.exists ? 1f : 0.45f);
                item.setOnClickListener(v -> {
                    pickerMode = PickerMode.NONE;
                    pickerScroll.setVisibility(GONE);
                    actions.onSelectWorkspace(w.id);
                });
                pickerDrawer.addView(item, topMargin(ctx, 4));
            }
        } else if (pickerMode == PickerMode.SESSION) {
            pickerDrawer.addView(text(ctx, "切换或继续电脑端已有会话（MCP + 原生线程）", 12, MUTED, true));
            Button createBtn = drawerRow(ctx, "+ 开启新会话", false);
            createBtn.setOnClickListener(v -> {
                pickerMode = PickerMode.NONE;
                pickerScroll.setVisibility(GONE);
                actions.onNewSession();
            });
            pickerDrawer.addView(createBtn, topMargin(ctx, 4));
            if (remoteSessions.isEmpty()) {
                pickerDrawer.addView(text(ctx, "暂无历史会话，直接发消息将自动创建。", 12, MUTED, false), topMargin(ctx, 4));
                return;
            }
            String activeSid = snapshot != null ? snapshot.id : "";
            for (RelayClient.SessionSummary s : remoteSessions) {
                boolean selected = !activeSid.isEmpty() && activeSid.equals(s.id);
                String tag = s.isNative() ? "[原生] " : "[MCP] ";
                String titleText = (s.title == null || s.title.isEmpty()) ? s.workspaceName : s.title;
                if (titleText.length() > 36) titleText = titleText.substring(0, 35) + "…";
                String meta = RelayStore.backendDisplayName(s.backend)
                        + (s.workspaceName.isEmpty() ? "" : " · " + s.workspaceName);
                Button item = drawerRow(ctx, (selected ? "✓ " : "") + tag + titleText + "\n" + meta, selected);
                item.setSingleLine(false);
                item.setMaxLines(2);
                item.setOnClickListener(v -> {
                    pickerMode = PickerMode.NONE;
                    pickerScroll.setVisibility(GONE);
                    actions.onSelectSession(s);
                });
                pickerDrawer.addView(item, topMargin(ctx, 4));
            }
        }
    }

    private void renderApprovals() {
        // Preserve in-flight answers across unrelated streaming updates.
        if (snapshot != null && renderedApprovalSession.equals(snapshot.id)
                && renderedApprovals.size() == snapshot.pending.size()) {
            boolean unchanged = true;
            for (int i = 0; i < renderedApprovals.size(); i++) {
                if (!renderedApprovals.get(i).equals(snapshot.pending.get(i).id)) {
                    unchanged = false;
                    break;
                }
            }
            if (unchanged) return;
        }
        renderedApprovalSession = snapshot == null ? "" : snapshot.id;
        renderedApprovals.clear();
        approvalBox.removeAllViews();
        if (snapshot == null || snapshot.pending.isEmpty()) {
            approvalBox.setVisibility(GONE);
            return;
        }
        Context ctx = getContext();
        approvalBox.setVisibility(VISIBLE);
        int total = snapshot.pending.size();
        for (int i = 0; i < total; i++) {
            RelayClient.PendingApproval item = snapshot.pending.get(i);
            renderedApprovals.add(item.id);
            LinearLayout card = new LinearLayout(ctx);
            card.setOrientation(VERTICAL);
            android.graphics.drawable.GradientDrawable bg = new android.graphics.drawable.GradientDrawable();
            bg.setColor(AMBER_BG);
            bg.setCornerRadius(dp(ctx, 12));
            bg.setStroke(dp(ctx, 1), AMBER_BORDER);
            card.setBackground(bg);
            pad(card, 10, 8);

            String extra = total > 1 ? "（" + (i + 1) + "/" + total + "）" : "";
            card.addView(text(ctx, "⚠ " + item.title + extra, 13, AMBER_TEXT, true));
            TextView detail = text(ctx, item.detail, 12, INK, false);
            detail.setTypeface(Typeface.MONOSPACE);
            detail.setMaxLines(4);
            card.addView(detail, topMargin(ctx, 4));

            if (item.hasQuestions) {
                final Map<String, EditText> answerInputs = new LinkedHashMap<>();
                for (RelayClient.ApprovalQuestion q : item.questions) {
                    String heading = q.header.isEmpty() ? q.prompt : (q.header + "：" + q.prompt);
                    card.addView(text(ctx, heading, 12, INK, true), topMargin(ctx, 6));
                    EditText et = new EditText(ctx);
                    et.setBackground(surface(ctx, WHITE, 8, true));
                    pad(et, 8, 6);
                    et.setTextSize(12);
                    et.setTextColor(INK);
                    et.setHint("输入回答…");
                    if (!q.options.isEmpty()) {
                        HorizontalScrollView optScroll = new HorizontalScrollView(ctx);
                        optScroll.setHorizontalScrollBarEnabled(false);
                        LinearLayout optRow = new LinearLayout(ctx);
                        for (String opt : q.options) {
                            Button optBtn = compactChip(ctx, opt, WHITE, GREEN, true);
                            optBtn.setOnClickListener(v -> et.setText(opt));
                            LayoutParams olp = new LayoutParams(-2, -2);
                            if (optRow.getChildCount() > 0) olp.setMarginStart(dp(ctx, 4));
                            optRow.addView(optBtn, olp);
                        }
                        optScroll.addView(optRow);
                        card.addView(optScroll, topMargin(ctx, 4));
                    }
                    card.addView(et, topMargin(ctx, 4));
                    answerInputs.put(q.id, et);
                }
                LinearLayout qBtns = new LinearLayout(ctx);
                card.addView(qBtns, topMargin(ctx, 8));
                Button submitAns = compactChip(ctx, "提交回答", GREEN, WHITE, false);
                submitAns.setOnClickListener(v -> {
                    Map<String, String> payload = new LinkedHashMap<>();
                    for (Map.Entry<String, EditText> entry : answerInputs.entrySet()) {
                        String val = entry.getValue().getText().toString().trim();
                        if (!val.isEmpty()) payload.put(entry.getKey(), val);
                    }
                    if (!payload.isEmpty()) actions.onRespondAnswers(item.id, payload);
                });
                qBtns.addView(submitAns, new LayoutParams(0, -2, 1));
                Button cancelQ = compactChip(ctx, "取消", WHITE, MUTED, true);
                cancelQ.setOnClickListener(v -> actions.onRespondApproval(item.id, "cancel"));
                LayoutParams clp = new LayoutParams(0, -2, 1);
                clp.setMarginStart(dp(ctx, 6));
                qBtns.addView(cancelQ, clp);
            } else {
                LinearLayout btns = new LinearLayout(ctx);
                card.addView(btns, topMargin(ctx, 8));
                if (item.decisions.isEmpty() || item.decisions.contains("accept")) {
                    Button allow = compactChip(ctx, "允许", GREEN, WHITE, false);
                    allow.setOnClickListener(v -> actions.onRespondApproval(item.id, "accept"));
                    btns.addView(allow, new LayoutParams(0, -2, 1));
                }
                if (item.decisions.isEmpty() || item.decisions.contains("decline")) {
                    Button decline = compactChip(ctx, "拒绝", WHITE, RED_TEXT, true);
                    decline.setOnClickListener(v -> actions.onRespondApproval(item.id, "decline"));
                    LayoutParams lp = new LayoutParams(0, -2, 1);
                    lp.setMarginStart(dp(ctx, 6));
                    btns.addView(decline, lp);
                }
                if (item.decisions.contains("cancel")) {
                    Button cancel = compactChip(ctx, "取消", WHITE, MUTED, true);
                    cancel.setOnClickListener(v -> actions.onRespondApproval(item.id, "cancel"));
                    LayoutParams lp = new LayoutParams(0, -2, 1);
                    lp.setMarginStart(dp(ctx, 6));
                    btns.addView(cancel, lp);
                }
            }
            LayoutParams cardLp = new LayoutParams(-1, -2);
            if (i > 0) cardLp.topMargin = dp(ctx, 6);
            approvalBox.addView(card, cardLp);
        }
    }

    private void renderMacControlBox() {
        macControlBox.removeAllViews();
        boolean showMac = (handshake != null && handshake.supportsMacControl)
                || !macApprovals.isEmpty()
                || (latestMacScreenshot != null && latestMacScreenshot.length > 0);
        if (!showMac) {
            macControlBox.setVisibility(GONE);
            return;
        }
        Context ctx = getContext();
        macControlBox.setVisibility(VISIBLE);
        LinearLayout container = new LinearLayout(ctx);
        container.setOrientation(VERTICAL);
        container.setBackground(surface(ctx, WHITE, 12, true));
        pad(container, 10, 8);

        LinearLayout headerRow = new LinearLayout(ctx);
        headerRow.setGravity(Gravity.CENTER_VERTICAL);
        headerRow.addView(text(ctx, "Mac 远程操控", 12, INK, true), new LayoutParams(0, -2, 1));
        Button shotBtn = compactChip(ctx, "Mac 截屏", MINT, GREEN, false);
        shotBtn.setOnClickListener(v -> actions.onCaptureMacScreenshot());
        headerRow.addView(shotBtn, marginStart(ctx, 4));

        Button stopBtn = compactChip(ctx, macControlPaused ? "恢复 Mac" : "紧急停止",
                macControlPaused ? GREEN : RED_BG, macControlPaused ? WHITE : RED_TEXT, !macControlPaused);
        stopBtn.setOnClickListener(v -> {
            if (macControlPaused) actions.onResumeMacControl();
            else actions.onEmergencyStopMac();
        });
        headerRow.addView(stopBtn, marginStart(ctx, 4));
        container.addView(headerRow, new LayoutParams(-1, -2));

        if (latestMacScreenshot != null && latestMacScreenshot.length > 0) {
            Bitmap bmp = BitmapFactory.decodeByteArray(latestMacScreenshot, 0, latestMacScreenshot.length);
            if (bmp != null) {
                ImageView iv = new ImageView(ctx);
                iv.setImageBitmap(bmp);
                iv.setAdjustViewBounds(true);
                iv.setMaxHeight(dp(ctx, 140));
                iv.setScaleType(ImageView.ScaleType.FIT_CENTER);
                container.addView(iv, topMargin(ctx, 6));
                Button dismissShot = compactChip(ctx, "收起截图", PAPER, MUTED, true);
                dismissShot.setOnClickListener(v -> actions.onDismissMacScreenshot());
                container.addView(dismissShot, topMargin(ctx, 4));
            }
        }

        for (RelayClient.MacApproval apr : macApprovals) {
            LinearLayout card = new LinearLayout(ctx);
            card.setOrientation(VERTICAL);
            android.graphics.drawable.GradientDrawable bg = new android.graphics.drawable.GradientDrawable();
            bg.setColor(RED_BG);
            bg.setCornerRadius(dp(ctx, 10));
            bg.setStroke(dp(ctx, 1), RED_TEXT);
            card.setBackground(bg);
            pad(card, 8, 6);
            card.addView(text(ctx, "⚠ " + apr.title, 12, RED_TEXT, true));
            if (!apr.detail.isEmpty()) {
                TextView d = text(ctx, apr.detail, 11, INK, false);
                d.setTypeface(Typeface.MONOSPACE);
                d.setMaxLines(3);
                card.addView(d, topMargin(ctx, 3));
            }
            if (!apr.thumbnailBase64.isEmpty()) {
                try {
                    byte[] rawThumb = Base64.decode(apr.thumbnailBase64, Base64.DEFAULT);
                    Bitmap thumbBmp = BitmapFactory.decodeByteArray(rawThumb, 0, rawThumb.length);
                    if (thumbBmp != null) {
                        ImageView tiv = new ImageView(ctx);
                        tiv.setImageBitmap(thumbBmp);
                        tiv.setAdjustViewBounds(true);
                        tiv.setMaxHeight(dp(ctx, 110));
                        tiv.setScaleType(ImageView.ScaleType.FIT_CENTER);
                        card.addView(tiv, topMargin(ctx, 4));
                    }
                } catch (Exception ignored) {
                }
            }
            LinearLayout btns = new LinearLayout(ctx);
            Button allow = compactChip(ctx, "允许执行", GREEN, WHITE, false);
            allow.setOnClickListener(v -> actions.onRespondMacApproval(apr.id, "accept"));
            btns.addView(allow, new LayoutParams(0, -2, 1));
            Button deny = compactChip(ctx, "拒绝", WHITE, RED_TEXT, true);
            deny.setOnClickListener(v -> actions.onRespondMacApproval(apr.id, "decline"));
            LayoutParams dlp = new LayoutParams(0, -2, 1);
            dlp.setMarginStart(dp(ctx, 6));
            btns.addView(deny, dlp);
            card.addView(btns, topMargin(ctx, 6));
            container.addView(card, topMargin(ctx, 6));
        }

        macControlBox.addView(container, new LayoutParams(-1, -2));
    }

    private void renderMessages() {
        messageList.removeAllViews();
        Context ctx = getContext();
        if (snapshot == null || snapshot.messages.isEmpty()) {
            String emptyText = activeHost == null
                    ? "尚未配置远程电脑。\n点上方「配置电脑」填入你的 Tailscale HTTPS 中继地址与配对 Token。"
                    : "已就绪。直接输入任务派发给电脑端的 " + RelayStore.backendDisplayName(currentBackend) + "。\n执行过程会同步触发角色工作动画与审批气泡。";
            TextView empty = text(ctx, emptyText, 13, MUTED, false);
            pad(empty, 6, 8);
            messageList.addView(empty);
            return;
        }
        for (RelayClient.ChatMessage m : snapshot.messages) {
            if ("tool".equals(m.role)) {
                String stateBadge = SessionProgress.toolLabel(m.status, snapshot.status);
                String line = "⚙ " + m.title + " [" + stateBadge + "]";
                if (!m.preview.isEmpty()) line += "\n" + m.preview;
                TextView tv = text(ctx, line, 11, MUTED, false);
                tv.setTypeface(Typeface.MONOSPACE);
                tv.setBackground(surface(ctx, PAPER, 8, false));
                pad(tv, 8, 5);
                messageList.addView(tv, topMargin(ctx, 4));
            } else {
                boolean isUser = "user".equals(m.role);
                LinearLayout row = new LinearLayout(ctx);
                row.setGravity(isUser ? Gravity.END : Gravity.START);
                TextView bubble = text(ctx, m.text, 13, INK, false);
                bubble.setBackground(surface(ctx, isUser ? MINT : PAPER, 12, !isUser));
                pad(bubble, 10, 6);
                LayoutParams lp = new LayoutParams(-2, -2);
                if (isUser) lp.setMarginStart(dp(ctx, 28));
                else lp.setMarginEnd(dp(ctx, 20));
                row.addView(bubble, lp);
                messageList.addView(row, topMargin(ctx, 6));
            }
        }
        messageScroll.post(() -> messageScroll.fullScroll(View.FOCUS_DOWN));
    }

    private static Button compactChip(Context ctx, String label, int fill, int color, boolean border) {
        Button b = new Button(ctx);
        b.setText(label);
        b.setTextSize(12);
        b.setTextColor(color);
        b.setAllCaps(false);
        b.setSingleLine(true);
        b.setMinWidth(0);
        b.setMinimumWidth(0);
        b.setMinHeight(dp(ctx, 34));
        b.setMinimumHeight(dp(ctx, 34));
        b.setStateListAnimator(null);
        b.setBackground(surface(ctx, fill, 10, border));
        pad(b, 10, 4);
        return b;
    }

    private static Button drawerRow(Context ctx, String label, boolean selected) {
        Button b = compactChip(ctx, label, selected ? MINT : PAPER, selected ? GREEN : INK, !selected);
        b.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        b.setLayoutParams(new LayoutParams(-1, -2));
        return b;
    }

    private static LayoutParams marginStart(Context ctx, int dpValue) {
        LayoutParams lp = new LayoutParams(-2, -2);
        lp.setMarginStart(dp(ctx, dpValue));
        return lp;
    }

    private static LayoutParams topMargin(Context ctx, int dpValue) {
        LayoutParams lp = new LayoutParams(-1, -2);
        lp.topMargin = dp(ctx, dpValue);
        return lp;
    }
}
