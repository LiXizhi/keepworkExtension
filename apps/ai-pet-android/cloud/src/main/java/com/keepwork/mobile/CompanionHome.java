package com.keepwork.mobile;

import android.app.AlertDialog;
import android.app.Dialog;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.text.Editable;
import android.text.TextWatcher;
import android.view.Gravity;
import android.view.View;
import android.view.Window;
import android.view.WindowManager;
import android.widget.*;
import java.util.ArrayDeque;
import java.util.Locale;
import static com.keepwork.mobile.PhoneUi.dp;
import static com.keepwork.mobile.PhoneUi.pad;
import static com.keepwork.mobile.PhoneUi.text;
import static com.keepwork.mobile.PhoneUi.surface;
import static com.keepwork.mobile.CompanionNavigation.*;
import static com.keepwork.mobile.RiceUi.*;

/** The shell observes the same session as the floating window. Route changes never start a call. */
final class CompanionHome implements CompanionSession.Observer {
    final MainActivity owner;
    final PetStandby standby;
    final CompanionSession session;
    final SharedPreferences prefs;
    final LinearLayout home, returnBar;
    final LinearLayout historyPage, profilePage;
    final View basePage, cityPage;
    final CompanionTabs tabs;
    private boolean keyboard;
    private final ScrollView messageScroll;
    final V5Stage stage;
    private final LinearLayout messages;
    private final LinearLayout historyTools;
    private final TextView archive, older, newer;
    private final TextView focus, account, partner, computer;
    private final CompanionMark callState;
    private StageVoiceMeter duration;
    private final EditText search;
    private final Runnable tick = this::refreshClock;
    private final Runnable overlayChange = this::syncOverlay;
    private boolean visible, attached, desktop;
    private int route = -1;
    private String historyKey = "";
    private final ArrayDeque<Long> newerPages = new ArrayDeque<>();
    private final Runnable searchRequest = this::loadHistory;
    private long historyEpoch, historyRequest, before, nextOlder;
    private Object lastSnapshot;
    private ConversationTimeline.Line lastLine;
    private Dialog sheet;

    CompanionHome(MainActivity owner, PetStandby standby) {
        this.owner = owner;
        this.standby = standby;
        session = CompanionSession.get(owner);
        prefs = owner.getSharedPreferences("working-pet", 0);
        tabs = new CompanionTabs(owner);
        basePage = tabs.destination(BASE);
        cityPage = tabs.destination(CITY);
        home = column();
        home.setBackground(sky());
        LinearLayout heading = bar(owner);
        pad(heading, 10, 2);
        heading.addView(symbol("home", "小家", () -> showMenu(Menu.HOME)));
        focus = text(owner, "", 14, PURPLE, true);
        focus.setGravity(Gravity.CENTER);
        focus.setOnClickListener(v -> focusDialog());
        focus.setVisibility(View.INVISIBLE);
        heading.addView(focus, new LinearLayout.LayoutParams(0, px(48), 1));
        heading.addView(symbol("more", "更多", () -> showMenu(Menu.MORE)));
        home.addView(heading);
        stage = new V5Stage(owner, owner::onBackPressed, standby::remoteSettings);
        stage.preview = this::floatStage;
        stage.more = () -> showMenu(Menu.MORE);
        stage.sheetVisibility = expanded -> heading.setVisibility(expanded ? View.GONE : View.VISIBLE);
        home.addView(stage, new LinearLayout.LayoutParams(-1, 0, 1));

        profilePage = column();
        profilePage.setBackground(sky());
        profilePage.addView(header("个人设置", null));
        LinearLayout profile = column();
        profilePage.addView(page(profile), new LinearLayout.LayoutParams(-1,0,1));
        ImageView avatar = new ImageView(owner);
        avatar.setImageDrawable(icon(owner, "account", 88, INK));
        profile.addView(avatar, centered(90, 90, 8));
        account = text(owner, "", 19, INK, true);
        account.setGravity(Gravity.CENTER);
        pad(account, 0, 10);
        profile.addView(account);
        TextView build = text(owner, owner.getString(R.string.app_build_label, owner.getString(R.string.app_name),
                BuildConfig.VERSION_NAME, BuildConfig.VERSION_CODE), 13, GRAY, false);
        build.setGravity(Gravity.CENTER);
        profile.addView(build);
        LinearLayout group = group(profile);
        link(group, "user", "账号与登录", owner::openAccount);
        link(group, "monitor", "电脑与配对", standby::remoteSettings);
        group = group(profile);
        link(group, "mic", "语音与隐私", () -> openPreference(CompanionSurface.Page.SETTINGS));
        link(group, "voice", "伙伴声音", () -> openPreference(CompanionSurface.Page.DRAGON_VOICE));
        link(group, "overlay", "悬浮外观", () -> openPreference(CompanionSurface.Page.APPEARANCE));
        group = group(profile);
        link(group, "folder", "本机文件", () -> owner.selectPage(WORK));
        link(group, "photo", "动作图册", () -> owner.selectPage(GALLERY));
        link(group, "settings", "使用偏好", standby::settings);
        link(group(profile), "info", "关于" + BuildConfig.BRAND_DISPLAY_NAME, () ->
                new AlertDialog.Builder(owner).setTitle(owner.getString(R.string.app_name))
                    .setMessage("版本 " + BuildConfig.VERSION_NAME + "（" + BuildConfig.VERSION_CODE + "）")
                    .setPositiveButton("好",null).show());

        historyPage = column();
        historyPage.setBackground(sky());
        historyPage.addView(header("历史记录", circle(owner,"search","搜索记录",this::toggleSearch)));
        LinearLayout filter = new LinearLayout(owner);
        filter.setBackground(surface(owner, 0xffeae5f6, 28, false));
        pad(filter, 4, 4);
        partner = segment(filter, "伙伴", false);
        computer = segment(filter, "电脑", true);
        historyPage.addView(filter, centered(Math.max(160, Math.min(260, owner.getResources().getConfiguration().screenWidthDp-56)), -2, 4));
        historyTools = new LinearLayout(owner);
        historyTools.setGravity(Gravity.CENTER_VERTICAL);
        archive = historyButton("Mac 归档", this::archiveDialog);
        archive.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        archive.setCompoundDrawablesRelative(icon(owner,"monitor",18,PURPLE),null,null,null);
        archive.setCompoundDrawablePadding(px(6));
        archive.setSingleLine();
        archive.setEllipsize(android.text.TextUtils.TruncateAt.END);
        historyTools.addView(archive, new LinearLayout.LayoutParams(0,-2,1));
        older = historyButton("更早", () -> {
            if (nextOlder == 0) return;
            newerPages.push(before);
            before = nextOlder;
            renderHistory(false);
        });
        newer = historyButton("较新", () -> {
            if (newerPages.isEmpty()) return;
            before = newerPages.pop();
            renderHistory(false);
        });
        historyTools.addView(older);
        historyTools.addView(newer);
        historyPage.addView(historyTools, margins(12,4));
        search = new EditText(owner);
        search.setSingleLine();
        search.setImeOptions(android.view.inputmethod.EditorInfo.IME_ACTION_SEARCH
                | android.view.inputmethod.EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING);
        search.setOnEditorActionListener((v, action, event) -> {
            if (action != android.view.inputmethod.EditorInfo.IME_ACTION_SEARCH) return false;
            search.clearFocus();
            android.view.inputmethod.InputMethodManager ime =
                    owner.getSystemService(android.view.inputmethod.InputMethodManager.class);
            if (ime != null) ime.hideSoftInputFromWindow(search.getWindowToken(), 0);
            return true;
        });
        search.setHint("搜索本次会话");
        search.setTextColor(INK);
        search.setHintTextColor(GRAY);
        search.setTextSize(16);
        search.setSaveEnabled(false);
        search.setBackground(surface(owner, Color.WHITE, 20, false));
        pad(search, 16, 10);
        search.setVisibility(View.GONE);
        historyPage.addView(search, margins(18,10));
        // Keep navigation and search reachable even when opening a long conversation at its end.
        messageScroll = new ScrollView(owner);
        historyPage.addView(messageScroll, new LinearLayout.LayoutParams(-1,0,1));
        messages = column();
        pad(messages, 16, 14);
        messageScroll.addView(messages);
        search.addTextChangedListener(new TextWatcher() {
            public void beforeTextChanged(CharSequence s,int start,int count,int after) {}
            public void onTextChanged(CharSequence s,int start,int before,int count) {}
            public void afterTextChanged(Editable s) {
                if (!historyKey.isEmpty()) firstPage(!desktop && s.length() > 0);
            }
        });
        returnBar = bar(owner);
        pad(returnBar, 8, 0);
        returnBar.setBackgroundColor(PAPER);
        returnBar.addView(symbol("home", "返回通话", () -> owner.selectPage(HOME)));
        callState = new CompanionMark(owner, .68f);
        returnBar.addView(callState, px(48), px(48));
        returnBar.addView(symbol("stop", "结束语音", stage.surface::endVoice));
        returnBar.setVisibility(View.GONE);
        PetOverlayService.addRunningListener(overlayChange);
    }

    private void floatStage() {
        if (PetOverlayService.isRunning()) owner.moveTaskToBack(true);
        else standby.startFromStage();
    }
    private void syncOverlay() {
        if (attached) PetOverlayService.setVoiceSheetOpen(true);
    }
    private String roleName() {
        CompanionPicker.Role r = CompanionPicker.Role.find(session.target.role);
        return r == null ? "伙伴" : r.name;
    }
    void open(Runnable action) { owner.selectPage(HOME); action.run(); }
    private void openPreference(CompanionSurface.Page page) {
        open(() -> stage.surface.showFromProfile(page, () -> owner.selectPage(PROFILE)));
    }
    void keyboardVisible(boolean visible) {
        keyboard = visible;
        updateTabs();
    }
    private void updateTabs() {
        tabs.setVisibility(showTabs(route, keyboard) ? View.VISIBLE : View.GONE);
    }
    void route(int next) {
        if (route != next) dismissMenu();
        if (route != next && next != HOME && session.calling() && !session.paused) session.browse();
        route = next;
        tabs.select(next);
        syncStage();
        updateTabs();
        if (next != HISTORY && !historyKey.isEmpty()) resetHistoryView();
        changed();
    }
    void visible(boolean next) {
        if (visible == next) return;
        visible = next;
        if (next) session.observe(this);
        else { resetHistoryView(); session.detach(this); }
        syncStage();
    }
    private void syncStage() {
        boolean next = visible && route == HOME;
        if (attached == next) return;
        attached = next;
        if (next) { stage.attach(); refreshClock(); }
        else { stage.detach(); home.removeCallbacks(tick); }
    }
    boolean blocksStandby() {
        return sheet != null || session.calling() || session.busy() || session.waitingForReply() || !session.proposal().isEmpty()
                || pending() > 0 || (attached && stage.blocksStandby());
    }
    private int pending() {
        return (session.snapshot == null ? 0 : session.snapshot.pending.size()) +
                (session.target.host == null ? 0 : CompanionMac.get().pending(session.target.host.id));
    }
    @Override public void changed() {
        owner.syncSavedRole();
        if (route == PROFILE) account.setText(session.signedIn() ? "已登录" : "未登录");
        boolean showCall = route != HOME && session.calling();
        returnBar.setVisibility(showCall ? View.VISIBLE : View.GONE);
        if (showCall) callState.setSignal(CompanionMark.signal(stage.surface));
        if (duration != null) duration.sync(session);
        if (visible && route == HISTORY) {
            if (!session.currentSelection(session.selectionEpoch(), session.target.key)) {
                resetHistoryView();
                return;
            }
            if (!historyKey.equals(session.target.key) || historyEpoch != session.selectionEpoch()) {
                resetHistoryView();
                historyKey = session.target.key;
                historyEpoch = session.selectionEpoch();
                firstPage(false);
            } else if (desktop) {
                if (lastSnapshot != session.snapshot) renderHistory(false);
            } else {
                updateArchiveLabel();
                ConversationTimeline.Line line = latest();
                if (lastLine == line) return;
                lastLine = line;
                if (line == null) firstPage(false);
                else if (before == 0) renderHistory(false);
            }
        }
    }
    void destroy() {
        dismissMenu();
        visible(false);
        stage.destroy();
        PetOverlayService.removeRunningListener(overlayChange);
    }
    private enum Menu { HOME, MORE, TOOLS }

    private ImageButton symbol(String name, String label, Runnable action) {
        ImageButton button = new ImageButton(owner);
        button.setContentDescription(label);
        button.setTooltipText(label);
        button.setImageDrawable(CompanionIcons.icon(owner, name, 23, INK));
        button.setScaleType(ImageView.ScaleType.CENTER);
        button.setBackground(ripple(owner, Color.TRANSPARENT, 24));
        button.setPadding(0,0,0,0);
        button.setLayoutParams(new LinearLayout.LayoutParams(px(48), px(48)));
        button.setOnClickListener(v -> action.run());
        return button;
    }

    private void dismissMenu() {
        if (sheet != null) { sheet.dismiss(); sheet = null; }
        duration = null;
    }

    private LinearLayout shortcuts(LinearLayout panel) {
        LinearLayout row = new LinearLayout(owner);
        row.setGravity(Gravity.CENTER);
        panel.addView(row, new LinearLayout.LayoutParams(-1, -2));
        return row;
    }

    private void showMenu(Menu menu) {
        if (!attached || !stage.surface.chat() || owner.isFinishing() || owner.isDestroyed()) return;
        dismissMenu();
        Dialog dialog = new Dialog(owner, android.R.style.Theme_Material_Light_Dialog_NoActionBar);
        Window window = dialog.getWindow();
        window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
        window.setGravity(Gravity.TOP | (menu == Menu.HOME ? Gravity.START : Gravity.END));
        window.setDimAmount(.12f);
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        LinearLayout panel = column();
        panel.setBackground(surface(owner, 0xfcffffff, 26, false));
        pad(panel, 6, 6);
        LinearLayout first = shortcuts(panel);
        LinearLayout second = null;
        if (menu == Menu.HOME) {
            menu(first, "base", "基地", () -> owner.selectPage(BASE));
            menu(first, "city", "山城", () -> owner.selectPage(CITY));
            menu(first, "personSwap", "切换伙伴，当前" + roleName(), stage::showRoles);
            menu(first, "settings", "个人设置", () -> owner.selectPage(PROFILE));
        } else if (menu == Menu.TOOLS) {
            menu(first, "focus", clockActive() ? focus.getText().toString() : "专注", this::focusDialog);
            menu(first, "photo", "动作体验", owner::previewMotion);
            menu(first, "night", "夜间待命", standby::night);
            if (PetOverlayService.isRunning()) menu(first, "stopOverlay", "关闭悬浮", () -> {
                if (PetOverlayService.isRunning()) standby.toggleOverlay();
            });
            second = shortcuts(panel);
            menu(second, "globe", "网页聊天", () -> owner.selectPage(CHAT_TAB));
            menu(second, "record", stage.surface.captions() ? "隐藏字幕" : "显示字幕", stage.surface::toggleCaptions);
            menu(second, "mic", "语音与隐私", stage::showSettings);
            menu(second, "settings", "伙伴快捷操作", () -> stage.surface.show(CompanionSurface.Page.MORE));
        } else {
            menu(first, "keyboard", "键盘输入", stage.surface::requestKeyboard);
            PhoneScreenService sharing = PhoneScreenService.active();
            if (sharing != null) menu(first, "stopShare", "停止共享", () -> {
                if (PhoneScreenService.active() == sharing) stage.surface.requestScreen();
            });
            else if (CompanionTextClient.supported()) {
                long epoch = session.selectionEpoch();
                String call = session.voiceKey;
                menu(first, "screen", "看手机屏幕", () -> {
                    if (epoch == session.selectionEpoch() && call.equals(session.voiceKey)
                            && PhoneScreenService.active() == null) stage.surface.requestScreen();
                });
            }
            menu(first, "shrink", PetOverlayService.isRunning() ? "返回悬浮" : "悬浮", this::floatStage);
            second = shortcuts(panel);
            // A pending task replaces the normal invitation over the companion's head.
            if (!session.calling() && CompanionMark.signal(stage.surface) == CompanionSignal.ALERT)
                menu(second, "bubble", "开始语音", stage::askVoice);
            menu(second, "history", "历史记录", () -> owner.selectPage(HISTORY));
            int count = pending();
            menu(second, "work", count > 0 ? owner.getString(R.string.work_pending, count) : "工作",
                    stage.surface::showComputer);
            menu(second, "tools", "陪伴工具", () -> showMenu(Menu.TOOLS));
            if (session.calling()) {
                duration = new StageVoiceMeter(owner);
                duration.sync(session);
                panel.addView(duration);
            }
        }
        first.addView(symbol("close", "关闭", this::dismissMenu));
        int columns = Math.max(first.getChildCount(), second == null ? 0 : second.getChildCount());
        ScrollView scroll = new ScrollView(owner);
        scroll.addView(panel);
        dialog.setContentView(scroll);
        dialog.setCanceledOnTouchOutside(true);
        dialog.setOnDismissListener(x -> {
            if (sheet == dialog) { sheet = null; duration = null; }
        });
        sheet = dialog;
        dialog.show();
        window.setLayout(Math.min(px(columns * 52 + 12), home.getWidth()), -2);
    }

    private void menu(LinearLayout row, String glyph, String label, Runnable action) {
        row.addView(symbol(glyph, label, () -> {
            dismissMenu();
            // Wait until the activity owns focus again (IME, standby and permission launches).
            home.postOnAnimation(() -> {
                if (attached && stage.surface.chat() && !owner.isFinishing() && !owner.isDestroyed()) action.run();
            });
        }), new LinearLayout.LayoutParams(0, px(48), 1));
    }
    private void toggleSearch() {
        boolean showing = search.getVisibility() == View.VISIBLE;
        search.setVisibility(showing ? View.GONE : View.VISIBLE);
        android.view.inputmethod.InputMethodManager ime =
                owner.getSystemService(android.view.inputmethod.InputMethodManager.class);
        if (showing) {
            search.setText("");
            search.clearFocus();
            if (ime != null) ime.hideSoftInputFromWindow(search.getWindowToken(), 0);
        } else {
            search.requestFocus();
            if (ime != null) search.post(() -> ime.showSoftInput(search, 0));
        }
    }
    private TextView historyButton(String label, Runnable click) {
        TextView action = text(owner,label,14,PURPLE,true);
        action.setMinWidth(px(54));
        action.setMinHeight(px(44));
        action.setGravity(Gravity.CENTER);
        action.setBackground(ripple(owner,Color.TRANSPARENT,18));
        pad(action,6,2);
        action.setOnClickListener(v -> click.run());
        return action;
    }
    private void updateArchiveLabel() {
        HistoryArchive.Setting setting = session.archiveSetting();
        String label = "Mac 归档 · " + setting.status;
        if (!label.contentEquals(archive.getText())) archive.setText(label);
    }
    private void archiveDialog() {
        if (!currentHistory() || desktop || owner.isFinishing() || owner.isDestroyed()) return;
        HistoryArchive.Setting setting = session.archiveSetting();
        AlertDialog.Builder dialog = new AlertDialog.Builder(owner)
                .setTitle("语音文字归档到 Mac")
                .setNegativeButton("取消",null);
        if (setting.key.isEmpty()) {
            dialog.setMessage(setting.status + "\n请先登录，在「小家 → 更多 → 工作」连接电脑。");
        } else {
            String details = setting.enabled
                    ? "关闭后不再上传，尚未上传的记录也会取消发送。再次开启只保存之后的新记录。"
                    : "开启后，当前账号下与此电脑关联的伙伴会话会自动保存今后定稿的语音文字。离线时先保存在手机，重连后自动补传。";
            dialog.setMessage(setting.label + "\n" + setting.status + "\n\n" + details
                    + "\n\n不含录音和截图。Mac 本地文件为明文。关闭归档或清除手机历史都不会删除已存的 Mac 文件。");
            dialog.setPositiveButton(setting.enabled ? "关闭归档" : "开启归档", (d,w) -> {
                if (currentHistory() && !session.setArchiveEnabled(setting.key, !setting.enabled))
                    Toast.makeText(owner, "未更改归档设置，请重新核对电脑", Toast.LENGTH_SHORT).show();
            });
            if (setting.enabled) dialog.setNeutralButton("重试上传", (d,w) -> {
                if (currentHistory() && setting.key.equals(session.archiveSetting().key)) session.retryArchive();
            });
        }
        AlertDialog prompt = dialog.create();
        prompt.getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        prompt.setOnDismissListener(d -> { if (sheet == prompt) sheet = null; });
        sheet = prompt;
        prompt.show();
    }
    private TextView segment(LinearLayout filter,String label,boolean pc) {
        TextView t = text(owner,label,16,INK,true);
        t.setGravity(Gravity.CENTER);
        t.setMinHeight(px(44));
        t.setOnClickListener(v -> {
            desktop = pc;
            firstPage(false);
            messageScroll.scrollTo(0,0);
        });
        filter.addView(t,new LinearLayout.LayoutParams(0,-2,1));
        return t;
    }
    private void selectSegment(TextView t,boolean selected) {
        t.setSelected(selected);
        t.setTextColor(selected ? INK : GRAY);
        t.setBackground(ripple(owner, selected ? Color.WHITE : Color.TRANSPARENT, 24));
    }
    private ConversationTimeline.Line latest() {
        java.util.List<ConversationTimeline.Line> lines = session.history().lines();
        for (int i = lines.size() - 1; i >= 0; i--)
            if (lines.get(i).complete) return lines.get(i);
        return null;
    }
    private boolean currentHistory() {
        return visible && route == HISTORY && !historyKey.isEmpty() && session.currentSelection(historyEpoch,historyKey);
    }
    private void resetHistoryView() {
        historyKey = "";
        session.cancelHistorySearch();
        historyRequest++;
        session.main.removeCallbacks(searchRequest);
        dismissMenu();
        messages.removeAllViews();
        historyTools.setVisibility(View.GONE);
        archive.setText("");
        lastSnapshot = lastLine = null;
        if (search.getVisibility() == View.VISIBLE) toggleSearch();
    }
    private void firstPage(boolean debounce) {
        newerPages.clear();
        before = 0;
        if (!desktop && currentHistory()) updateArchiveLabel();
        renderHistory(debounce);
    }
    private void navigation(long olderCursor, boolean canReturn) {
        nextOlder = olderCursor;
        older.setEnabled(olderCursor != 0);
        newer.setEnabled(canReturn);
        older.setAlpha(older.isEnabled() ? 1f : .4f);
        newer.setAlpha(newer.isEnabled() ? 1f : .4f);
    }
    private void renderHistory(boolean debounce) {
        historyRequest++;
        session.cancelHistorySearch();
        session.main.removeCallbacks(searchRequest);
        messages.removeAllViews();
        if (!currentHistory()) return;
        lastSnapshot = session.snapshot;
        lastLine = desktop ? null : latest();
        selectSegment(partner, !desktop);
        selectSegment(computer, desktop);
        historyTools.setVisibility(desktop ? View.GONE : View.VISIBLE);
        navigation(0,false);
        if (debounce) session.main.postDelayed(searchRequest,250);
        else loadHistory();
    }
    private void loadHistory() {
        if (!currentHistory()) return;
        long request = historyRequest;
        String query = search.getText().toString().trim().toLowerCase(Locale.ROOT);
        if (desktop) {
            showHistory(request,query,null);
            return;
        }
        TextView loading = text(owner,query.isEmpty() ? "正在读取记录…" : "正在搜索…",14,GRAY,false);
        loading.setGravity(Gravity.CENTER);
        messages.addView(loading);
        session.historyPage(query,before,page -> {
            if (request != historyRequest || !currentHistory()) return;
            messages.removeAllViews();
            navigation(page.older,!newerPages.isEmpty());
            if (page.failed) {
                messages.addView(historyButton("读取记录失败，点此重试", () -> renderHistory(false)));
                return;
            }
            showHistory(request,query,page);
        });
    }
    private void showHistory(long request,String query,HistoryArchive.Page page) {
        TextView source = text(owner, desktop ? session.target.title : roleName(), 14, GRAY, false);
        source.setGravity(Gravity.CENTER);
        messages.addView(source);
        if (!desktop) {
            for (ConversationTimeline.Line line : page.lines) entry(line.user, line.text);
        } else if (session.snapshot != null && session.target.matches(session.snapshot)) {
            for (RelayClient.ChatMessage m : session.snapshot.messages) {
                if (!m.text.isEmpty() && ("assistant".equals(m.role) || "user".equals(m.role))
                        && m.text.toLowerCase(Locale.ROOT).contains(query))
                    entry("user".equals(m.role), (m.truncated ? "【电脑已截断】" : "") + m.text);
            }
        }
        if (messages.getChildCount() == 1) {
            TextView empty = text(owner, !query.isEmpty() ? "没有匹配的记录" :
                    desktop ? (session.target.host == null ? "连接电脑后查看会话" : "暂无电脑消息") :
                            "和伙伴的对话会显示在这里", 16, GRAY, false);
            pad(empty,0,44);
            empty.setGravity(Gravity.CENTER);
            messages.addView(empty);
        } else if (query.isEmpty() && before == 0) {
            // Async results replace a short loading message. Wait for the actual page height.
            messages.addOnLayoutChangeListener(new View.OnLayoutChangeListener() {
                @Override public void onLayoutChange(View v,int l,int t,int r,int b,int ol,int ot,int or,int ob) {
                    v.removeOnLayoutChangeListener(this);
                    if (request == historyRequest && currentHistory()) messageScroll.scrollTo(0,b-t);
                }
            });
        } else messageScroll.scrollTo(0,0);
        if (desktop || session.target.host != null) {
            LinearLayout actions = group(messages);
            if (!desktop && before == 0 && query.isEmpty() && !session.memoryExcerpt().isEmpty())
                link(actions,"tools","保存到角色记忆",() -> open(stage::showMemory));
            if (session.target.host != null)
                link(actions,"chat","派发任务",() -> open(stage::showTaskInput));
            link(actions,"monitor","电脑工作",owner::openTasks);
        }
    }
    private void entry(boolean user,String body) {
        LinearLayout line = new LinearLayout(owner);
        line.setGravity(Gravity.TOP | (user ? Gravity.END : Gravity.START));
        ImageView portrait = new ImageView(owner);
        CompanionPicker.Role r = CompanionPicker.Role.find(session.target.role);
        if (user) portrait.setImageDrawable(icon(owner,"account",40,INK));
        else if (desktop || r == null) portrait.setImageDrawable(icon(owner,"monitor",28,PURPLE));
        else portrait.setImageResource(r.portrait);
        portrait.setContentDescription(user ? "我" : desktop ? "电脑" : roleName());
        TextView bubble = text(owner,body,16,INK,false);
        bubble.setTextIsSelectable(true);
        bubble.setLineSpacing(px(2),1);
        bubble.setBackground(surface(owner,user ? 0xffe8dfff : Color.WHITE,20,false));
        pad(bubble,14,11);
        LinearLayout.LayoutParams box = margins(8,0);
        box.width = -2;
        if (!user) line.addView(portrait,px(40),px(40));
        line.addView(bubble,box);
        if (user) {
            bubble.setMaxWidth(px(Math.max(90,owner.getResources().getConfiguration().screenWidthDp - 144)));
            line.addView(portrait,px(40),px(40));
        }
        line.setPadding(user ? px(48) : 0,0,user ? 0 : px(48),0);
        messages.addView(line,margins(0,16));
    }
    private boolean clockActive() {
        return Focus.remaining(prefs.getLong("focus-clock", 0), System.currentTimeMillis()) > 0;
    }
    private void focusDialog() {
        long value = prefs.getLong("focus-clock", 0);
        long now = System.currentTimeMillis();
        AlertDialog.Builder dialog = new AlertDialog.Builder(owner).setTitle("专注计时");
        if (Focus.remaining(value, now) == 0) {
            dialog.setItems(new String[]{"25 分钟", "50 分钟"}, (d,i) ->
                    setClock(System.currentTimeMillis() + (i == 0 ? 25 : 50) * 60000L));
        } else {
            dialog.setMessage(focus.getText()).setPositiveButton(value > 0 ? "暂停" : "继续",
                    (d,w) -> setClock(Focus.toggle(value, System.currentTimeMillis())))
                    .setNegativeButton("结束", (d,w) -> setClock(0));
        }
        dialog.show();
    }
    private void setClock(long value) {
        prefs.edit().putLong("focus-clock", value).apply();
        refreshClock();
        session.publish();
    }
    private void refreshClock() {
        home.removeCallbacks(tick);
        long value = prefs.getLong("focus-clock", 0);
        long seconds = (Focus.remaining(value, System.currentTimeMillis()) + 999) / 1000;
        if (value > 0 && seconds == 0) {
            prefs.edit().remove("focus-clock").apply();
            session.publish();
            Toast.makeText(owner, "本次专注已完成", Toast.LENGTH_SHORT).show();
        }
        focus.setText(seconds == 0 ? "专注" : String.format(Locale.ROOT, "%s %02d:%02d",
                value < 0 ? "已暂停" : "专注", seconds / 60, seconds % 60));
        focus.setVisibility(seconds > 0 ? View.VISIBLE : View.INVISIBLE);
        if (attached && value > 0 && seconds > 0) home.postDelayed(tick, 1000);
    }
    private int px(int value) { return dp(owner,value); }
    private LinearLayout.LayoutParams centered(int w, int h, int top) {
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(px(w), h < 0 ? h : px(h));
        p.gravity = Gravity.CENTER_HORIZONTAL;
        p.topMargin = px(top);
        return p;
    }
    private LinearLayout.LayoutParams margins(int side, int top) {
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(-1,-2);
        p.setMargins(px(side),px(top),px(side),0);
        return p;
    }
    private LinearLayout column() {
        LinearLayout v = new LinearLayout(owner);
        v.setOrientation(LinearLayout.VERTICAL);
        return v;
    }
    private ScrollView page(LinearLayout body) {
        ScrollView scroll = new ScrollView(owner);
        scroll.setVerticalScrollBarEnabled(false);
        body.setPadding(0,0,0,px(24));
        scroll.addView(body);
        return scroll;
    }
    private LinearLayout header(String label, View right) {
        LinearLayout row = bar(owner);
        row.addView(circle(owner,"back","返回",owner::onBackPressed));
        row.addView(title(owner,label),new LinearLayout.LayoutParams(0,-2,1));
        if (right != null) row.addView(right);
        else row.addView(new View(owner),px(48),1);
        return row;
    }
    private LinearLayout group(LinearLayout parent) {
        LinearLayout g = column();
        g.setBackground(surface(owner,0xf6ffffff,22,false));
        g.setClipToOutline(true);
        parent.addView(g,margins(parent == messages ? 0 : 16,14));
        return g;
    }
    private TextView link(LinearLayout parent, String glyph, String label, Runnable action) {
        if (parent.getChildCount() != 0) {
            View line = new View(owner);
            line.setBackgroundColor(0xffeae6f2);
            LinearLayout.LayoutParams lp = margins(16,0);
            lp.height = Math.max(1,px(1)/2);
            lp.setMarginStart(px(54));
            parent.addView(line,lp);
        }
        TextView v = text(owner,label,16,INK,true);
        v.setGravity(Gravity.CENTER_VERTICAL | Gravity.START);
        v.setMinHeight(px(54));
        v.setCompoundDrawablesRelative(icon(owner,glyph,23,PURPLE), null, icon(owner,"chevron",17,GRAY), null);
        v.setCompoundDrawablePadding(px(14));
        v.setBackground(ripple(owner,Color.TRANSPARENT,12));
        pad(v,16,11);
        v.setOnClickListener(button -> action.run());
        parent.addView(v,new LinearLayout.LayoutParams(-1,-2));
        return v;
    }
}
