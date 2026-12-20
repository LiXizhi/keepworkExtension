package com.keepwork.mobile;

import android.app.AlertDialog;
import android.app.Dialog;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.GradientDrawable;
import android.text.Editable;
import android.text.TextWatcher;
import android.view.Gravity;
import android.view.View;
import android.view.Window;
import android.view.WindowManager;
import android.widget.*;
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
    private final ScrollView messageScroll;
    final V5Stage stage;
    private final LinearLayout messages;
    private final TextView role, focus, account, callState, partner, computer;
    private final EditText search;
    private final Runnable tick = this::refreshClock;
    private final Runnable overlayChange = this::syncOverlay;
    private boolean visible, attached, desktop;
    private int route = -1;
    private String historyKey = "";
    private Object lastSnapshot;
    private ConversationTimeline.Line lastLine;
    private Dialog sheet;

    CompanionHome(MainActivity owner, PetStandby standby) {
        this.owner = owner;
        this.standby = standby;
        session = CompanionSession.get(owner);
        prefs = owner.getSharedPreferences("working-pet", 0);
        home = column();
        home.setBackground(sky());
        LinearLayout heading = bar(owner);
        heading.addView(circle(owner, "history", "历史记录", () -> owner.selectPage(HISTORY)));
        FrameLayout middle = new FrameLayout(owner);
        role = title(owner, roleName());
        role.setContentDescription("切换伙伴，当前" + roleName());
        role.setCompoundDrawables(null, null, icon(owner, "down", 19, INK), null);
        role.setCompoundDrawablePadding(px(6));
        role.setMinHeight(px(48));
        pad(role, 8, 0);
        role.setBackground(ripple(owner, Color.TRANSPARENT, 24));
        role.setOnClickListener(v -> stageRoles());
        middle.addView(role, new FrameLayout.LayoutParams(-2, -2, Gravity.CENTER));
        heading.addView(middle, new LinearLayout.LayoutParams(0,-2,1));
        heading.addView(circle(owner, "account", "个人设置", () -> owner.selectPage(PROFILE)));
        home.addView(heading);
        focus = text(owner, "", 14, PURPLE, true);
        focus.setGravity(Gravity.CENTER);
        focus.setOnClickListener(v -> focusDialog());
        focus.setVisibility(View.GONE);
        home.addView(focus, new LinearLayout.LayoutParams(-1, px(44)));
        stage = new V5Stage(owner, owner::onBackPressed, standby::remoteSettings);
        stage.preview = this::floatStage;
        stage.more = () -> showMenu(false);
        stage.sheetVisibility = expanded -> {
            heading.setVisibility(expanded ? View.GONE : View.VISIBLE);
            focus.setVisibility(!expanded && clockActive() ? View.VISIBLE : View.GONE);
        };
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
        search = new EditText(owner);
        search.setSingleLine();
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
            public void afterTextChanged(Editable s) { if (route == HISTORY) renderHistory(); }
        });
        returnBar = bar(owner);
        returnBar.setBackgroundColor(PAPER);
        callState = text(owner, "", 14, INK, true);
        returnBar.addView(callState, new LinearLayout.LayoutParams(0,-2,1));
        TextView resume = text(owner,"返回通话",15,Color.WHITE,true);
        resume.setBackground(ripple(owner,PURPLE,26));
        pad(resume,14,10);
        resume.setMinHeight(px(48));
        resume.setGravity(Gravity.CENTER);
        resume.setOnClickListener(v -> owner.selectPage(HOME));
        returnBar.addView(resume);
        ImageButton hang = circle(owner,"phone","挂断",session::hangup);
        hang.setBackground(ripple(owner,0xffec4255,26));
        hang.setImageDrawable(icon(owner,"phone",25,Color.WHITE));
        ((LinearLayout.LayoutParams) hang.getLayoutParams()).setMarginStart(px(10));
        returnBar.addView(hang);
        returnBar.setVisibility(View.GONE);
        PetOverlayService.addRunningListener(overlayChange);
    }

    private void stageRoles() { stage.showRoles(); }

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
    void route(int next) {
        if (route != next) dismissMenu();
        if (route != next && next != HOME && session.calling() && !session.paused) session.browse();
        route = next;
        syncStage();
        if (next == HISTORY) renderHistory();
        else {
            messages.removeAllViews();
            lastSnapshot = lastLine = null;
            if (search.getVisibility() == View.VISIBLE) toggleSearch();
        }
        changed();
    }
    void visible(boolean next) {
        if (visible == next) return;
        visible = next;
        if (next) session.observe(this);
        else { dismissMenu(); session.detach(this); }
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
        String name = roleName();
        if (!name.contentEquals(role.getText())) {
            role.setText(name);
            role.setContentDescription("切换伙伴，当前" + name);
        }
        if (route == PROFILE) account.setText(session.signedIn() ? "已登录" : "未登录");
        boolean showCall = route != HOME && session.calling();
        returnBar.setVisibility(showCall ? View.VISIBLE : View.GONE);
        if (showCall) callState.setText(session.paused ? "语音已暂停" : session.muted ? "已静音" : "通话中");
        if (route == HISTORY && (!historyKey.equals(session.target.key) || !session.sameIdentity()
                || lastSnapshot != session.snapshot || lastLine != latest())) renderHistory();
    }
    void destroy() {
        dismissMenu();
        visible(false);
        stage.destroy();
        PetOverlayService.removeRunningListener(overlayChange);
    }
    private void dismissMenu() {
        if (sheet != null) { sheet.dismiss(); sheet = null; }
    }
    private void showMenu(boolean tools) {
        if (!attached || owner.isFinishing() || owner.isDestroyed()) return;
        dismissMenu();
        Dialog dialog = new Dialog(owner, android.R.style.Theme_Material_Light_Dialog_NoActionBar);
        Window window = dialog.getWindow();
        window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
        window.setGravity(Gravity.BOTTOM);
        window.setDimAmount(.22f);
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        LinearLayout panel = column();
        float r = px(28);
        GradientDrawable bg = PhoneUi.surface(owner, PAPER, 0, false);
        bg.setCornerRadii(new float[]{r,r,r,r,0,0,0,0});
        panel.setBackground(bg);
        panel.setPadding(px(12),px(12),px(12),px(20));
        View handle = new View(owner);
        handle.setBackground(surface(owner,0xffd0c7de,2,false));
        panel.addView(handle,centered(40,4,0));
        LinearLayout heading = bar(owner);
        pad(heading, 8, 6);
        TextView label = title(owner, tools ? "陪伴工具" : "更多");
        label.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        heading.addView(label,new LinearLayout.LayoutParams(0,-2,1));
        heading.addView(circle(owner, "close", "关闭", this::dismissMenu));
        panel.addView(heading);
        LinearLayout items = column();
        panel.addView(items);
        if (tools) {
            menu(items, "history", clockActive() ? focus.getText().toString() : "专注", this::focusDialog);
            menu(items, "photo", "动作体验", owner::previewDragon);
            menu(items, "tools", "夜间待命", standby::night);
            menu(items, "settings", "伙伴快捷操作", () -> stage.surface.show(CompanionSurface.Page.MORE));
        } else {
            if (session.calling()) menu(items, "keyboard", "键盘输入", stage.surface::requestKeyboard);
            PhoneScreenService sharing = PhoneScreenService.active();
            if (sharing != null) menu(items,"monitor","停止共享",() -> {
                if (PhoneScreenService.active() == sharing) stage.surface.requestScreen();
            });
            TextView work = menu(items,"monitor","工作",stage.surface::showComputer);
            int count = pending();
            if (count > 0) work.setText(owner.getString(R.string.work_pending, count));
            boolean floating = PetOverlayService.isRunning();
            menu(items,"overlay",floating ? "返回悬浮" : "悬浮",this::floatStage);
            if (floating) menu(items,"close","关闭悬浮",() -> {
                if (PetOverlayService.isRunning()) standby.toggleOverlay();
            });
            if (!session.calling() && sharing == null && CompanionTextClient.supported()) {
                long epoch = session.selectionEpoch();
                menu(items,"user","看手机屏幕",() -> {
                    if (epoch == session.selectionEpoch() && PhoneScreenService.active() == null)
                        stage.surface.requestScreen();
                });
            }
            menu(items,"globe","网页聊天",() -> owner.selectPage(CHAT_TAB));
            menu(items,"tools","陪伴工具",() -> showMenu(true));
            if (session.calling()) menu(items,"mic","语音与隐私",stage::showSettings);
        }
        ScrollView scroll = new ScrollView(owner);
        scroll.addView(panel);
        dialog.setContentView(scroll);
        dialog.setCanceledOnTouchOutside(true);
        dialog.setOnDismissListener(x -> { if (sheet == dialog) sheet = null; });
        sheet = dialog;
        dialog.show();
        window.setLayout(-1,-2);
    }
    private TextView menu(LinearLayout group, String icon, String text, Runnable action) {
        return link(group, icon, text, () -> {
            dismissMenu();
            // Wait until the activity owns focus again (IME, standby and permission launches).
            home.postOnAnimation(() -> { if (attached && !owner.isFinishing() && !owner.isDestroyed()) action.run(); });
        });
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
    private TextView segment(LinearLayout filter,String label,boolean pc) {
        TextView t = text(owner,label,16,INK,true);
        t.setGravity(Gravity.CENTER);
        t.setMinHeight(px(44));
        t.setOnClickListener(v -> {
            desktop = pc;
            renderHistory();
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
        return lines.isEmpty() ? null : lines.get(lines.size()-1);
    }
    private void renderHistory() {
        messages.removeAllViews();
        historyKey = session.target.key;
        lastSnapshot = session.snapshot;
        lastLine = latest();
        selectSegment(partner, !desktop);
        selectSegment(computer, desktop);
        if (!session.sameIdentity()) return;
        TextView source = text(owner, desktop ? session.target.title : roleName(), 14, GRAY, false);
        source.setGravity(Gravity.CENTER);
        messages.addView(source);
        String query = search.getText().toString().trim().toLowerCase(Locale.ROOT);
        if (!desktop) {
            for (ConversationTimeline.Line line : session.history().lines()) {
                if (line.complete && line.text.toLowerCase(Locale.ROOT).contains(query))
                    entry(line.user, line.text);
            }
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
        } else if (query.isEmpty()) {
            messageScroll.post(() -> {
                if (route == HISTORY && search.length() == 0)
                    messageScroll.scrollTo(0, messages.getHeight());
            });
        } else messageScroll.scrollTo(0,0);
        if (desktop || session.target.host != null) {
            LinearLayout actions = group(messages);
            if (!desktop && !session.memoryExcerpt().isEmpty())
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
        focus.setVisibility(seconds > 0 && !stage.surface.fullSheet() ? View.VISIBLE : View.GONE);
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
