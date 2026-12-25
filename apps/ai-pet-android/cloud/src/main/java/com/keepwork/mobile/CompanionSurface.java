package com.keepwork.mobile;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.graphics.*;
import android.graphics.drawable.Drawable;
import android.text.*;
import android.view.*;
import android.view.inputmethod.InputMethodManager;
import android.widget.*;
import java.util.*;
import static com.keepwork.mobile.V5OverlayLayout.MIN_DP;
import static com.keepwork.mobile.V5OverlayLayout.MAX_DP;
import static com.keepwork.mobile.V5OverlayLayout.STEP_DP;
import static com.keepwork.mobile.CompanionPicker.*;
import static com.keepwork.mobile.RelayClient.*;
import static com.keepwork.mobile.CompanionSession.*;

/** Two measured surfaces, shared by the floating service and the in-app voice screen. */
final class CompanionSurface implements CompanionSession.Observer {
    interface Host {
        void layout(boolean editor);
        void console();
        void close();
        void voice(VoiceRequest request);
    }

    enum Page { CHAT, WORK, SESSIONS, CONNECT, SESSION_DETAIL, VERIFY, MORE, SETTINGS, CHAT_INPUT, TASK_INPUT, HISTORY,
        CONSENT, PROPOSAL, ENGINE, ACCOUNT, POLICY, TASKS, LONG, ROLES, DETAILS, MAC, LOGIN, SAVE_MEMORY, APPEARANCE, CONFIRM_ROLE, CONFIRM_END, CLEAR_HISTORY, DRAGON_VOICE }

    private final Context c;
    final CompanionSession s;
    final Host host;
    final LinearLayout dock, content;
    final ScrollView popup;
    final V5Controls tools;
    private final DragonSpeech speech;
    private android.app.AlertDialog speakerDialog;
    private PickerViewport viewport;
    private boolean search;
    private TextView pickerTitle, pickerContext, pickerSearch;
    private PickerPlace pickerReturn;
    private ScrollMark beforeSearch, restoreScroll;
    private long readEpoch;
    private String readDestination = "", menuState = "";
    private Object lastCatalog, lastHandshake;
    private String rowKey;
    private boolean attached;
    private boolean locate;
    private String confirmedText;
    private boolean confirmedHistory;
    private boolean screenAfterConsent;
    private final class ClearRequest {
        final long epoch = s.selectionEpoch();
        final String owner = s.target.key;
        final ConversationTimeline history = s.history();
        final List<ConversationTimeline.Line> lines = Collections.unmodifiableList(history.lines());
    }
    private ClearRequest clearRequest;
    private boolean alertPending;
    private boolean revealText, textTimer;
    private PhoneScreenService endingScreen;
    private String endingCall;
    private long endingEpoch;
    private final Runnable dismissText = () -> {
        revealText = textTimer = false;
        if (attached && chat()) changed();
    };
    private boolean peek;
    private int pickerHeight;
    boolean chat() { return page == Page.CHAT; }
    boolean fullSheet() { return host instanceof V5Stage && !chat() && !picker() && !editorBar(); }
    void showComputer() { show(Page.TASKS); }
    void returnToApp() { openRoute("openCompanionStage"); }
    boolean editorBar() { return tools != null && page == Page.CHAT_INPUT && input != null; }
    boolean picker() { return page == Page.WORK || page == Page.SESSIONS; }
    V5OverlayLayout.Panel panel() {
        return page == Page.WORK ? V5OverlayLayout.Panel.WORKSPACE : V5OverlayLayout.Panel.SESSION;
    }
    int rowHeight() { return Math.max(d(44), d(Math.round(36 * c.getResources().getConfiguration().fontScale))); }
    int pickerHeader() { return d(search ? 88 : 44) + rowHeight(); }
    void pickerHeight(int h) {
        if (viewport == null || pickerHeight == h) return;
        pickerHeight = h;
        ViewGroup.LayoutParams lp = viewport.getLayoutParams();
        lp.height = Math.max(d(44), h - pickerHeader() - d(44));
        viewport.setLayoutParams(lp);
    }
    boolean blocksStandby() { return !chat() || s.calling() || speech.playing() || s.busy() || s.waitingForReply() || alertPending; }
    @Override public void beforeNavigation() { speech.stop(); }
    void silenceReply() { speech.stop(); }
    boolean speakingReply() { return speech.playing(); }
    boolean hasAttention() { return alertPending || s.hasNewContext() || s.needsResultCheck(); }

    boolean voiceFailure() {
        return !s.calling() && !s.status.isEmpty() && s.status.equals(s.voiceStatus)
                && !"通话已结束，麦克风已释放".equals(s.status);
    }

    boolean captions() { return s.prefs.getBoolean("companionCaptions", false); }
    void toggleCaptions() {
        s.prefs.edit().putBoolean("companionCaptions", !captions()).apply();
        changed();
    }

    void tapSignal(CompanionSignal signal) {
        if (!attached || !chat() || signal != CompanionMark.signal(this)) return;
        switch (signal) {
            case IDLE: case PAUSE: askVoice(); break;
            case ASK: if (s.showScreenPrompt()) requestScreen(); break;
            case ALERT:
                if (host instanceof FloatingCompanion) openRoute("openCompanionTasks");
                else if (alertPending) show(Page.TASKS);
                else show(Page.MORE);
                break;
            case MUTED:
                if (s.calling() && s.muted && !s.paused) s.voiceAction(VoiceSessionService.ACTION_TOGGLE_MUTE);
                break;
            default: tapPet();
        }
    }

    void tapPet() {
        if (!attached) return;
        if (!chat()) { back(); return; }
        boolean interrupted = false;
        if (speech.playing()) { speech.stop(); interrupted = true; }
        else if (s.calling() && !s.paused && ("speaking".equals(s.state) || "thinking".equals(s.state))) {
            s.voiceAction(VoiceSessionService.ACTION_BARGE_IN);
            interrupted = true;
        } else if (s.waitingForReply()) { s.stopWaiting(); return; }
        if (host instanceof FloatingCompanion) {
            if (interrupted && PhoneScreenService.active() == null) return;
            if (((FloatingCompanion)host).toggleControls()) return;
        }
        if (interrupted) return;
        if (host instanceof V5Stage) {
            if (revealText) { s.main.removeCallbacks(dismissText); dismissText.run(); return; }
            Runnable menu = ((V5Stage)host).more;
            if (menu != null) menu.run(); else show(Page.MORE);
        } else toggle();
    }

    // Sharing and voice have different lifetimes. A delayed confirmation may
    // only affect the exact call and capture session present on the first tap.
    void endVoice() {
        if (!s.calling()) return;
        PhoneScreenService sharing = PhoneScreenService.active();
        if (sharing == null) {
            s.hangup();
            if (attached) collapse();
            return;
        }
        String call = s.voiceKey;
        long epoch = s.selectionEpoch();
        if (c instanceof Activity) {
            Activity owner = (Activity)c;
            if (owner.isDestroyed() || owner.isFinishing()) return;
            new android.app.AlertDialog.Builder(owner)
                    .setMessage("结束语音也会停止共享屏幕。")
                    .setNegativeButton("取消", null)
                    .setPositiveButton("结束语音", (dialog, which) -> finishVoice(call, epoch, sharing))
                    .show();
        } else if (attached && page != Page.CONFIRM_END) {
            endingScreen = sharing;
            endingCall = call;
            endingEpoch = epoch;
            show(Page.CONFIRM_END);
        }
    }

    private void finishVoice(String call, long epoch, PhoneScreenService screen) {
        if (!call.equals(s.voiceKey) || epoch != s.selectionEpoch() || screen != PhoneScreenService.active()) return;
        s.hangup();
        if (attached) collapse();
    }

    boolean peeking() { return peek && !expanded && !s.calling() && !s.waitingForReply() && !s.busy(); }
    void sendDraft() { if (chatSend != null && chatSend.isEnabled() && editorBar()) chatSend.performClick(); }
    private static final int INK = 0xff201e2c, MUTED = 0xff625e70, EDGE = 0xffe6e1f0;
    private static final int PAPER = 0xfff7f5fc, GREEN = 0xff6741c3;
    private static final int mint = 0xfff0eaff, moss = 0xff7142d6;
    private final int rust = 0xffa04327;
    private final LinearLayout list;
    private final SurfacePanels panels;
    private TextView workspace, session, chatSend, screenHint;
    private PhoneScreenService shownScreen;
    boolean expanded, left;
    private Page page = Page.CHAT;
    private Page profileEntry;
    private Runnable returnToProfile;
    private boolean appearanceFromSettings;
    private long draftEpoch;
    private boolean reviewingTask;
    private String shownTitle = "";
    private String selected = "", query = "", lastTarget = "", cardKey = "", dockKey = "";
    private SessionSummary candidate;
    private PickerRows pickerRows = new PickerRows();
    private String browsingWorkspace = "";
    private Object openRequest;
    private boolean all, editing;
    private String pendingRole, confirmText, confirmVoice;
    private String speaker = "";
    private boolean selectedTruncated;
    private Runnable confirmAction;
    private long confirmEpoch;
    private String confirmTarget;
    private final Map<String, String> answers = new HashMap<>();
    private EditText input;
    private SessionSnapshot shown;
    private final VoicePreconnect.Redial redial = new VoicePreconnect.Redial();
    private final Runnable renderFrame = this::renderChanged;

    CompanionSurface(Context context, CompanionSession sessionState, Host callbacks) {
        c = context;
        s = sessionState;
        host = callbacks;
        speech = new DragonSpeech(c, s, () -> {
            cardKey = "";
            if (attached) changed();
        });
        expanded = c instanceof Activity;
        dock = col();
        content = col();
        panels = new SurfacePanels(content);
        popup = new ScrollView(c) {
            @Override protected void onMeasure(int width, int height) {
                if (tools != null && (picker() || MeasureSpec.getMode(height) == MeasureSpec.EXACTLY)) {
                    super.onMeasure(width, height);
                    return;
                }
                int max = Math.min(Math.round(c.getResources().getDisplayMetrics().heightPixels * (tools == null ? .45f : .72f)), d(540));
                if (MeasureSpec.getMode(height) != MeasureSpec.UNSPECIFIED) max = Math.min(max, MeasureSpec.getSize(height));
                super.onMeasure(width, MeasureSpec.makeMeasureSpec(max, MeasureSpec.AT_MOST));
            }
            @Override public boolean dispatchKeyEvent(KeyEvent event) {
                if (event.getKeyCode() == KeyEvent.KEYCODE_BACK) {
                    if (event.getAction() == KeyEvent.ACTION_UP) back();
                    return true;
                }
                return super.dispatchKeyEvent(event);
            }
        };
        popup.setOverScrollMode(View.OVER_SCROLL_IF_CONTENT_SCROLLS);
        popup.addView(content);
        list = col();
        tools = V5Stage.enabled(c) && (!(host instanceof FloatingCompanion) || s.enabled("overlayV2"))
                ? new V5Controls(c, this) : null;
    }

    // The anonymous greeting and microphone contain no conversation or routing data.
    boolean showingGreeting() {
        return page == Page.CHAT && s.target.host == null && PhoneScreenService.active() == null
                && !s.calling() && !s.waitingForReply() && s.history().lines().isEmpty()
                && (s.status.isEmpty() || "随时和我说话".equals(s.status));
    }

    // Only an explicitly allowlisted debug build may capture disposable sessions.
    // Neither a title nor a matching directory name is authority to share a chat.
    private static final Set<String> evidenceSessions =
            BuildConfig.DEBUG && !BuildConfig.OVERLAY_EVIDENCE_SESSIONS.isEmpty()
                    ? new HashSet<>(Arrays.asList(BuildConfig.OVERLAY_EVIDENCE_SESSIONS.split(",")))
                    : Collections.emptySet();
    private boolean evidenceRows;

    boolean testTarget() {
        return !evidenceSessions.isEmpty() && evidenceSessions.contains(s.target.session)
                && s.snapshot != null && s.target.matches(s.snapshot) && !s.stale;
    }

    boolean testPanel() {
        if (!testTarget() || s.switching || s.canRetry() || s.selectionFailed()) return false;
        switch (page) {
            case SESSIONS: case WORK: return evidenceRows;
            case VERIFY: return candidate != null && evidenceSessions.contains(candidate.id);
            case CHAT: case HISTORY: case CHAT_INPUT: case CONSENT:
            case LOGIN: case LONG: case SETTINGS: case MORE: case ROLES: return true;
            default: return false;
        }
    }

    void attach() {
        attached = true;
        if (!s.calling()) VoiceWarmup.hint(c);
        if (host instanceof CompanionSession.Observer) s.observe((CompanionSession.Observer)host, this);
        else s.observe(this);
        draw();
    }
    void leaveEditor() {
        if (page == Page.PROPOSAL) {
            s.rejectProposal();
            s.publish();
        }
        if (editing || page == Page.PROPOSAL || page == Page.VERIFY || page == Page.CONFIRM_ROLE
                || page == Page.SAVE_MEMORY || page == Page.CONSENT || page == Page.CLEAR_HISTORY) show(Page.CHAT);
    }
    void detach() {
        attached = false;
        s.main.removeCallbacks(dismissText);
        revealText = false;
        if (speakerDialog != null) speakerDialog.dismiss();
        speech.detach();
        if (page == Page.CLEAR_HISTORY) {
            clearRequest = null;
            page = Page.CHAT;
            cardKey = "";
        }
        pickerReturn = null;
        openRequest = null;
        if (host instanceof CompanionSession.Observer) s.detach((CompanionSession.Observer)host);
        s.detach(this);
        s.main.removeCallbacks(renderFrame);
        redial.clear();
    }
    int d(int value) { return dp(c, value); }
    private int screen() { return c.getResources().getDisplayMetrics().widthPixels; }
    private int width() { return Math.min(d(336), screen() - d(22)); }
    private LinearLayout col() {
        LinearLayout row = new LinearLayout(c);
        row.setOrientation(LinearLayout.VERTICAL);
        return row;
    }
    private LinearLayout row(LinearLayout parent) {
        LinearLayout row = new LinearLayout(c);
        row.setGravity(Gravity.CENTER_VERTICAL);
        parent.addView(row);
        return row;
    }
    void buttonRole(TextView v, Runnable action) {
        v.setAccessibilityDelegate(new View.AccessibilityDelegate() {
            @Override public void onInitializeAccessibilityNodeInfo(View view, android.view.accessibility.AccessibilityNodeInfo info) {
                super.onInitializeAccessibilityNodeInfo(view, info);
                info.setClassName(Button.class.getName());
            }
        });
        v.setOnClickListener(view -> action.run());
    }
    private TextView chip(LinearLayout parent, String label, boolean accent, Runnable action) {
        TextView v = text(c, label, 14, accent ? WHITE : GREEN, true);
        v.setSingleLine(true);
        v.setEllipsize(TextUtils.TruncateAt.END);
        v.setGravity(Gravity.CENTER);
        v.setContentDescription(label);
        v.setBackground(new android.graphics.drawable.RippleDrawable(
                android.content.res.ColorStateList.valueOf(0x288960ef),
                shape(c, accent ? moss : WHITE, 24, EDGE, accent ? 0 : 1), null));
        v.setPadding(d(11), d(7), d(11), d(7));
        v.setMinWidth(d(44));
        v.setMinHeight(d(44));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-2, -2);
        lp.setMargins(d(2), d(2), d(2), d(2));
        parent.addView(v, lp);
        buttonRole(v, action);
        return v;
    }
    private TextView info(LinearLayout parent, String label, int size, int color) {
        TextView t = text(c, label, size, color, size >= 16);
        t.setPadding(d(10), d(7), d(10), d(7));
        parent.addView(t, new LinearLayout.LayoutParams(-1, -2));
        return t;
    }
    private TextView option(LinearLayout parent, String label, boolean current, Runnable action) {
        TextView view = info(parent, (current ? "✓  " : "") + label, 15, current ? moss : INK);
        view.setGravity(Gravity.CENTER_VERTICAL);
        view.setMinHeight(d(46));
        view.setBackground(shape(c, current ? mint : WHITE, 12, EDGE, 0));
        buttonRole(view, action);
        return view;
    }
    private EditText editor(String value, String hint, java.util.function.Consumer<String> change) {
        EditText v = new EditText(c);
        v.setTextSize(15);
        v.setTextColor(INK);
        v.setHintTextColor(MUTED);
        v.setHint(hint);
        v.setBackground(shape(c, PAPER, 12, EDGE, 1));
        v.setMinHeight(d(46));
        v.setMaxLines(5);
        v.setPadding(d(12), d(9), d(12), d(9));
        v.setText(value);
        v.setSelection(value.length());
        v.addTextChangedListener(new TextWatcher() {
            public void beforeTextChanged(CharSequence a,int b,int e,int i) {}
            public void onTextChanged(CharSequence a,int b,int e,int i) {}
            public void afterTextChanged(Editable value) { change.accept(value.toString()); }
        });
        content.addView(v, new LinearLayout.LayoutParams(-1, -2));
        return v;
    }

    private boolean canBrowse() {
        if (!s.calling() || VoiceSessionService.canPauseForInput(s.voiceKey)) return true;
        android.widget.Toast.makeText(c, "通话尚未就绪，请稍后再选择会话", android.widget.Toast.LENGTH_SHORT).show();
        return false;
    }

    void verify(SessionSummary row) {
        if (!canBrowse()) return;
        s.browse();
        String ws = row.workspaceId.isEmpty() ? pickerWorkspace() : row.workspaceId;
        confirm(ws, row.backend, row.accountId, row, () -> enterSession(row, ws));
    }

    String pickerWorkspace() {
        return page == Page.SESSIONS && !browsingWorkspace.isEmpty() ? browsingWorkspace : s.target.workspace;
    }

    void browseWorkspace(String workspaceId) {
        // Browsing must not change the committed session, drafts or grants.
        if (!canBrowse()) return;
        browsingWorkspace = workspaceId;
        pick(Page.SESSIONS);
    }

    private void createSession() {
        String ws = pickerWorkspace();
        Target t = s.target;
        if (ws.isEmpty()) { pick(Page.WORK); return; }
        if (!ws.equals(t.workspace)) {
            confirm(ws, t.backend, t.account, null, () -> enterSession(null, ws), true);
        } else enterSession(null, ws);
    }

    private void enterSession(SessionSummary row, String workspaceId) {
        if (!canBrowse()) return;
        PickerPlace origin = page == Page.SESSIONS ? new PickerPlace() : pickerReturn;
        show(Page.CHAT);
        pickerReturn = origin;
        String destination = row == null || row.workspaceId.isEmpty() ? workspaceId : row.workspaceId;
        readDestination = workspaceLabel(destination) + " · " + (row == null ? "新会话" : row.title);
        openRequest = new Object();
        if (row == null) s.newSession(workspaceId, openRequest);
        else s.choose(row, workspaceId, openRequest);
        readEpoch = s.selectionEpoch();
    }

    private static Map<String, String> workspaceTags(List<WorkspaceItem> rows) {
        Map<String, Set<String>> groups = new HashMap<>();
        for (WorkspaceItem row : rows)
            groups.computeIfAbsent(row.name, k -> new HashSet<>()).add(row.id);
        return duplicateTags(groups);
    }

    private static String workspaceLabel(WorkspaceItem item, Map<String, String> tags) {
        String tag = tags.get(item.id);
        return tag == null ? item.name : tag + " · " + item.name;
    }

    // A handshake replaces the workspace list as a unit. Do not rehash it for each row or voice frame.
    private Handshake labeledPeer;
    private final Map<String, String> workspaceLabels = new HashMap<>();

    String workspaceLabel(String id) {
        Handshake peer = s.handshake;
        if (peer != labeledPeer) {
            labeledPeer = peer;
            workspaceLabels.clear();
            if (peer != null) {
                Map<String, String> tags = workspaceTags(peer.workspaces);
                for (WorkspaceItem item : peer.workspaces)
                    workspaceLabels.put(item.id, workspaceLabel(item, tags));
            }
        }
        return workspaceLabels.getOrDefault(id, id.isEmpty() ? "未选工作区" : "工作区待核对");
    }

    private String accountLabel(String id) {
        String name = s.accountName(id);
        return name.equals(id) ? "账号待核对" : name;
    }

    private String sessionLabel(SessionSummary row) {
        String tag = sessionTags(s.catalog, pickerWorkspace(), all).get(row.id);
        return tag == null ? row.title : tag + " · " + row.title;
    }

    void verifyRoute(String ws, String backend, String account) {
        if (!canBrowse()) return;
        s.browse();
        confirm(ws, backend, account, null, () -> {
            if (s.target.backend.equals(backend) && s.target.account.equals(account)) s.selectWorkspace(ws);
            else s.choose(ws, backend, account);
        });
    }

    private void confirm(String ws, String backend, String account, SessionSummary row, Runnable accept) {
        confirm(ws, backend, account, row, accept, false);
    }

    private void confirm(String ws, String backend, String account, SessionSummary row, Runnable accept, boolean create) {
        reviewingTask = false;
        Target t = s.target;
        if (t.host == null) { show(Page.CHAT); return; }
        String destination = create ? "新会话 · 首次派发时创建"
                : row == null ? "接续上次会话，无历史时新建" : sessionLabel(row);
        confirmText = "当前  " + workspaceLabel(t.workspace) + " · " + t.title
                + "\n目标  " + workspaceLabel(ws) + " · " + destination
                + "\n" + t.host.label + " · " + RelayStore.backendDisplayName(backend) + " · " + accountLabel(account)
                + "\n接入成功后才切换输入目标。"
                + (s.paused ? "\n语音已暂停，返回后可手动继续。" : "")
                + (PhoneScreenService.active() != null ? "\n确认接入将停止当前屏幕共享。" : "");
        candidate = row;
        confirmTarget = t.key;
        confirmEpoch = s.selectionEpoch();
        confirmAction = accept;
        show(Page.VERIFY);
    }

    void reviewTask(String value, String mode) {
        Target t = s.target;
        if (value.isEmpty() || s.switching || t.host == null || !s.supportsTargetChecks()
                || !s.currentSelection(s.selectionEpoch(), t.key) || !value.equals(s.draft(true).trim())) {
            s.notice("请重新核对任务内容和目标");
            show(Page.CHAT);
            return;
        }
        String policy = s.policy();
        reviewingTask = true;
        candidate = null;
        confirmText = s.label(t) + "\n目录标识  " + t.workspace + "\n\n" + value;
        confirmTarget = t.key;
        confirmEpoch = s.selectionEpoch();
        confirmAction = () -> {
            if (!value.equals(s.draft(true).trim()) || !policy.equals(s.policy()))
                s.notice("任务或审批策略已变化，请重新核对");
            else s.submit(value, mode, null);
        };
        show(Page.VERIFY);
    }

    private boolean current(long epoch, String key) {
        if (s.currentSelection(epoch, key)) return true;
        s.notice("目标已变化，请重新核对");
        show(Page.CHAT);
        return false;
    }

    void chooseRole(String id) {
        if (s.target.role.equals(id)) { show(Page.CHAT); return; }
        if (!s.calling()) { s.setRole(id); show(Page.CHAT); return; }
        pendingRole = id;
        confirmVoice = s.voiceKey;
        show(Page.CONFIRM_ROLE);
    }
    void toggle() {
        if (expanded) collapse();
        else {
            if (!s.calling()) VoiceWarmup.hint(c);
            expanded = true;
            show(Page.CHAT);
        }
    }
    void collapse() {
        if (s.switching) s.cancelSelection();
        expanded = false;
        show(Page.CHAT);
    }
    // Save only list state. Never capture an authorization, a confirmation or a send callback.
    private static final class ScrollMark {
        Object anchor;
        int offset, fallback;
    }

    private final class PickerPlace {
        final String owner = s.target.key, workspace = browsingWorkspace, text = query;
        final boolean global = all, searching = search, focused = editing && input != null && input.hasFocus();
        final int cursor = input == null ? 0 : input.getSelectionStart();
        final PickerRows rows = pickerRows;
        final ScrollMark unfiltered = beforeSearch;
        final ScrollMark position = viewport == null ? null : viewport.position();
    }

    private void returnToList() {
        PickerPlace origin = pickerReturn;
        if (origin == null || !origin.owner.equals(s.target.key) || s.handshake == null || !s.sameIdentity()) {
            show(Page.CHAT);
            return;
        }
        show(Page.SESSIONS, origin);
    }

    void showFromProfile(Page panel, Runnable back) {
        show(panel);
        if (page != panel) return;
        profileEntry = panel;
        returnToProfile = back;
    }

    void back() {
        // A direct personal-settings shortcut has a different parent from the
        // identical panel reached inside the voice preferences or overlay.
        if (page == profileEntry && returnToProfile != null) {
            Runnable back = returnToProfile;
            show(Page.CHAT);
            back.run();
            return;
        }
        if (page == Page.APPEARANCE && appearanceFromSettings) { show(Page.SETTINGS); return; }
        if (page == Page.DRAGON_VOICE) { show(Page.SETTINGS); return; }
        if (page == Page.CLEAR_HISTORY) { show(Page.SETTINGS); return; }
        if (page == Page.VERIFY && pickerReturn != null && !reviewingTask) {
            if (current(confirmEpoch, confirmTarget)) returnToList();
            return;
        }
        if (page != Page.CHAT) {
            if (s.switching) s.cancelSelection();
            if (page == Page.PROPOSAL) s.rejectProposal();
            show(Page.CHAT);
        } else if (c instanceof Activity) host.close();
        else collapse();
    }
    void show(Page next) { show(next, null); }

    private void show(Page next, PickerPlace restore) {
        if (page == Page.DRAGON_VOICE || next == Page.DRAGON_VOICE) speech.stop();
        pickerReturn = next == Page.VERIFY && page == Page.SESSIONS && !reviewingTask ? new PickerPlace() : null;
        if (next != Page.CONSENT) screenAfterConsent = false;
        if (next != Page.CLEAR_HISTORY) clearRequest = null;
        if (next != Page.CONFIRM_END) {
            endingScreen = null;
            endingCall = null;
        }
        if ((next == Page.CHAT_INPUT || next == Page.TASK_INPUT) && s.switching) {
            s.notice("切换完成后再输入");
            return;
        }
        if (editing) {
            InputMethodManager ime = c.getSystemService(InputMethodManager.class);
            if (ime != null) ime.hideSoftInputFromWindow(editorBar() ? tools.getWindowToken() : popup.getWindowToken(), 0);
        }
        if (next != Page.VERIFY) {
            reviewingTask = false;
            confirmAction = null;
            candidate = null;
            confirmText = null;
        }
        if (next != Page.CHAT || expanded) peek = false;
        if (next != Page.SESSIONS) browsingWorkspace = "";
        openRequest = null;
        readDestination = "";
        if (next == Page.CHAT || page == Page.CHAT) {
            profileEntry = null;
            returnToProfile = null;
        }
        if (next != page) appearanceFromSettings = next == Page.APPEARANCE && page == Page.SETTINGS;
        page = next;
        search = false;
        confirmedText = null;
        rowKey = null;
        locate = true;
        viewport = null;
        pickerHeight = 0;
        chatSend = null;
        if (restore != null) pickerRows = restore.rows;
        else if (next == Page.SESSIONS || next == Page.WORK) pickerRows = new PickerRows();
        if (page != Page.CHAT) expanded = true;
        editing = false;
        query = "";
        all = false;
        input = null;
        cardKey = "";
        beforeSearch = restoreScroll = null;
        if (restore != null) {
            browsingWorkspace = restore.workspace;
            query = restore.text;
            search = restore.searching;
            all = restore.global;
            beforeSearch = restore.unfiltered;
            restoreScroll = restore.position;
            locate = false;
        }
        popup.scrollTo(0, 0);
        draw();
        if (restore != null && page == Page.SESSIONS && input != null) {
            input.setSelection(Math.max(0, Math.min(query.length(), restore.cursor)));
            if (restore.focused) focus(input);
        }
    }
    void pick(Page next) {
        if (!canBrowse()) return;
        if (next == Page.WORK || next == Page.SESSIONS) {
            if (s.target.host == null || s.handshake == null) { show(Page.CONNECT); return; }
            if (next == Page.SESSIONS && browsingWorkspace.isEmpty() && s.target.workspace.isEmpty())
                next = Page.WORK;
        }
        s.browse();
        show(next);
        if (next == Page.SESSIONS) s.refreshCatalog(s.target.host);
    }

    void askVoice() {
        askVoice(android.os.SystemClock.elapsedRealtime());
    }

    private boolean needsVoicePairing(Target t) {
        DragonVoice.Profile profile = DragonVoice.forRole(c, t.role);
        return profile != null && profile.personal() && !PersonalVoice.paired(c, t.scope);
    }

    void askVoice(long tapAt) {
        if (s.connecting || s.switching || s.waitingForReply() || (s.calling() && !s.paused)) return;
        revealText = false;
        VoiceArbiter.shared().quietCue();
        speech.stop();
        VoiceWarmup.hint(c);
        expanded = true;
        VoiceRequest request = s.voiceRequest(tapAt);
        if (!request.signedIn()) {
            show(Page.LOGIN);
        } else if (needsVoicePairing(s.target)) {
            show(Page.DRAGON_VOICE);
        } else if (s.needsConsent()) {
            screenAfterConsent = false;
            show(Page.CONSENT);
        } else {
            host.voice(request);
            show(Page.CHAT);
        }
    }

    @Override public void sharedUserDraft() {
        // The floating chat never renders transcripts (see bubbleView).
        if (!(host instanceof FloatingCompanion) || !chat()) changed();
    }

    @Override public void changed() {
        if (c instanceof Activity && ((Activity)c).isDestroyed()) return;
        s.main.removeCallbacks(renderFrame);
        s.main.post(renderFrame);
    }

    private void renderChanged() {
        if (!attached) return;
        boolean visible = c instanceof Activity ? ((Activity)c).hasWindowFocus()
                : !V5Stage.visible() && visibleSurface();
        speech.update(visible, page == Page.DRAGON_VOICE);
        draw();
        // Wait for layout to remove a hidden dock and for any target change
        // published together with a hangup to settle.
        if (host instanceof FloatingCompanion && redial.shouldHint(s.target.key, s.calling(), this::canRedial))
            VoiceWarmup.redial(c);
    }

    private boolean visibleSurface() {
        if (host instanceof FloatingCompanion) return ((FloatingCompanion)host).visiblePet();
        View active = host instanceof V5Stage ? (V5Stage)host : dock;
        return active.isAttachedToWindow() && active.isShown() && active.getWindowVisibility() == View.VISIBLE;
    }

    private boolean canRedial() {
        return page == Page.CHAT && !editing && !s.switching && !s.connecting && !s.waitingForReply()
                && !s.resumeRequested && !s.needsConsent() && visibleSurface() && MainActivity.voiceOwner() != null;
    }

    private void draw() {
        if (page == Page.CONFIRM_END && (endingScreen != PhoneScreenService.active()
                || !s.voiceKey.equals(endingCall) || endingEpoch != s.selectionEpoch())) {
            collapse();
            return;
        }
        // A grant from the activity can arrive while a previous overlay menu is hidden.
        // Only dismiss that old menu. Leave editors and pending confirmations intact.
        if (host instanceof FloatingCompanion && shownScreen != PhoneScreenService.active()
                && PhoneScreenService.active() != null && !editing
                && (page == Page.MORE || page == Page.SETTINGS || picker())) {
            show(Page.CHAT);
            return;
        }
        Target t = s.target;
        boolean expired = (page == Page.CHAT_INPUT || page == Page.TASK_INPUT) && input != null
                && !s.currentSelection(draftEpoch, t.key);
        if (!lastTarget.equals(t.key) || expired) {
            if (!lastTarget.isEmpty() && page != Page.CHAT && page != Page.SETTINGS
                    && !(page == Page.LOGIN && !s.signedIn())) {
                if (editing) {
                    InputMethodManager ime = c.getSystemService(InputMethodManager.class);
                    if (ime != null) ime.hideSoftInputFromWindow(editorBar() ? tools.getWindowToken() : popup.getWindowToken(), 0);
                }
                page = Page.CHAT;
                input = null;
                chatSend = null;
                editing = false;
            }
            pickerRows.clear();
            pickerReturn = null;
            clearRequest = null;
            browsingWorkspace = "";
            lastTarget = t.key;
            revealText = false;
            answers.clear();
            selected = speaker = "";
            confirmAction = null;
            confirmText = confirmedText = null;
            candidate = null;
            shown = null;
            cardKey = "";
        }
        if (s.consumeOpened(openRequest)) {
            pickerReturn = null;
            pickerRows.clear();
            readDestination = "";
            openRequest = null;
            if (attached && expanded && page == Page.CHAT && visibleSurface()) {
                if (host instanceof FloatingCompanion) host.console();
                else page = Page.SESSION_DETAIL;
            }
        }
        if (!s.proposal().isEmpty() && page != Page.PROPOSAL) {
            page = Page.PROPOSAL;
            expanded = true;
            input = null;
        }
        if (page == Page.PROPOSAL && s.proposal().isEmpty()) page = Page.CHAT;
        boolean call = s.calling();
        boolean alert = (s.tasks.containsKey(t.key) && s.tasks.get(t.key).unknown) || (t.host != null && CompanionMac.get().pending(t.host.id) > 0) || (s.snapshot != null && (!s.snapshot.pending.isEmpty() || s.snapshot.isActive()))
                || s.tasks.values().stream().anyMatch(x -> !x.owner.key.equals(t.key));
        // In the overlay both shortcuts also lead to pairing when there is no computer yet.
        boolean showTargets = s.enabled("quickSessionSwitch") && (expanded || s.enabled("pinned") || call)
                && (!(host instanceof FloatingCompanion) || PhoneScreenService.active() == null)
                && (picker() || (host instanceof FloatingCompanion && chat()));
        String controls = Arrays.asList(t.key, pickerWorkspace(), workspaceLabel(pickerWorkspace()), t.title, s.switching, s.busy(),
                s.state, s.paused, s.muted, call, s.waitingForReply(), s.resumeRequested, expanded, showTargets, left, alert, screen()).toString();
        alertPending = alert;
        if (call || alert || s.waitingForReply() || PhoneScreenService.active() != null) peek = false;
        if (tools == null && !dockKey.equals(controls)) {
            dockKey = controls;
            dock.removeAllViews();
            dock.setGravity(left ? Gravity.START : Gravity.END);
            if (showTargets) {
                LinearLayout names = row(dock);
                int slot = Math.min(d(132), (screen() - d(112)) / 2);
                String workLabel = t.host == null ? "工作区" : workspaceLabel(pickerWorkspace());
                String sessionLabel = t.host == null ? "会话" : pickerWorkspace().equals(t.workspace) ? t.title : "选择会话";
                workspace = chip(names, "▤  " + workLabel, false, () -> pick(Page.WORK));
                workspace.setMaxWidth(slot);
                workspace.setContentDescription("工作区 " + workLabel);
                session = chip(names, "◌  " + sessionLabel, false, () -> pick(Page.SESSIONS));
                session.setContentDescription("会话 " + sessionLabel);
                session.setMaxWidth(slot);
            }
            LinearLayout actions = row(dock);
            if (expanded && !call) {
                chip(actions, "键盘", false, () -> show(Page.CHAT_INPUT));
                chip(actions, "•••", false, () -> show(Page.MORE)).setContentDescription("更多");
            }
            if (s.waitingForReply()) {
                TextView end = chip(actions, "停止等待", false, s::stopWaiting);
                end.setTextColor(rust);
                end.setContentDescription("结束文字对话");
            } else if (alert && !call) chip(actions, "任务", false, () -> show(Page.TASKS));
            if (call) {
                if (s.paused) chip(actions, "继续", true, this::askVoice);
                else if (s.connecting) {
                    if ("buffering".equals(s.state) || (s.muted && "starting".equals(s.state))) {
                        TextView mic = chip(actions, s.muted ? "开麦" : "本机收音", true,
                                () -> s.voiceAction(VoiceSessionService.ACTION_TOGGLE_MUTE));
                        mic.setContentDescription(s.muted ? "已静音，点按开麦" : "本机收音中，点按静音");
                    } else chip(actions, "连接中", false, () -> {}).setEnabled(false);
                } else if (s.state.equals("speaking") || s.state.equals("thinking"))
                    chip(actions, "打断", true, () -> s.voiceAction(VoiceSessionService.ACTION_BARGE_IN));
                else chip(actions, s.muted ? "已静音" : "在听", true, () -> s.voiceAction(VoiceSessionService.ACTION_TOGGLE_MUTE));
                if (!s.paused && !s.connecting && (s.state.equals("speaking") || s.state.equals("thinking")))
                    chip(actions, s.muted ? "开麦" : "静音", false, () -> s.voiceAction(VoiceSessionService.ACTION_TOGGLE_MUTE));
                chip(actions, "结束语音", false, this::endVoice).setTextColor(rust);
                if (expanded) chip(actions, "•••", false, () -> show(Page.MORE)).setContentDescription("更多");
            } else {
                TextView mic = chip(actions, s.resumeRequested ? "继续" : "", true, this::askVoice);
                VoiceWarmup.onPress(mic);
                if (!s.resumeRequested) {
                    Drawable glyph = c.getDrawable(android.R.drawable.ic_btn_speak_now).mutate();
                    glyph.setBounds(0, 0, d(23), d(23));
                    glyph.setTint(WHITE);
                    mic.setCompoundDrawables(glyph, null, null, null);
                }
                mic.setContentDescription(s.resumeRequested ? "继续语音" : "开始语音");
                mic.setEnabled(!s.switching && !s.connecting && !s.waitingForReply());
            }
        }
        if (page == Page.MORE || page == Page.SETTINGS || page == Page.DRAGON_VOICE) {
            String state = s.voiceKey + "/" + s.calling() + "/" + s.paused + "/" + s.muted + "/" + s.connecting;
            if (!state.equals(menuState)) cardKey = "";
            menuState = state;
        }
        if (shownScreen != PhoneScreenService.active()) {
            shownScreen = PhoneScreenService.active();
            if (page == Page.MORE || page == Page.SETTINGS || page == Page.CHAT) cardKey = "";
            if (page == Page.CHAT_INPUT && screenHint != null)
                screenHint.setVisibility(shownScreen == null ? View.GONE : View.VISIBLE);
        }
        boolean fresh = shown != s.snapshot || !shownTitle.equals(t.title);
        shownTitle = t.title;
        shown = s.snapshot;
        if (page == Page.CHAT) {
            editing = false;
            bubbleView();
        } else if (page == Page.MAC || ((page == Page.TASKS || page == Page.SESSION_DETAIL) && !editing) || cardKey.isEmpty() || !cardKey.equals(page.name()) ||
                (fresh && !editing && (page == Page.TASKS || page == Page.DETAILS || page == Page.HISTORY))) {
            cardKey = page.name();
            buildPage();
        } else if (page == Page.SESSIONS || page == Page.WORK) renderChoices();
        if (page == Page.CHAT_INPUT && chatSend != null) {
            boolean waiting = s.waitingForReply();
            chatSend.setEnabled(!waiting && !s.switching);
            chatSend.setText(waiting ? "等待回复" : s.calling() ? "结束语音并发送" : "发送");
        }
        if (tools != null) tools.update(showTargets, editorBar() ? input : null);
        host.layout(editing);
    }

    private String desktopText(ChatMessage message) {
        return message.truncated && !message.text.isEmpty() ? "【电脑已截断】" + message.text : message.text;
    }

    private void bubbleView() {
        // Keep transcripts in the activity and explicit history. Never copy them to a
        // cross-app window, its accessibility tree or its redraw key.
        boolean floating = host instanceof FloatingCompanion;
        boolean legacy = tools == null;
        boolean showLines = !floating && (legacy || captions() || revealText);
        List<ConversationTimeline.Line> local = showLines ? s.history().lines() : Collections.emptyList();
        String user = "", ai = "";
        // A desktop change affects the next turn. Keep the current subtitle
        // visible while the assistant is thinking or speaking.
        boolean live = s.calling() && !s.paused && !local.isEmpty()
                && ("thinking".equals(s.state) || "speaking".equals(s.state))
                && local.get(local.size() - 1).key.startsWith(s.voiceKey + ".");
        boolean desktop = showLines && !revealText && !live && s.preferDesktop(shown);
        boolean userTruncated = false, aiTruncated = false;
        if (desktop) {
            for (ChatMessage m : shown.messages) {
                if ("user".equals(m.role)) { user = m.text; userTruncated = m.truncated; ai = ""; aiTruncated = false; }
                else if ("assistant".equals(m.role)) { ai = m.text; aiTruncated = m.truncated; }
            }
            if (shown.isActive() || ai.isEmpty()) { ai = shown.banner(); aiTruncated = false; }
        } else {
            for (ConversationTimeline.Line line : local) {
                if (line.user) { user = line.text; ai = ""; }
                else ai = line.text;
            }
        }
        if (showLines && s.waitingForReply()) { user = s.textQuestion(); ai = ""; userTruncated = aiTruncated = false; }
        if (revealText && !s.waitingForReply()) {
            if (local.isEmpty() || !local.get(local.size() - 1).key.startsWith("text.") || !s.status.isEmpty()) {
                revealText = false;
                if (!captions()) { user = ""; ai = ""; }
            } else if (!textTimer) {
                textTimer = true;
                s.main.postDelayed(dismissText, 12000);
            }
        }
        boolean targetNotice = s.switching || s.inFlightForDisplay() || s.stale || s.canRetry();
        if (targetNotice) { ai = s.status; aiTruncated = false; }
        boolean waiting = s.calling() && (s.connecting || s.paused);
        // Readiness, pause, mute and speaker state belong to the character. Only a
        // failure or privacy-relevant transition merits a persistent explanation.
        String callNotice = s.calling() && ("buffering".equals(s.state) || (s.paused
                && !s.voiceStatus.equals("已暂停") && !s.voiceStatus.equals("语音已暂停"))) ? s.voiceStatus : "";
        long attempt = s.selectionEpoch();
        String callKey = s.voiceKey;
        PhoneScreenService sharing = PhoneScreenService.active();
        String capture = sharing != null && (legacy || !sharing.contentVisible() || sharing.awaitingVoiceTool())
                ? screenState() : "";
        boolean invite = legacy && s.showScreenPrompt();
        String marker = Arrays.asList("bubble", attempt, callKey, s.muted, s.connecting, desktop, s.calling(), s.status, callNotice, user, ai, userTruncated, aiTruncated, expanded, s.paused, left, s.hasNewContext(), s.canRetry(), s.selectionFailed(), s.needsResultCheck(), alertPending, s.waitingForReply(), screen(), legacy, capture, speech.playing()).toString();
        if (invite) marker += ":screen-invite";
        if (marker.equals(cardKey)) return;
        cardKey = marker;
        content.removeAllViews();
        content.setBackground(null);
        content.setMinimumWidth(0);
        content.setPadding(d(4), d(4), d(4), d(4));
        content.setGravity(host instanceof V5Stage ? Gravity.CENTER_HORIZONTAL : left ? Gravity.START : Gravity.END);
        // Collapsed overlays may only show the capture/recording notices, never the rest of the card.
        boolean minimal = floating && !legacy && !expanded;
        boolean visible = !minimal || !callNotice.isEmpty() || !capture.isEmpty();
        popup.setVisibility(visible ? View.VISIBLE : View.GONE);
        if (!visible) return;
        if (legacy && speech.playing()) chip(content, "停止播报", true, speech::stop);
        if (floating && legacy && s.calling() && sharing == null && !invite && CompanionTextClient.supported())
            chip(content, "看手机屏幕", true, () -> {
                if (attached && page == Page.CHAT && callKey.equals(s.voiceKey)
                        && attempt == s.selectionEpoch() && PhoneScreenService.active() == null) requestScreen();
            });
        if (floating && legacy)
            chip(content, "返回应用",false,this::returnToApp);
        if (sharing != null) {
            if (legacy) chip(content, "正在共享屏幕 · 停止", false, () -> stopScreen(sharing)).setTextColor(rust);
            if (!capture.isEmpty())
                info(content, capture, 13, moss).setBackground(shape(c, WHITE, 12, EDGE, 1));
        }
        if (!callNotice.isEmpty() && !callNotice.equals(ai))
            info(content, callNotice, 13, moss).setBackground(shape(c, WHITE, 12, EDGE, 1));
        if (minimal) return;
        // A refused switch keeps the old reply. Show why even when a paused call has its own notice.
        boolean refused = s.status.startsWith("目标已变化") || s.status.startsWith("目录不可用")
                || s.status.startsWith("目录、账号或引擎不可用");
        if (refused && !ai.equals(s.status) && !callNotice.equals(s.status))
            info(content, s.status, 13, rust).setBackground(shape(c, WHITE, 12, EDGE, 1));
        else if (!s.calling() && callNotice.isEmpty() && !s.status.isEmpty() && !ai.equals(s.status) && (voiceFailure() || s.status.contains("失败")
                || s.status.contains("已停止等待") || s.status.contains("未收到") || s.status.contains("超时") || s.status.contains("重新连接") || s.status.contains("列表已变化") || s.status.contains("已接收")
                || s.status.contains("未确认") || s.status.contains("重新接入")
                || s.status.contains("待确认") || s.status.contains("保存") || s.status.contains("点语音气泡") || s.status.startsWith("已授权") || s.status.startsWith("请") || s.status.contains("未发送")))
            info(content, s.status, 13, rust).setBackground(shape(c, WHITE, 12, EDGE, 1));
        if (floating) {
            if (targetNotice && !s.status.isEmpty())
                info(content, s.status, 13, moss).setBackground(shape(c, WHITE, 12, EDGE, 1));
        } else {
            if (!user.isEmpty() && (!(host instanceof V5Stage) || ai.isEmpty() || waiting || s.waitingForReply()))
                bubble(user, true, "我", userTruncated);
            Role role = Role.find(s.target.role);
            if (!ai.isEmpty()) bubble(ai, false, desktop ? "电脑" : role == null ? "伙伴" : role.name, aiTruncated);
        }
        if (invite) chip(content, "看手机屏幕", true, () -> {
            if (attached && page == Page.CHAT && callKey.equals(s.voiceKey)
                    && attempt == s.selectionEpoch() && s.showScreenPrompt()) requestScreen();
        });
        if (legacy && !s.calling() && s.target.host == null && s.handshake != null)
            chip(content, "连接电脑", false, s::refresh);
        boolean uncertain = s.needsResultCheck();
        boolean failed = s.selectionFailed() || s.canRetry();
        boolean fromList = pickerReturn != null && openRequest != null && readEpoch == attempt;
        if (fromList && failed)
            info(content, "还在" + workspaceLabel(s.target.workspace) + " · " + s.target.title
                    + (uncertain ? "，请核对接入结果" : "，未打开" + readDestination), 14, rust)
                    .setBackground(shape(c, WHITE, 12, EDGE, 1));
        String owner = s.target.key;
        if (s.canRetry() && !uncertain) chip(content, "重试读取", false, () -> {
            if (attached && page == Page.CHAT && s.canRetry() && s.currentSelection(attempt, owner) && canBrowse()) {
                s.retry();
                readEpoch = s.selectionEpoch();
            }
        });
        if (fromList && failed)
            chip(content, uncertain ? "查看结果" : "返回列表", false, () -> {
                if (!attached || page != Page.CHAT || attempt != s.selectionEpoch() || pickerReturn == null
                        || !current(attempt, pickerReturn.owner)) return;
                s.cancelSelection();
                returnToList();
                if (page == Page.SESSIONS) s.refreshCatalog(s.target.host);
            });
        if (s.hasNewContext()) chip(content, "接续电脑新回复", false, () -> {
            if (attached && page == Page.CHAT && attempt == s.selectionEpoch() && callKey.equals(s.voiceKey))
                s.adoptNewContext();
        });
        if (s.switching) chip(content, "取消切换", false, () -> {
            if (attached && page == Page.CHAT && attempt == s.selectionEpoch() && s.switching) s.cancelSelection();
        });
        // Tap the thinking character to cancel a text turn. Pending tasks use the ! mark.
        if (content.getChildCount() == 0) popup.setVisibility(View.GONE);
    }

    private void bubble(String value, boolean user, String source, boolean truncated) {
        String display = truncated ? "【电脑已截断】" + value : value;
        boolean stage = host instanceof V5Stage;
        TextView v = text(c, user && !stage ? "我  " + display : display,
                15, user && !stage ? WHITE : INK, false);
        v.setLineSpacing(d(2), 1f);
        v.setMaxLines(stage || user ? 2 : 3);
        v.setMaxWidth(tools == null ? Math.min(d(310), Math.round(screen() * (user ? .60f : .66f))) :
                d(c instanceof Activity ? 304 : 275));
        v.setEllipsize(TextUtils.TruncateAt.END);
        int side = d(14), gap = d(stage ? 7 : 10);
        v.setPadding(side, gap, side, gap);
        v.setBackground(shape(c, user ? (stage ? mint : moss) : WHITE, stage ? 26 : 17, EDGE, 0));
        v.setElevation(d(2));
        v.setContentDescription(source + "，" + display + (truncated ? "。点按查看片段" : "。点按查看全文"));
        buttonRole(v, () -> { selected = value; selectedTruncated = truncated; speaker = source; show(Page.LONG); });
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-2, -2);
        lp.topMargin = d(5);
        if (stage) lp.gravity = Gravity.CENTER_HORIZONTAL;
        else if (user) lp.gravity = Gravity.END;
        content.addView(v, lp);
        if (!user && !stage) {
            View tail = new View(c) {
                final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
                final Path path = new Path();
                @Override protected void onDraw(Canvas canvas) {
                    paint.setColor(WHITE);
                    path.rewind();
                    path.moveTo(0, 0); path.lineTo(getWidth(), 0); path.lineTo(getWidth() / 2f, getHeight()); path.close();
                    canvas.drawPath(path, paint);
                }
            };
            LinearLayout.LayoutParams tip = new LinearLayout.LayoutParams(d(18), d(9));
            tip.leftMargin = tip.rightMargin = d(22);
            tip.topMargin = -d(2);
            tail.setElevation(d(3));
            content.addView(tail, tip);
        }
    }

    private void heading(String title) {
        if (fullSheet()) {
            panels.header(title, this::back);
            return;
        }
        LinearLayout bar = row(content);
        TextView header = info(bar, title, 17, INK);
        header.setLayoutParams(new LinearLayout.LayoutParams(0, -2, 1));
        chip(bar, "×", false, this::back).setContentDescription("关闭");
    }

    private String loginDestination(Target t) {
        Role role = Role.find(t.role);
        String who = role == null ? "当前角色" : role.name;
        if (t.host == null) return who + " · 本机 · 角色聊天";
        String workspace = workspaceLabel(t.workspace);
        return who + " · " + t.host.label + " · " + workspace + " / " + t.title;
    }

    private String screenState() {
        if (s.calling() && s.muted) return "已静音 · 自动画面采样已暂停";
        if (s.calling() && s.paused) return "语音已暂停 · 自动画面采样已暂停";
        if (s.connecting) return "语音连接中 · 等待新画面";
        PhoneScreenService sharing = PhoneScreenService.active();
        if (sharing != null && !sharing.contentVisible()) return "共享应用不可见 · 请回到该应用再提问";
        if (sharing != null && sharing.awaitingVoiceTool()) return "已共享 · 等待语音服务确认看屏";
        if (!s.calling()) return "未开麦 · 发送文字时附一张画面";
        return "手机画面 · 提问需要时发送一张";
    }

    void stopScreen(PhoneScreenService sharing) {
        if (sharing != PhoneScreenService.active()) return;
        PhoneScreenService.stopSharing();
        android.widget.Toast.makeText(c, "共享已停止", android.widget.Toast.LENGTH_SHORT).show();
    }

    private boolean canStartScreen() {
        String reason;
        if (s.waitingForReply()) reason = "请等本次回复结束后再共享";
        else if (s.switching || s.connecting) reason = "请等会话就绪后再共享";
        else if (s.calling() && (!VoiceSessionService.canAddScreen(s.voiceKey) || s.needsConsent()))
            reason = "当前语音连接暂不能看屏，请恢复通话后重试";
        else return true;
        Toast.makeText(c, reason, Toast.LENGTH_LONG).show();
        return false;
    }

    void requestKeyboard() {
        if (!attached) return;
        if (s.calling() && CompanionTextClient.supported()) {
            if (s.switching || !VoiceSessionService.canPauseForInput(s.voiceKey)) {
                Toast.makeText(c, "通话尚未就绪，请稍后再打开键盘", Toast.LENGTH_SHORT).show();
                return;
            }
            s.browse();
        }
        show(Page.CHAT_INPUT);
    }

    void requestScreen() {
        if (!attached) return;
        PhoneScreenService sharing = PhoneScreenService.active();
        if (sharing != null) {
            stopScreen(sharing);
            show(Page.CHAT);
            return;
        }
        if (!CompanionTextClient.supported() || !canStartScreen()) return;
        if (!s.signedIn()) { show(Page.LOGIN); return; }
        if (s.needsConsent()) {
            screenAfterConsent = true;
            show(Page.CONSENT);
        } else {
            show(Page.CHAT);
            PhoneScreenActivity.launch(c, s);
        }
    }

    private void screenOption() {
        PhoneScreenService sharing = PhoneScreenService.active();
        if (sharing == null && !CompanionTextClient.supported()) return;
        Page origin = page;
        long epoch = s.selectionEpoch();
        String key = s.target.key;
        String call = s.voiceKey;
        option(content, sharing == null ? "看手机屏幕" : "停止共享手机屏幕", false, () -> {
            if (!attached || page != origin || sharing != PhoneScreenService.active()) return;
            if (sharing != null || (call.equals(s.voiceKey) && current(epoch, key))) requestScreen();
        });
    }

    private void shortcut(LinearLayout parent, String icon, String label, Runnable action) {
        ImageButton button = new ImageButton(c);
        button.setContentDescription(label);
        button.setTooltipText(label);
        button.setScaleType(ImageView.ScaleType.CENTER_INSIDE);
        button.setImageDrawable(CompanionIcons.icon(c, icon, 23, RiceUi.PURPLE));
        button.setBackground(RiceUi.ripple(c, 0x00000000, 24));
        button.setPadding(0,0,0,0);
        button.setOnClickListener(v -> {
            if (attached && page == Page.MORE && v.isShown()) action.run();
        });
        parent.addView(button, d(48), d(48));
    }

    private void buildPage() {
        popup.setVisibility(View.VISIBLE);
        content.removeAllViews();
        content.setGravity(Gravity.START);
        content.setMinimumWidth(fullSheet() ? 0 : width());
        int inset = d(fullSheet() ? 16 : 8);
        content.setPadding(inset,d(6),inset,d(fullSheet() ? 24 : 9));
        content.setBackground(fullSheet() ? null : shape(c, WHITE, 22, EDGE, 1));
        Target t = s.target;
        editing = false;
        input = null;
        long epoch = s.selectionEpoch();
        switch (page) {
            case LOGIN:
                heading("登录后和角色聊天");
                info(content, loginDestination(t), 14, INK);
                info(content, "请在应用的聊天页登录，完成后点头顶气泡继续。配对电脑和管理任务仍可直接使用。", 15, INK);
                chip(content, "前往登录", true, () -> {
                    if (page != Page.LOGIN || !current(epoch, t.key)) return;
                    collapse();
                    c.startActivity(new Intent(c, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK |
                            Intent.FLAG_ACTIVITY_REORDER_TO_FRONT | Intent.FLAG_ACTIVITY_SINGLE_TOP)
                            .putExtra("loginSelection", epoch).putExtra("openCompanionLogin", true).putExtra("fromOverlay", host instanceof FloatingCompanion));
                });
                break;
            case CONNECT:
                heading("连接电脑");
                info(content, host instanceof FloatingCompanion ? "连接电脑后，点角色下方的工作区或会话即可切换。"
                        : "连接电脑后，可在电脑工作页选择工作区和会话。", 15, MUTED);
                option(content, "电脑配对与管理", false, () -> openApp(true));
                option(content, "继续普通聊天", false, () -> show(Page.CHAT));
                if (s.store.activeHost() != null)
                    option(content, "刷新电脑连接", false, () -> { show(Page.CHAT); s.refresh(); });
                break;
            case SESSIONS: case WORK: {
                if (tools != null) { buildPicker(); break; }
                heading(page == Page.WORK ? "工作区" : "选择会话");
                if (page == Page.SESSIONS) {
                    LinearLayout actions = row(content);
                    chip(actions, "＋ 新会话", true, this::createSession);
                    chip(actions, "全部已加载", false, () -> { all = !all; renderChoices(); });
                }
                input = editor(query, page == Page.WORK ? "搜索授权工作区" : "搜索已加载会话", v -> { query = v; renderChoices(); });
                input.setSingleLine(true);
                input.setFocusable(false);
                input.setOnClickListener(v -> focus(input));
                if (list.getParent() != null) ((ViewGroup)list.getParent()).removeView(list);
                content.addView(list, new LinearLayout.LayoutParams(-1, -2));
                renderChoices();
                break;
            }
            case VERIFY: {
                heading(reviewingTask ? "核对电脑任务" : "确认切换目标");
                Runnable action = confirmAction;
                long expected = confirmEpoch;
                String owner = confirmTarget;
                if (candidate != null && candidate.isNative())
                    info(content, "电脑会核对线程和完整目录，不匹配则保留当前会话。", 14, rust);
                info(content, confirmText, 15, INK);
                if (!s.supportsTargetChecks()) info(content, "电脑未提供完整目标校验能力。无法核实时请在电脑端打开会话。", 14, rust);
                if (!reviewingTask && pickerReturn != null)
                    chip(content, "取消", false, () -> { if (action != null && action == confirmAction) back(); });
                chip(content, reviewingTask ? "确认派发" : "确认并接入", true, () -> {
                    if (action == null || action != confirmAction || !current(expected, owner)) return;
                    if (!reviewingTask && !canBrowse()) return;
                    confirmAction = null;
                    action.run();
                    if (page == Page.VERIFY) show(Page.CHAT);
                });
                break;
            }
            case CHAT_INPUT: case TASK_INPUT: case PROPOSAL: {
                boolean proposal = page == Page.PROPOSAL, task = page != Page.CHAT_INPUT;
                if (task || tools == null || !CompanionTextClient.supported())
                    heading(proposal ? "确认派发给电脑" : task ? "电脑任务" : "云端文字对话");
                if (!task && !CompanionTextClient.supported()) {
                    info(content, "当前服务不支持悬浮文字问答，请打开应用内聊天。", 14, INK);
                    chip(content, "打开网页聊天", true, () -> openRoute("openCompanionChat"));
                    break;
                }
                if (task) {
                    info(content, s.label(t), 13, MUTED);
                    if (!s.supportsTargetChecks()) {
                        info(content, "电脑未提供目标校验，仅支持查看会话和普通聊天。", 14, rust);
                        break;
                    }
                }
                draftEpoch = epoch;
                input = editor(proposal ? s.proposal() : s.draft(task), task ? "核对任务和必要背景…" : "想对角色说什么…",
                        value -> { if (!proposal && s.currentSelection(epoch, t.key)) s.draft(task, value); });
                if (!task) {
                    screenHint = info(content, "发送时会附带当前手机画面", 13, rust);
                    screenHint.setVisibility(PhoneScreenService.active() == null ? View.GONE : View.VISIBLE);
                }
                CheckBox include = new CheckBox(c);
                if (!task && s.canAttachHistory()) {
                    include.setText("本次附带当前会话最近 6 组问答及交接摘要");
                    include.setTextColor(INK);
                    include.setTextSize(13);
                    include.setMinHeight(d(44));
                    include.setChecked(false);
                    content.addView(include, new LinearLayout.LayoutParams(-1, -2));
                }
                String editorKey = s.voiceKey;
                String proposalText = s.proposal();
                EditText draft = input;
                TextView error = task ? null : info(content, "", 13, rust);
                if (error != null) error.setVisibility(View.GONE);
                LinearLayout actions = row(content);
                TextView send = chip(actions, !task ? "发送" : proposal || tools == null ? "确认派发" : "核对任务", true, () -> {
                    String value = draft.getText().toString().trim();
                    if (value.isEmpty() || draft != input || !current(epoch, t.key)) return;
                    if (proposal && (!proposalText.equals(s.proposal()) || !editorKey.equals(s.voiceKey))) {
                        s.notice("派发内容已变化，请重新核对");
                        show(Page.CHAT);
                        return;
                    }
                    if (proposal) s.confirmProposal(value);
                    else if (task && tools != null) { reviewTask(value, "text"); return; }
                    else if (task) s.submit(value, "text", null);
                    else if (!s.signedIn()) { show(Page.LOGIN); return; }
                    else {
                        if (s.calling() && (!value.equals(confirmedText) || confirmedHistory != include.isChecked())) {
                            confirmedText = value;
                            confirmedHistory = include.isChecked();
                            error.setText("再次发送将结束语音并发送文字");
                            error.setVisibility(View.VISIBLE);
                            host.layout(true);
                            return;
                        }
                        String rejected = s.askText(value, include.isChecked(), editorKey);
                        if (!rejected.isEmpty()) {
                            error.setText(rejected);
                            error.setVisibility(View.VISIBLE);
                            host.layout(true);
                            return;
                        }
                        revealText = host instanceof V5Stage;
                        textTimer = false;
                        s.main.removeCallbacks(dismissText);
                    }
                    show(Page.CHAT);
                });
                if (!task) chatSend = send;
                chip(actions, proposal ? "取消派发" : "保留草稿", false, this::back);
                if (tools != null && !task) {
                    actions.setVisibility(View.GONE);
                    content.removeView(input);
                    tools.update(false, input);
                    if (!s.canAttachHistory() && PhoneScreenService.active() == null && !s.calling()
                            && host instanceof V5Stage) {
                        content.setMinimumWidth(0);
                        content.setGravity(Gravity.CENTER_HORIZONTAL);
                        content.setBackground(null);
                        List<ConversationTimeline.Line> lines = s.history().lines();
                        String message = "今天想聊点什么？";
                        for (int i = lines.size() - 1; i >= 0; i--) {
                            ConversationTimeline.Line line = lines.get(i);
                            if (line.complete && !line.user) { message = line.text; break; }
                        }
                        Role role = Role.find(t.role);
                        bubble(message, false, role == null ? "伙伴" : role.name, false);
                    } else if (!s.canAttachHistory() && PhoneScreenService.active() == null) {
                        error.setText(s.calling() ? "发送前需确认结束语音" : "仅发送本次文字，不使用麦克风");
                        error.setVisibility(View.VISIBLE);
                    }
                }
                if (!proposal) focus(input);
                else {
                    input.setFocusable(false);
                    input.setOnClickListener(v -> focus(input));
                }
                break;
            }
            case CONSENT:
                heading("接续电脑对话");
                if (screenAfterConsent)
                    info(content, "先选择是否接续电脑会话。两种选择都可在下一步单独授权共享手机屏幕。", 14, moss);
                info(content, workspaceLabel(t.workspace) + "\n允许云端语音服务读取此工作区中所选会话最近 6 组完整问答与匹配的交接摘要？不含工具日志、截图或附件。语音派发成功时可向已配置角色写入接收状态。可在偏好中撤回。", 15, INK);
                chip(content, "允许接续", true, () -> { if (current(epoch, t.key)) authorize(true); });
                chip(content, "仅普通聊天", false, () -> { if (current(epoch, t.key)) authorize(false); });
                break;
            case SAVE_MEMORY: {
                heading("保存到当前角色记忆");
                String excerpt = s.memoryExcerpt();
                if (excerpt.isEmpty()) info(content, "没有可保存的完整问答", 14, MUTED);
                else {
                    info(content, "以下内容将保存到「" + t.host.label + "」的角色记忆，可能在其他会话中使用。", 14, MUTED);
                    info(content, excerpt, 15, INK);
                    chip(content, "确认保存", true, () -> {
                        if (current(epoch, t.key)) s.saveMemory(excerpt);
                        show(Page.CHAT);
                    });
                }
                break;
            }
            case MORE: {
                boolean floating = host instanceof FloatingCompanion;
                PhoneScreenService sharing = PhoneScreenService.active();
                String call = s.voiceKey;
                content.setGravity(Gravity.CENTER_HORIZONTAL);
                if (floating) content.setMinimumWidth(0);
                LinearLayout quick = row(content);
                if (floating) shortcut(quick, "home", "返回应用", this::returnToApp);
                else shortcut(quick, "history", "对话记录", () -> show(Page.HISTORY));
                shortcut(quick, "keyboard", "键盘输入", () -> {
                    if (call.equals(s.voiceKey) && sharing == PhoneScreenService.active()) requestKeyboard();
                });
                if (sharing != null || CompanionTextClient.supported()) {
                    shortcut(quick, sharing == null ? "screen" : "stopShare",
                            sharing == null ? "看手机屏幕" : "停止共享", () -> {
                        if (sharing == PhoneScreenService.active() && call.equals(s.voiceKey)
                                && (sharing != null || current(epoch, t.key))) requestScreen();
                    });
                }
                shortcut(quick, "close", "关闭", this::back);
                LinearLayout other = row(content);
                shortcut(other, "work", "电脑任务与审批", () -> {
                    if (floating) openRoute("openCompanionTasks"); else show(Page.TASKS);
                });
                shortcut(other, "settings", "偏好与授权", () -> show(Page.SETTINGS));
                if (floating) {
                    shortcut(other, "personSwap", "更换角色", () -> show(Page.ROLES));
                    shortcut(other, "stopOverlay", "停止悬浮", host::close);
                } else {
                    if (!s.calling()) shortcut(other, "bubble", "开始语音", this::askVoice);
                    else shortcut(other, "record", captions() ? "隐藏字幕" : "显示字幕", () -> {
                        toggleCaptions();
                        show(Page.CHAT);
                    });
                    shortcut(other, "overlay", "悬浮外观", () -> show(Page.APPEARANCE));
                }
                if (floating && s.calling() && sharing == null && s.enabled("quickSessionSwitch")) {
                    // Keep selection reachable with a long press while the voice row owns the feet.
                    LinearLayout targets = row(content);
                    shortcut(targets, "folder", "工作区", () -> pick(Page.WORK));
                    shortcut(targets, "chat", "会话", () -> pick(Page.SESSIONS));
                }
                if (sharing != null) info(content, screenState(), 13, moss);
                break;
            }
            case APPEARANCE: {
                heading("悬浮外观");
                int preferred = V5Placement.size(c, tools != null, t.role);
                int automatic = V5OverlayLayout.avatarDp(tools != null, t.role,
                        c.getResources().getConfiguration().smallestScreenWidthDp, 0);
                TextView value = info(content, "角色大小  " + preferred + " dp", 15, INK);
                SeekBar size = new SeekBar(c);
                size.setMax((MAX_DP - MIN_DP) / STEP_DP);
                size.setProgress((preferred - MIN_DP) / STEP_DP);
                size.setContentDescription("角色大小，" + MIN_DP + " 到 " + MAX_DP + "，每档 " + STEP_DP + " dp");
                size.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
                    public void onStartTrackingTouch(SeekBar v) {}
                    public void onStopTrackingTouch(SeekBar v) {}
                    public void onProgressChanged(SeekBar v, int position, boolean user) {
                        if (!user) return;
                        int dp = MIN_DP + STEP_DP * position;
                        V5Placement.prefs(c).edit().putInt("v5-size", dp).apply();
                        value.setText("角色大小  " + dp + " dp");
                        s.publish();
                    }
                });
                content.addView(size,new LinearLayout.LayoutParams(-1,d(44)));
                LinearLayout actions = row(content);
                chip(actions, "重置 " + automatic, false, () -> {
                    V5Placement.prefs(c).edit().remove("v5-size").apply();
                    size.setProgress((automatic - MIN_DP) / STEP_DP);
                    value.setText("角色大小  " + automatic + " dp");
                    s.publish();
                });
                if (host instanceof V5Stage && ((V5Stage)host).preview != null)
                    chip(actions,"在其他应用上预览",true, () -> {
                        show(Page.CHAT);
                        ((V5Stage)host).preview.run();
                    });
                if (tools != null && host instanceof FloatingCompanion && !s.calling() && !s.busy()
                        && !s.waitingForReply() && PhoneScreenService.active() == null)
                    option(content, "临时贴边", false, () -> { peek = true; collapse(); });
                if (tools != null) toggleSetting("v5-snap", "拖动后自动贴边");
                toggleSetting("pinned", "收起时固定双入口");
                toggleSetting("quickSessionSwitch", "快捷切换");
                break;
            }
            case DRAGON_VOICE:
                if ("deepseek".equals(t.role)) fishSettings(t, epoch);
                else dragonSettings(t, epoch);
                break;
            case SETTINGS:
                heading("偏好与授权");
                DragonVoice.Profile voice = DragonVoice.forRole(c, t.role);
                String voiceLabel = "deepseek".equals(t.role) ? "大肥鱼声线 · " + (voice == null ? "Vivi" : voice.label())
                        : voice == null ? "伙伴声音" : "小龙女声线 · " + voice.label();
                option(content, voiceLabel, false, () -> show(Page.DRAGON_VOICE));
                screenOption();
                if (PhoneScreenService.active() != null) info(content, screenState(), 14, moss);
                else if (CompanionTextClient.supported()) info(content,
                        "未共享。授权最长 10 分钟。语音就绪且收音时在本机更新画面，需要时发一张。发送文字会附图，请避开密码和验证码。", 13, MUTED);
                if (tools != null) {
                    boolean boost = s.prefs.getBoolean(VoiceSpeaker.PREF, false);
                    option(content, "扬声器外放增强" + (boost ? "   已开启" : "   已关闭"), boost, () -> {
                        s.prefs.edit().putBoolean(VoiceSpeaker.PREF, !boost).apply();
                        show(Page.SETTINGS);
                    });
                    info(content, "下次通话生效。未连接耳机等外部设备时，优先用扬声器并放大轻声回复。", 13, MUTED);
                }
                if (tools != null || (s.enabled("overlayV2") && "gpt".equals(t.role)))
                    option(content, "悬浮外观", false, () -> show(Page.APPEARANCE));
                toggleSetting("pinned", "收起时固定双入口");
                toggleSetting("quickSessionSwitch", "快捷切换");
                if (!s.enabled("quickSessionSwitch")) {
                    option(content, "选择工作区", false, () -> pick(Page.WORK));
                    option(content, "选择会话", false, () -> pick(Page.SESSIONS));
                }
                option(content, "更换角色", false, () -> show(Page.ROLES));
                if (host instanceof FloatingCompanion && tools != null)
                    option(content, "全屏陪伴", false, () -> openRoute("openCompanionStage"));
                option(content, "对话记录", false, () -> show(Page.HISTORY));
                toggleSetting("voiceContextSync", "语音接续电脑会话");
                toggleSetting("scopedCharacterVault", "匹配角色记忆");
                if (s.hasRemote()) option(content, s.granted() ? "撤回当前工作区授权" : "授权当前工作区",
                        s.granted(), () -> {
                            if (!current(epoch, t.key)) return;
                            if (s.granted()) { s.consent(false); show(Page.SETTINGS); }
                            else show(Page.CONSENT);
                        });
                option(content, "清除本会话语音和文字记录", false, () -> {
                    if (page != Page.SETTINGS || !attached || !current(epoch, t.key)) return;
                    String block = s.historyClearBlock();
                    if (!block.isEmpty()) {
                        android.widget.Toast.makeText(c, block, android.widget.Toast.LENGTH_LONG).show();
                        return;
                    }
                    clearRequest = new ClearRequest();
                    show(Page.CLEAR_HISTORY);
                });
                option(content, "电脑配对与管理", false, () -> openApp(true));
                option(content, "刷新电脑连接", false, () -> { s.refresh(); show(Page.CHAT); });
                break;
            case CLEAR_HISTORY: {
                heading("清除本会话语音和文字记录？");
                ClearRequest request = clearRequest;
                info(content, loginDestination(t), 15, INK);
                info(content, "清除手机上本会话的全部语音文字和聊天记录，取消待上传的记录。已存的 Mac 文件和其他会话不受影响。清除后无法恢复。", 14, rust);
                chip(content, "取消", false, () -> { if (request == clearRequest && page == Page.CLEAR_HISTORY) back(); });
                chip(content, "确认清除", true, () -> {
                    if (!attached || page != Page.CLEAR_HISTORY || request == null || request != clearRequest) return;
                    clearRequest = null;
                    boolean started = request.lines.equals(request.history.lines())
                            && s.clearHistory(request.epoch, request.owner, request.history, cleared ->
                                android.widget.Toast.makeText(c.getApplicationContext(), cleared ? "本机记录已清除" :
                                    "清除未完成，本会话同步已暂停，请重试清除", android.widget.Toast.LENGTH_LONG).show());
                    show(Page.SETTINGS);
                    if (!started) android.widget.Toast.makeText(c, "状态已变化，未清除，请重新核对",
                            android.widget.Toast.LENGTH_LONG).show();
                });
                break;
            }
            case ROLES:
                heading("切换伙伴");
                if (s.calling()) info(content, "切换角色会结束当前通话", 14, rust);
                if (fullSheet()) {
                    panels.roles(t.role, id -> {
                        if (attached && page == Page.ROLES && current(epoch, t.key)) chooseRole(id);
                    });
                } else {
                    for (Role role : Role.values()) option(content, role.name + "  ·  " + role.focus,
                            t.role.equals(role.id), () -> chooseRole(role.id));
                }
                if (host instanceof FloatingCompanion)
                    option(content, "角色动作", false, PetOverlayService::openRoleStrip);
                else if (host instanceof V5Stage)
                    option(content, "随机动作", false, () -> { show(Page.CHAT); ((V5Stage)host).playAction(); });
                break;
            case CONFIRM_END: {
                heading("结束语音也会停止共享屏幕");
                String call = endingCall;
                PhoneScreenService screen = endingScreen;
                LinearLayout options = row(content);
                chip(options, "取消", false, this::back);
                chip(options, "结束语音", true, () -> {
                    if (attached && page == Page.CONFIRM_END) finishVoice(call, epoch, screen);
                });
                break;
            }
            case CONFIRM_ROLE: {
                heading("结束通话并切换伙伴？");
                String role = pendingRole, call = confirmVoice;
                info(content, "确认后将结束语音" + (PhoneScreenService.active() != null ? "并停止共享" : "")
                        + "，切换到" + Role.find(role).name + "。", 15, INK);
                chip(content, "结束并切换", true, () -> {
                    if (!current(epoch, t.key)) return;
                    if (!call.equals(s.voiceKey)) { show(Page.ROLES); return; }
                    s.hangup();
                    s.setRole(role);
                    show(Page.CHAT);
                });
                chip(content, "取消", false, this::back);
                break;
            }
            case ENGINE:
                heading("选择引擎");
                if (s.handshake != null) for (BackendInfo info : s.handshake.backends.values()) {
                    TextView view = option(content, info.name, info.id.equals(t.backend), () -> {
                        verifyRoute(t.workspace, info.id, info.id.equals(t.backend) ? t.account : "default");
                    });
                    view.setEnabled(s.backendReady(info.id));
                    if (!view.isEnabled()) view.setAlpha(.45f);
                }
                break;
            case ACCOUNT:
                heading("切换 Codex 账号");
                info(content, "将接续该账号上次使用的会话，或进入新会话。", 14, MUTED);
                if (s.accounts.isEmpty()) info(content, "尚未获得账号列表，请刷新电脑连接", 14, MUTED);
                s.accounts.forEach((id, title) -> option(content, title, t.account.equals(id), () -> {
                    verifyRoute(t.workspace, t.backend, id);
                }));
                break;
            case POLICY:
                heading("审批策略");
                BackendInfo be = s.handshake == null ? null : s.handshake.backends.get(t.backend);
                if (be == null || be.policies.isEmpty()) info(content, "此引擎未提供可选策略", 14, MUTED);
                else for (String mode : be.policies) option(content, mode, mode.equals(s.policy()),
                        () -> { s.setPolicy(mode); show(Page.TASKS); });
                break;
            case HISTORY:
                heading("对话记录");
                if (!s.memoryExcerpt().isEmpty())
                    option(content, "保存最近问答到角色记忆", false, () -> show(Page.SAVE_MEMORY));
                if (shown != null) {
                    info(content, "电脑 · " + t.title, 13, MUTED);
                    for (ChatMessage m : shown.messages) if (!m.text.isEmpty() && !"tool".equals(m.role))
                        info(content, ("user".equals(m.role) ? "我  " : "") + desktopText(m), 15, INK);
                }
                info(content, "最近的角色对话 · 在小家左上角「历史记录」查看和搜索全部记录", 13, MUTED);
                for (ConversationTimeline.Line line : s.history().lines())
                    info(content, (line.user ? "我  " : "") + line.text, 15, line.user ? moss : INK);
                chip(content, "回到最新", true, this::back);
                break;
            case LONG:
                heading(speaker + (selectedTruncated ? " · 片段（已截断）" : " · 消息全文"));
                info(content, selected, 16, INK).setTextIsSelectable(true);
                LinearLayout buttons = row(content);
                chip(buttons, selectedTruncated ? "复制片段" : "复制全文", false, () -> {
                    if (!current(epoch,t.key)) return;
                    android.content.ClipboardManager clipboard = c.getSystemService(android.content.ClipboardManager.class);
                    if (clipboard == null) return;
                    android.content.ClipData clip = android.content.ClipData.newPlainText("对话",selected);
                    android.os.PersistableBundle metadata = new android.os.PersistableBundle();
                    metadata.putBoolean("android.content.extra.IS_SENSITIVE",true);
                    clip.getDescription().setExtras(metadata);
                    clipboard.setPrimaryClip(clip);
                });
                chip(buttons, "回到最新", true, this::back);
                break;
            case MAC:
                heading("Mac 控制与审批");
                CompanionMac.get().render(s, content);
                if (t.host != null && s.handshake != null && s.handshake.supportsScreenshots) {
                    option(content, "撤销电脑记住的截屏许可", false, () -> {
                        if (current(epoch, t.key)) CompanionMac.get().revokeScreenshotPermission(s);
                    });
                    info(content, "系统录屏权限请在 Mac 的隐私与安全性设置中管理。", 13, MUTED);
                }
                break;
            case DETAILS:
                heading("执行详情");
                if (shown != null) {
                    info(content, shown.banner(), 14, MUTED);
                    for (ChatMessage m : shown.messages) {
                        if ("tool".equals(m.role)) info(content, SessionProgress.toolLabel(m.status, shown.status) +
                                " · " + m.title + "\n" + m.preview, 14, MUTED);
                        else if (!m.text.isEmpty()) info(content, desktopText(m), 15, INK);
                    }
                }
                break;
            case SESSION_DETAIL: case TASKS:
                boolean detail = page == Page.SESSION_DETAIL;
                boolean computer = !detail && fullSheet();
                heading(detail ? t.title : computer ? "电脑工作" : "任务与审批");
                if (computer) {
                    if (!s.sameIdentity()) {
                        info(content,"电脑或账号已变化，请重新连接。",15,MUTED);
                        chip(content,"刷新连接",true,s::refresh);
                        break;
                    }
                    computerRoutes(t);
                }
                if (!detail && t.host != null && s.handshake != null
                        && (s.handshake.supportsMacControl || s.handshake.supportsScreenshots))
                    option(content, CompanionMac.get().pending(t.host.id) > 0 ? "Mac 操作待审批" : "Mac 控制与审批",
                            false, () -> { show(Page.MAC); CompanionMac.get().refresh(s); });
                if (s.hasRemote()) {
                    info(content, detail ? t.host.label + " · " + workspaceLabel(t.workspace) + " · "
                            + RelayStore.backendDisplayName(t.backend) + " · " + s.accountName(t.account)
                            : computer ? RelayStore.backendDisplayName(t.backend) + " · " + s.accountName(t.account)
                            : s.label(t), 14, INK);
                    if (!s.calling() && (speech.playing() || TaskReplySpeech.hasReply(s))
                            && DragonVoice.forRole(c, t.role) != null) {
                        SessionSnapshot source = shown;
                        option(content, speech.playing() ? "停止播报" : Role.find(t.role).name + "朗读任务回复", speech.playing(), () -> {
                            if (speech.playing()) { speech.stop(); return; }
                            if (!attached || !current(epoch, t.key) || source != s.snapshot) return;
                            if (DragonVoice.canNarrate(c)) speech.replay();
                            else show(Page.DRAGON_VOICE);
                        });
                    }
                    Track current = s.tasks.get(t.key);
                    if (current != null && current.unknown) info(content, "提交结果待确认，请同步后再派发。", 14, rust);
                    if (shown != null) {
                        info(content, shown.banner(), 14, MUTED);
                        if (computer && !shown.pending.isEmpty())
                            info(content,"待审批  " + shown.pending.size(),18,INK);
                        for (PendingApproval p : shown.pending) approval(p, null);
                        LinearLayout actions = row(content);
                        chip(actions, "同步", false, s::sync);
                        chip(actions, computer ? "任务记录" : "详情", false, () -> show(Page.DETAILS));
                        if (shown.isActive()) {
                            SessionSnapshot displayedTask = shown;
                            chip(actions, "中断", false, () -> {
                                if (!s.currentSelection(epoch, t.key) || s.snapshot != displayedTask) {
                                    s.notice("任务已变化，请重新核对");
                                    return;
                                }
                                s.interrupt();
                            }).setTextColor(rust);
                        }
                    }
                    if (!s.supportsTargetChecks()) info(content, "电脑未提供目标校验，仅支持查看会话和普通聊天。",14,rust);
                    else if (!s.blocked()) chip(content, "输入电脑任务", true, () -> show(Page.TASK_INPUT));
                    else if (shown == null) chip(content, "重新同步", true, s::sync);
                    if (detail) {
                        chip(content, "任务与审批", false, () -> show(Page.TASKS));
                        if (shown == null) info(content, "首次派发任务时创建会话", 14, MUTED);
                        else for (ChatMessage m : shown.messages)
                            if (!m.text.isEmpty() && ("user".equals(m.role) || "assistant".equals(m.role)))
                                info(content, ("user".equals(m.role) ? "我  " : "电脑  ") + desktopText(m), 15, INK);
                        break;
                    }
                } else if (!computer) option(content, "连接电脑", false, () -> openApp(true));
                for (Track task : new ArrayList<>(s.tasks.values())) if (!t.key.equals(task.owner.key)) {
                    option(content, s.label(task.owner) + "\n" + (task.unknown ? "待确认" :
                            task.data == null ? "等待同步" : task.data.safeSummary()), false, () -> {
                        s.browse(); s.visit(task); show(Page.CHAT);
                    });
                    if (task.data != null) for (PendingApproval p : task.data.pending) approval(p, task);
                }
                if (t.host != null) {
                    option(content, "引擎 · " + RelayStore.backendDisplayName(t.backend), false, () -> pick(Page.ENGINE));
                    if ("codex".equals(t.backend) && s.handshake != null && s.handshake.supportsAgentAccounts)
                        option(content, "引擎账号 · " + s.accountName(t.account), false, () -> pick(Page.ACCOUNT));
                    option(content, "审批策略 · " + (s.policy().isEmpty() ? "沿用默认" : s.policy()), false, () -> show(Page.POLICY));
                }
                option(content, "任务听写", false, () -> {
                    s.browse();
                    c.startActivity(new Intent(c, VoiceInputActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                });
                if (host instanceof FloatingCompanion)
                    option(content, "完整任务控制台", false, () -> { s.browse(); host.console(); });
                break;
            default: break;
        }
    }

    private void computerRoutes(Target t) {
        LinearLayout group = panels.group();
        RelayStore.HostProfile paired = t.host == null ? s.store.activeHost() : t.host;
        boolean ready = t.host != null && s.handshake != null && !s.stale;
        panels.route(group,"monitor",paired == null ? "连接电脑" : paired.label,
                ready ? "已连接" : paired == null ? "去配对" : "管理连接", () -> openApp(true));
        if (ready) {
            panels.route(group,"folder","工作区",workspaceLabel(t.workspace),() -> pick(Page.WORK));
            panels.route(group,"chat","会话",t.workspace.isEmpty() ? "先选工作区" : t.title,() -> pick(Page.SESSIONS));
        } else if (paired == null) {
            info(content,"配对后可在这里选择工作区、切换会话和处理审批。",14,MUTED);
        } else {
            info(content,s.status.isEmpty() ? "请刷新电脑连接" : s.status,14,MUTED);
            chip(content,"刷新电脑连接",true,s::refresh);
        }
    }

    private void approval(PendingApproval p, Track other) {
        long epoch = s.selectionEpoch();
        String active = s.target.key;
        Target owner = other == null ? s.target : other.owner;
        SessionSnapshot original = other == null ? s.snapshot : other.data;
        String policy = original == null || original.policy.trim().isEmpty() ? "电脑未提供" : original.policy;
        LinearLayout box = fullSheet() ? panels.group() : content;
        TextView name = info(box,p.title,16,INK);
        name.setCompoundDrawables(RiceUi.icon(c,"file",21,moss),null,null,null);
        name.setCompoundDrawablePadding(d(8));
        if (!p.detail.isEmpty()) info(box,p.detail,14,INK);
        info(box,"审批策略 · " + policy,14,rust);
        if (p.hasQuestions) {
            Map<String,String> fields = new LinkedHashMap<>();
            for (ApprovalQuestion q : p.questions) {
                info(content, q.prompt, 14, INK);
                String key = owner.key + "." + p.id + "." + q.id;
                fields.put(q.id, answers.getOrDefault(key, ""));
                EditText editor = editor(fields.get(q.id), "输入回答", value -> {
                    fields.put(q.id, value); answers.put(key, value);
                });
                editor.setFocusable(false);
                editor.setOnClickListener(v -> focus(editor));
                for (String value : q.options) option(content, value, false, () -> editor.setText(value));
            }
            chip(content, "提交回答", true, () -> {
                if (fields.values().stream().anyMatch(value -> value.trim().isEmpty())) return;
                if (!current(epoch, active)) return;
                if (other == null && owner.key.equals(s.target.key)) s.answer(p.id, "", fields);
                else if (other != null) s.answerOther(other, p.id, "", fields);
                show(Page.CHAT);
            });
        } else {
            boolean pair = fullSheet() && p.decisions.size() == 2 && p.decisions.contains("accept")
                    && p.decisions.contains("decline") && c.getResources().getConfiguration().fontScale <= 1.4f;
            LinearLayout buttons = pair ? row(box) : box;
            for (String decision : pair ? Arrays.asList("decline","accept") : p.decisions) {
                Runnable choose = () -> {
                if (!current(epoch, active)) return;
                if (other == null && owner.key.equals(s.target.key)) s.answer(p.id, decision, null);
                else if (other != null) s.answerOther(other, p.id, decision, null);
                show(Page.CHAT);
                };
                boolean allow = "accept".equals(decision);
                String label = allow ? "允许" : "decline".equals(decision) ? "拒绝"
                        : "cancel".equals(decision) ? "取消" : decision;
                if (pair) {
                    TextView action = chip(buttons, label, allow, choose);
                    LinearLayout.LayoutParams params = (LinearLayout.LayoutParams)action.getLayoutParams();
                    params.width = 0;
                    params.weight = 1;
                } else option(box,label,false,choose);
            }
        }
    }

    private void openRoute(String extra) {
        show(Page.CHAT);
        c.startActivity(new Intent(c, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK |
                Intent.FLAG_ACTIVITY_REORDER_TO_FRONT | Intent.FLAG_ACTIVITY_SINGLE_TOP).putExtra(extra, true));
    }
    private void openApp(boolean pair) {
        collapse();
        c.startActivity(new Intent(c, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK |
                Intent.FLAG_ACTIVITY_REORDER_TO_FRONT | Intent.FLAG_ACTIVITY_SINGLE_TOP).putExtra("openRemoteSettings", pair));
    }
    private void authorize(boolean granted) {
        if (page != Page.CONSENT) return;
        boolean share = screenAfterConsent;
        if (share && (s.calling() || !canStartScreen() || PhoneScreenService.active() != null)) return;
        s.consent(granted);
        show(Page.CHAT);
        if (share && !s.needsConsent()) PhoneScreenActivity.launch(c, s);
    }
    private void fishSettings(Target t, long epoch) {
        heading("大肥鱼声线");
        DragonVoice.Profile selected = DragonVoice.forRole(c, t.role);
        info(content, "当前声线 · " + (selected == null ? "Vivi" : selected.label()), 16, INK);
        if (!BuildConfig.PERSONAL_VOICE) {
            info(content, "大肥鱼使用豆包默认通话音色。", 14, MUTED);
            return;
        }
        if (s.calling() || s.connecting) {
            info(content, "结束通话后可试听和更换音色。", 14, MUTED);
            return;
        }
        boolean paired = PersonalVoice.paired(c, t.scope);
        if (selected == null) {
            info(content, "可绑定个人豆包项目中已有的 3.0 音色。只对大肥鱼生效，小龙女的声线保持不变。", 14, MUTED);
        } else if (paired) {
            info(content, "通话和看屏共用此音色。请保持 Mac 个人语音中继在线，联网试听会使用个人豆包项目额度。", 13, MUTED);
            if (speech.playing()) chip(row(content), "停止试听", true, speech::stop);
            else chip(row(content), "联网试听", true, () -> {
                if (current(epoch, t.key) && selected.matches(DragonVoice.forRole(c, t.role))) speech.audition();
            });
        } else {
            info(content, "已保存音色。请连接 Mac 并完成个人语音配对。", 14, MUTED);
            option(content, "连接个人语音", false, () -> pairPersonal(t, epoch));
        }
        option(content, selected == null ? "绑定专属音色 ID" : "更换专属音色 ID", false,
                () -> customSpeaker(t, epoch, selected));
        if (selected != null) {
            option(content, "恢复 Vivi", false, () -> {
                if (!current(epoch, t.key) || s.calling() || s.connecting) return;
                DragonVoice.bindFish(c, t.scope, null);
                show(Page.DRAGON_VOICE);
                s.publish();
            });
            info(content, "恢复后会清除大肥鱼在本次登录下的音色 ID 和播报授权，保留 Mac 配对。", 13, MUTED);
            if (paired) {
                option(content, "重新配对 Mac", false, () -> pairPersonal(t, epoch));
                narrationSettings(t, epoch, true);
            }
        }
    }

    private void narrationSettings(Target t, long epoch, boolean personal) {
        boolean allowed = DragonVoice.canNarrate(c);
        info(content, "开启后可朗读已完成的工作区任务回复。每条最多发送 180 字到" +
                (personal ? "个人 Mac 和豆包" : "豆包") + "。播报不开麦，点伙伴即可停止。", 13, MUTED);
        option(content, "允许联网播报任务回复" + (allowed ? "  ·  已开启" : "  ·  已关闭"), allowed, () -> {
            if (!current(epoch, t.key)) return;
            if (!allowed && !s.signedIn()) {
                Toast.makeText(c, "请先登录再开启联网播报", Toast.LENGTH_SHORT).show();
                return;
            }
            if (!allowed && personal && !PersonalVoice.paired(c, t.scope)) {
                pairPersonal(t, epoch);
                return;
            }
            DragonVoice.allowNarration(c, t.role, t.scope, !allowed);
            show(Page.DRAGON_VOICE);
            s.publish();
        });
        if (allowed) {
            boolean automatic = s.store.voiceSpeakReply();
            option(content, "自动播报新回复" + (automatic ? "  ·  已开启" : "  ·  已关闭"), automatic, () -> {
                if (!current(epoch, t.key) || !DragonVoice.canNarrate(c)) return;
                s.store.setVoiceSpeakReply(!automatic);
                if (automatic) VoiceSessionController.stopDragonNarration();
                show(Page.DRAGON_VOICE);
                s.publish();
            });
            info(content, "自动播报与「任务听写」共用开关。关闭时，可在任务页手动点读。", 13, MUTED);
        }
    }

    private void dragonSettings(Target t, long epoch) {
        heading("小龙女声线");
        if (!"gpt".equals(t.role)) {
            info(content, "声线跟随角色。切换到小龙女后可试听和设置。", 14, MUTED);
            option(content, "切换到小龙女", false, () -> chooseRole("gpt"));
            return;
        }
        DragonVoice.Profile selected = DragonVoice.forRole(c, t.role);
        boolean personal = PersonalVoice.isPersonal(selected.voice);
        boolean paired = PersonalVoice.paired(c, t.scope);
        info(content, "当前声线 · " + selected.label(), 16, INK);
        if (personal) {
            info(content, "普通与工作区对话 · 全双工 3.0  /  任务播报 · TTS 3.0", 13, INK);
            info(content, paired ? "已配对 · " + PersonalVoice.host(c) + "  请保持 Mac 语音服务在线。"
                    : "请用 USB 连接运行个人语音服务的 Mac，获取配对码后再配对。可先离线试听。", 13, MUTED);
        }
        if (s.calling() || s.connecting) {
            info(content, "结束通话后可试听和更换音色。", 14, MUTED);
        } else {
            LinearLayout actions = row(content);
            if (speech.playing()) chip(actions, "停止试听", true, speech::stop);
            else {
                if (BuildConfig.PERSONAL_VOICE) chip(actions, "元气试听", true, speech::yuanqi);
                chip(actions, "动画原声", false, speech::original);
                if (!personal || paired) chip(actions, personal ? "联网试听" : "豆包试听", !personal, speech::audition);
            }
            if (BuildConfig.PERSONAL_VOICE && !personal) {
                option(content, PersonalVoice.LABEL + " · 个人语音", false, () -> {
                    if (!current(epoch, t.key) || s.calling() || s.connecting) return;
                    DragonVoice.choose(c, new DragonVoice.Profile(PersonalVoice.SPEAKER, true), t.scope);
                    show(Page.DRAGON_VOICE);
                });
            } else if (personal) {
                option(content, paired ? "重新配对" : "配对个人语音", false, () -> pairPersonal(t, epoch));
                if (paired) info(content, "小龙女和大肥鱼共用配对。解除或重新配对会关闭两位伙伴的个人语音任务播报授权。", 13, MUTED);
                if (paired) option(content, "解除本机配对", false, () -> {
                    if (!current(epoch, t.key) || s.calling() || s.connecting) return;
                    DragonVoice.revokePersonalNarration(c);
                    PersonalVoice.forget(c);
                    show(Page.DRAGON_VOICE);
                    s.publish();
                });
            }
        }
        narrationSettings(t, epoch, personal);
        int level = DragonLive.level(c);
        String[] levels = {"关闭", "仅互动", "低频"};
        info(content, "陪伴与桌宠 · 动作声音", 15, INK);
        LinearLayout frequency = row(content);
        for (int i = levels.length - 1; i >= 0; i--) {
            int next = i;
            TextView button = chip(frequency, levels[i], level == i, () -> {
                if (!current(epoch, t.key) || next == DragonLive.level(c)) return;
                V5Placement.prefs(c).edit().putInt(DragonCuePolicy.KEY, next).apply();
                show(Page.DRAGON_VOICE);
                s.publish();
            });
            button.setSelected(level == i);
        }
        info(content, level == DragonCuePolicy.OFF ? "陪伴和桌宠只做动作。动作体验页可单独试听。" :
                level == DragonCuePolicy.TOUCH_ONLY ? "轻点、拖动或点播时偶尔回应。通话和专注时静音。" :
                "互动和文字回复时偶尔回应。空闲至少 90 秒才会轻哼，夜间不主动出声。通话和专注时静音。", 13, MUTED);
        if (!s.calling() && !s.connecting) {
            info(content, "其他声线 · Keepwork 网关", 14, INK);
            for (String id : new LinkedHashSet<>(Arrays.asList(DragonVoice.MENGYA, DragonVoice.PEACH,
                    BuildConfig.REALTIME_DEFAULT_VOICE))) {
                DragonVoice.Profile preset = new DragonVoice.Profile(id, false);
                option(content, preset.label(), preset.matches(selected), () -> {
                    if (!current(epoch, t.key) || s.calling() || s.connecting) return;
                    DragonVoice.choose(c, preset, t.scope);
                    show(Page.DRAGON_VOICE);
                });
            }
            boolean custom = !personal && DragonVoice.validSpeaker(selected.voice);
            option(content, custom ? selected.label() + " · 更换" : "使用专属音色 ID", custom,
                    () -> customSpeaker(t, epoch, custom ? selected : null));
        }
    }

    private void pairPersonal(Target t, long epoch) {
        if (!(c instanceof Activity)) {
            Toast.makeText(c, "请到「小家 → 个人设置 → 伙伴声音」配对", Toast.LENGTH_SHORT).show();
            return;
        }
        if (speakerDialog != null || !current(epoch, t.key) || s.calling() || s.connecting) return;
        speech.stop();
        LinearLayout form = col();
        form.setPadding(d(20), d(6), d(20), 0);
        form.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS);
        EditText ip = new EditText(c);
        ip.setSingleLine();
        ip.setHint("Mac 地址");
        ip.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        ip.setText(PersonalVoice.host(c));
        ip.setSaveEnabled(false);
        form.addView(ip);
        EditText code = new EditText(c);
        code.setSingleLine();
        code.setInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_VARIATION_PASSWORD);
        code.setFilters(new android.text.InputFilter[]{new android.text.InputFilter.LengthFilter(8)});
        code.setHint("8 位配对码");
        code.setSaveEnabled(false);
        form.addView(code);
        android.app.AlertDialog dialog = new android.app.AlertDialog.Builder(c)
                .setTitle("配对个人语音")
                .setMessage("输入 Mac 生成的 10 分钟内有效的一次性码。本机各账号只保留一份配对，小龙女和大肥鱼共用。配对成功会替换原配对并清除两位伙伴的个人任务播报授权。通话语音、对话上下文和工具结果经此 Mac 发给个人豆包项目，可能计费。")
                .setView(form).setNegativeButton("取消", null).setPositiveButton("配对", null).create();
        speakerDialog = dialog;
        dialog.setOnDismissListener(ignored -> { code.setText(""); speakerDialog = null; });
        dialog.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
        dialog.show();
        code.requestFocus();
        dialog.getButton(android.app.AlertDialog.BUTTON_POSITIVE).setOnClickListener(view -> {
            String address = ip.getText().toString().trim(), digits = code.getText().toString();
            if (!PersonalVoice.validHost(address)) { ip.setError("请使用 " + PersonalVoice.DEFAULT_HOST + " 或已配置的本机转发"); return; }
            if (!digits.matches("[0-9]{8}")) { code.setError("请输入 8 位配对码"); return; }
            if (!attached || page != Page.DRAGON_VOICE || !current(epoch, t.key) || s.calling() || s.connecting) {
                dialog.dismiss();
                return;
            }
            String owner = s.signedIn() ? t.scope : "";
            view.setEnabled(false);
            code.setEnabled(false);
            ip.setEnabled(false);
            Context app = c.getApplicationContext();
            s.net.execute(() -> {
                String secret, error;
                try {
                    secret = PersonalVoice.redeem(app, address, digits);
                    error = "配对码无效或已过期，请重新获取";
                } catch (java.io.IOException unavailable) {
                    secret = "";
                    error = "请检查同一 Wi-Fi 和 Mac 语音服务";
                }
                String token = secret, problem = error;
                s.main.post(() -> {
                    if (!dialog.isShowing() || !attached || page != Page.DRAGON_VOICE || !current(epoch, t.key)
                            || s.calling() || s.connecting || !owner.equals(CompanionSession.VoiceLogin.read(app).authenticatedScope())) {
                        dialog.dismiss();
                        return;
                    }
                    try {
                        if (!token.isEmpty()) {
                            PersonalVoice.remember(app, address, token, owner);
                            DragonVoice.revokePersonalNarration(c);
                            if ("gpt".equals(t.role))
                                DragonVoice.choose(c, new DragonVoice.Profile(PersonalVoice.SPEAKER, true), t.scope);
                            dialog.dismiss();
                            show(Page.DRAGON_VOICE);
                            s.publish();
                            return;
                        }
                    } catch (java.io.IOException unavailable) { code.setError("无法保存配对，请重新获取配对码"); }
                    view.setEnabled(true);
                    ip.setEnabled(true);
                    code.setEnabled(true);
                    code.setText("");
                    if (token.isEmpty()) code.setError(problem);
                });
            });
        });
    }

    private void customSpeaker(Target t, long epoch, DragonVoice.Profile selected) {
        if (!(c instanceof Activity)) {
            Toast.makeText(c, "请到「小家 → 个人设置 → 伙伴声音」填写专属音色", Toast.LENGTH_SHORT).show();
            return;
        }
        if (speakerDialog != null || !current(epoch, t.key) || s.calling() || s.connecting) return;
        speech.stop();
        LinearLayout form = col();
        form.setPadding(d(20), d(6), d(20), 0);
        boolean fish = "deepseek".equals(t.role);
        if (fish && !BuildConfig.PERSONAL_VOICE) return;
        EditText id = new EditText(c);
        id.setSingleLine();
        id.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        id.setSaveEnabled(false);
        id.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS);
        id.setHint("S_…  请勿填写密钥");
        if (fish) {
            id.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
            id.setImeOptions(android.view.inputmethod.EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING);
        } else if (selected != null) id.setText(selected.voice);
        form.addView(id);
        CheckBox version3 = new CheckBox(c);
        version3.setText("豆包 TTS 3.0 设计或复刻音色");
        version3.setChecked(selected == null || selected.clone3);
        if (!fish) form.addView(version3);
        android.app.AlertDialog dialog = new android.app.AlertDialog.Builder(c)
                .setTitle(fish ? "大肥鱼专属音色" : "小龙女专属音色")
                .setMessage(fish ? "填写与小龙女同一豆包项目下的另一个 S_ 音色 ID，须支持全双工和 TTS 3.0。仅在本机保存，使用时经配对的 Mac 调用个人豆包项目，可能计费。"
                        : "仅填写当前语音网关已开通的音色 ID。使用 2.0 复刻音色时取消勾选。此处只绑定音色，不上传录音。")
                .setView(form).setNegativeButton("取消", null).setPositiveButton("使用", null).create();
        speakerDialog = dialog;
        dialog.setOnDismissListener(ignored -> { id.setText(""); speakerDialog = null; });
        dialog.getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_SECURE);
        dialog.show();
        dialog.getButton(android.app.AlertDialog.BUTTON_POSITIVE).setOnClickListener(view -> {
            String value = id.getText().toString().trim();
            if (!DragonVoice.validSpeaker(value)) { id.setError("请填写以 S_ 开头的豆包专属音色 ID"); return; }
            if (!attached || page != Page.DRAGON_VOICE || !current(epoch, t.key) || s.calling() || s.connecting) {
                dialog.dismiss();
                return;
            }
            if (!s.signedIn()) { id.setError("请先登录再绑定音色"); return; }
            if (fish) {
                if (!PersonalVoice.validFishSpeaker(value)) { id.setError("请使用区别于元气小龙女的音色 ID"); return; }
                DragonVoice.bindFish(c, t.scope, value);
            } else {
                DragonVoice.choose(c, new DragonVoice.Profile(value, version3.isChecked()), t.scope);
            }
            dialog.dismiss();
            show(Page.DRAGON_VOICE);
            s.publish();
        });
    }

    private void toggleSetting(String key, String title) {
        option(content, title + (s.enabled(key) ? "   已开启" : "   已关闭"), s.enabled(key), () -> {
            boolean enable = !s.enabled(key);
            boolean voiceContext = key.equals("voiceContextSync") || key.equals("scopedCharacterVault");
            if (voiceContext) {
                s.invalidateVoiceContext();
                if (s.calling() || s.waitingForReply()) s.hangup();
            }
            s.prefs.edit().putBoolean(key, enable).apply();
            if (voiceContext) s.prepareHandoff();
            if (key.equals("scopedCharacterVault") && enable) s.refresh();
            show(page);
            s.publish();
        });
    }

    // Collapsing and reopening search reuses the same EditText.
    private int keyboardRequest;

    private void focus(EditText editor) {
        editing = true;
        host.layout(true);
        editor.setFocusableInTouchMode(true);
        editor.requestFocus();
        if (host instanceof FloatingCompanion && tools != null && editor == input
                && (editorBar() || (picker() && search))) {
            int request = ++keyboardRequest;
            editor.postDelayed(() -> showFloatingKeyboard(editor, request, 6), 100);
            return;
        }
        editor.postDelayed(() -> {
            InputMethodManager ime = c.getSystemService(InputMethodManager.class);
            if (editor.isAttachedToWindow() && ime != null) ime.showSoftInput(editor, InputMethodManager.SHOW_IMPLICIT);
        }, 100);
    }

    // Making an overlay window focusable is asynchronous. Retry only until
    // Android accepts the request, never after a dismissal or editor change.
    private void showFloatingKeyboard(EditText editor, int request, int retries) {
        if (request != keyboardRequest || !attached || !editing || editor != input || !editor.isAttachedToWindow()
                || !(editorBar() || (picker() && search))) return;
        InputMethodManager ime = c.getSystemService(InputMethodManager.class);
        if (ime == null) return;
        if (editor.hasWindowFocus() && editor.hasFocus()
                && ime.showSoftInput(editor, InputMethodManager.SHOW_IMPLICIT)) return;
        if (retries > 0) editor.postDelayed(() -> showFloatingKeyboard(editor, request, retries - 1), 80);
    }

    private TextView fixed(LinearLayout parent, String label, String description, Runnable action, boolean stretch) {
        TextView v = text(c, label, 14, GREEN, true);
        v.setGravity(Gravity.CENTER);
        v.setSingleLine(true);
        v.setEllipsize(TextUtils.TruncateAt.END);
        v.setContentDescription(description);
        buttonRole(v, action);
        parent.addView(v, new LinearLayout.LayoutParams(stretch ? 0 : d(44),d(44),stretch ? 1 : 0));
        return v;
    }

    /** Keep the first visible row anchored across coalesced refreshes. Positions are per picker. */
    private final class PickerViewport extends ScrollView {
        ScrollMark position() {
            remember();
            ScrollMark mark = new ScrollMark();
            mark.anchor = anchor;
            mark.offset = offset;
            mark.fallback = fallback;
            return mark;
        }

        private Object anchor;
        private int offset, fallback;
        private boolean pending;
        PickerViewport() { super(c); }

        void remember() {
            if (pending) return;
            fallback = getScrollY();
            offset = fallback % rowHeight();
            View first = list.getChildAt(fallback / rowHeight());
            anchor = first == null ? null : first.getTag();
        }

        void reposition() {
            if (restoreScroll != null) {
                anchor = restoreScroll.anchor;
                offset = restoreScroll.offset;
                fallback = restoreScroll.fallback;
                restoreScroll = null;
                locate = false;
            } else if (locate) {
                locate = list.getChildCount() == 0;
                anchor = null;
                fallback = 0;
                offset = -rowHeight();
                for (int i = 0; i < list.getChildCount(); i++) {
                    View row = list.getChildAt(i);
                    if (row.isSelected()) {
                        anchor = row.getTag();
                        locate = false;
                        break;
                    }
                }
            }
            pending = true;
        }

        @Override protected void onLayout(boolean changed, int l, int t, int r, int b) {
            super.onLayout(changed, l, t, r, b);
            if (!pending || viewport != this || list.getHeight() == 0 || getHeight() == 0) return;
            pending = false;
            int y = fallback;
            if (anchor != null) {
                for (int i = 0; i < list.getChildCount(); i++) {
                    if (anchor.equals(list.getChildAt(i).getTag())) {
                        y = i * rowHeight() + offset;
                        break;
                    }
                }
            }
            scrollTo(0, Math.max(0, y));
        }
    }

    private void buildPicker() {
        content.setPadding(0,0,0,0);
        content.setMinimumWidth(0);
        boolean work = page == Page.WORK;
        LinearLayout header = row(content);
        pickerTitle = fixed(header, work ? "工作区" : "会话", work ? "工作区" : "会话，点按切换已加载范围", () -> {
            if (!work) { all = !all; beforeSearch = null; locate = true; renderChoices(); }
        }, true);
        pickerSearch = fixed(header, search ? "收" : "搜", search ? "关闭搜索" : "搜索", () -> {
            search = !search;
            pickerSearch.setText(search ? "收" : "搜");
            pickerSearch.setContentDescription(search ? "关闭搜索" : "搜索");
            pickerHeight = 0;
            input.setVisibility(search ? View.VISIBLE : View.GONE);
            if (search) focus(input);
            else {
                input.setText("");
                input.clearFocus();
                editing = false;
                InputMethodManager ime = c.getSystemService(InputMethodManager.class);
                if (ime != null) ime.hideSoftInputFromWindow(popup.getWindowToken(),0);
                host.layout(false);
            }
        }, false);
        fixed(header, "×", "关闭", this::back, false);
        pickerContext = text(c, "", 12, moss, false);
        pickerContext.setPadding(d(6),0,d(6),0);
        pickerContext.setMaxLines(2);
        pickerContext.setGravity(Gravity.CENTER_VERTICAL);
        pickerContext.setEllipsize(TextUtils.TruncateAt.END);
        content.addView(pickerContext, new LinearLayout.LayoutParams(-1,rowHeight()));
        input = editor(query, work ? "搜索工作区" : "仅搜索已加载的会话", value -> {
            // setSingleLine can trigger TextWatcher before the list is attached.
            if (viewport == null) return;
            if (query.isEmpty() && !value.isEmpty()) beforeSearch = viewport.position();
            if (value.isEmpty()) {
                restoreScroll = beforeSearch;
                beforeSearch = null;
            }
            query = value;
            locate = true;
            renderChoices();
        });
        input.setSingleLine();
        input.setMinHeight(0);
        input.setLayoutParams(new LinearLayout.LayoutParams(-1,d(44)));
        input.setVisibility(search ? View.VISIBLE : View.GONE);
        if (list.getParent() != null) ((ViewGroup)list.getParent()).removeView(list);
        viewport = new PickerViewport();
        viewport.setScrollbarFadingEnabled(false);
        viewport.setVerticalScrollBarEnabled(true);
        viewport.addView(list,new ScrollView.LayoutParams(-1,-2));
        content.addView(viewport,new LinearLayout.LayoutParams(-1,4 * rowHeight()));
        LinearLayout foot = row(content);
        if (work) fixed(foot,"管理电脑","管理电脑", () -> openApp(true),true);
        else fixed(foot,"＋ 新会话","新建会话", this::createSession,true);
        renderChoices();
    }

    private TextView choice(String label, String caption, boolean selected, Runnable action) {
        if (selected) {
            label = "当前 · " + label;
            caption = "当前，" + caption;
        }
        if (tools == null) return option(list, caption, selected, action);
        TextView v = option(list, label, selected, action);
        v.setContentDescription(caption);
        v.setTooltipText(caption);
        v.setSingleLine();
        v.setEllipsize(TextUtils.TruncateAt.END);
        v.setPadding(d(8),0,d(6),0);
        v.setMinHeight(0);
        v.setLayoutParams(new LinearLayout.LayoutParams(-1,rowHeight()));
        v.setSelected(selected);
        return v;
    }

    // Session IDs stay searchable. Render only an order-independent tag for duplicate titles.
    private static Map<String, String> sessionTags(Collection<SessionSummary> rows, String ws, boolean all) {
        Map<String, Set<String>> groups = new HashMap<>();
        for (SessionSummary row : rows) {
            if (all || row.workspaceId.equals(ws))
                groups.computeIfAbsent(row.title, k -> new HashSet<>()).add(row.id);
        }
        return duplicateTags(groups);
    }

    private static Map<String, String> duplicateTags(Map<String, Set<String>> groups) {
        Map<String, String> tags = new HashMap<>();
        for (Set<String> ids : groups.values()) {
            if (ids.size() < 2) continue;
            try {
                for (String id : ids)
                    tags.put(id, RelayClient.sha256Hex(id.getBytes(java.nio.charset.StandardCharsets.UTF_8)).toUpperCase(Locale.ROOT));
            } catch (java.security.cert.CertificateException unavailable) {
                throw new AssertionError(unavailable);
            }
            Set<String> pending = new HashSet<>(ids);
            for (int width = 4; !pending.isEmpty(); width += 2) {
                Set<String> seen = new HashSet<>(), collisions = new HashSet<>();
                for (String id : pending) {
                    String prefix = tags.get(id).substring(0, width);
                    if (!seen.add(prefix)) collisions.add(prefix);
                }
                for (Iterator<String> it = pending.iterator(); it.hasNext();) {
                    String id = it.next(), prefix = tags.get(id).substring(0, width);
                    if (width < 62 && collisions.contains(prefix)) continue;
                    tags.put(id, prefix);
                    it.remove();
                }
            }
        }
        return tags;
    }

    private void renderChoices() {
        String ws = pickerWorkspace();
        if (tools != null) {
            String key = page + ":" + ws + ":" + all + ":" + query;
            if (key.equals(rowKey) && lastCatalog == s.catalog && lastHandshake == s.handshake) return;
            rowKey = key;
            lastCatalog = s.catalog;
            lastHandshake = s.handshake;
            String current = workspaceLabel(s.target.workspace) + " · " + s.target.title;
            String browsing = page == Page.WORK ? "选择工作区" : all ? "浏览全部已加载" : "正在浏览" + workspaceLabel(ws);
            pickerContext.setText(browsing + "\n当前仍是" + current);
            pickerContext.setTooltipText(pickerContext.getText());
            if (page == Page.SESSIONS) {
                int count = 0;
                for (SessionSummary item : s.catalog) if (all || ws.equals(item.workspaceId)) count++;
                String scope = all ? "全部" : "本区";
                pickerTitle.setText(scope + count + "⌄");
                pickerTitle.setContentDescription(scope + "已加载 " + count + " 条，点按切换范围，仅搜索已加载的会话");
            }
        }
        if (viewport != null) viewport.remember();
        boolean safeRows = testTarget();
        list.removeAllViews();
        Target t = s.target;
        int duplicateIndex = 0;
        if (page == Page.WORK) {
            Handshake peer = s.handshake;
            List<WorkspaceItem> workspaces = peer == null ? Collections.emptyList() : peer.workspaces;
            Map<String, String> tags = workspaceTags(workspaces);
            for (WorkspaceItem w : workspaces) {
                String label = workspaceLabel(w, tags);
                String caption = tags.containsKey(w.id) ? label + " · " + w.id : label;
                if (!caption.toLowerCase(Locale.ROOT).contains(query.toLowerCase(Locale.ROOT))) continue;
                if (safeRows && s.catalog.stream().noneMatch(item -> item.workspaceId.equals(w.id)
                        && evidenceSessions.contains(item.id))) safeRows = false;
                TextView option = choice(label + (w.exists ? "" : " · 已失效"), label + (w.exists ? "" : " · 目录已失效"), t.workspace.equals(w.id), () -> {
                    if (!attached || page != Page.WORK || peer != s.handshake || !t.key.equals(s.target.key)) return;
                    browseWorkspace(w.id);
                });
                option.setTag(w.id);
                if (!w.exists) { option.setEnabled(false); option.setAlpha(.5f); }
            }
        } else {
            if (tools == null) info(list, all ? "全部已加载 · 最近 " + s.catalog.size() + " 条" : workspaceLabel(ws), 13, MUTED);
            Collection<SessionSummary> rows = pickerRows.update(s.catalog);
            Map<String, String> tags = sessionTags(rows, ws, all);
            String needle = query.toLowerCase(Locale.ROOT);
            for (SessionSummary item : rows) {
                if (!all && !item.workspaceId.equals(ws)) continue;
                boolean otherRole = !item.roleId.isEmpty() && !item.roleId.equals(t.role);
                boolean nativeAccount = item.isNative() && !"default".equals(item.accountId);
                String tag = tags.get(item.id);
                String label = tag == null ? item.title : tag + " · " + item.title;
                String context = (item.isNative() && !s.supportsTargetChecks() ? " · 电脑未提供目标校验" : "") + "\n" + (item.workspaceId.isEmpty() ? "目录待核对" : item.workspaceName)
                        + " · " + item.backend + " · ";
                String suffix = (item.unavailable ? " · 暂不可用" : "")
                        + (otherRole ? " · 需切换角色 " + item.roleId : "")
                        + (nativeAccount ? " · 原生线程仅支持默认账号" : "");
                // Keep the previous search corpus, including IDs, out of visible and spoken text.
                if (!needle.isEmpty()) {
                    String search = tag == null ? item.title : (++duplicateIndex) + " · " + item.title + " · " + item.id;
                    if ((tag == null || !tag.toLowerCase(Locale.ROOT).contains(needle))
                            && !(search + context + s.accountName(item.accountId) + suffix).toLowerCase(Locale.ROOT).contains(needle)) continue;
                }
                String workspace = item.workspaceId.isEmpty() ? "目录待核对" : workspaceLabel(item.workspaceId);
                String caption = label + (item.isNative() && !s.supportsTargetChecks() ? " · 电脑未提供目标校验" : "")
                        + "\n" + workspace + " · " + item.backend + " · " + accountLabel(item.accountId) + suffix;
                if (!evidenceSessions.contains(item.id)) safeRows = false;
                TextView view = choice(label + (item.unavailable ? " · 暂不可用" : ""), caption, t.session.equals(item.id), () -> {
                    if (!attached || page != Page.SESSIONS || !t.key.equals(s.target.key)) return;
                    if (item.isNative() || !t.workspace.equals(item.workspaceId) || !t.backend.equals(item.backend) || !t.account.equals(item.accountId)) {
                        verify(item);
                    } else enterSession(item, ws);
                });
                view.setTag(item.id);
                if (item.unavailable || otherRole || nativeAccount || (item.isNative() && !s.supportsTargetChecks()) || (item.workspaceId.isEmpty() && (!item.isNative() || ws.isEmpty()))) { view.setEnabled(false); view.setAlpha(.5f); }
            }
        }
        if (evidenceRows != safeRows) {
            evidenceRows = safeRows;
            if (popup.isAttachedToWindow()) host.layout(editing);
        }
        if (viewport != null) viewport.reposition();
        if (list.getChildCount() == (page == Page.WORK || tools != null ? 0 : 1)) {
            String empty = !query.isEmpty() ? "没有匹配项" : page == Page.WORK
                    ? "暂无可用工作区" : "暂无会话，可新建";
            info(list, empty, 14, MUTED);
            if (!query.isEmpty()) option(list, "清空搜索", false, () -> input.setText(""));
        }
    }
}
