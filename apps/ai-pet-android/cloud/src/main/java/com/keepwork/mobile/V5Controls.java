package com.keepwork.mobile;

import android.content.Context;
import android.graphics.drawable.Drawable;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.widget.*;
import android.text.TextUtils;
import java.util.EnumMap;
import static com.keepwork.mobile.CompanionPicker.*;
import static com.keepwork.mobile.V5Toolbar.Action;
import static com.keepwork.mobile.VoiceSessionService.*;

final class V5Controls extends LinearLayout {
    private final CompanionSurface surface;
    private final boolean inApp;
    private final EnumMap<Action, ImageButton> keys = new EnumMap<>(Action.class);
    private final TextView workspace, session;
    private EditText draft;
    V5Toolbar model = V5Toolbar.idle(false, false);

    V5Controls(Context c, CompanionSurface surface) {
        super(c);
        this.surface = surface;
        inApp = surface.host instanceof V5Stage;
        setGravity(Gravity.CENTER);
        setBackground(shape(c, WHITE, 22, EDGE, 1));
        setElevation(dp(c, 2));
        surface.dock.setOrientation(HORIZONTAL);
        if (inApp) surface.dock.setBackground(new android.graphics.drawable.InsetDrawable(
                shape(c, WHITE, 17, EDGE, 1), 0,dp(c,5),0,dp(c,5)));
        surface.dock.setBaselineAligned(false);
        surface.dock.setPadding(0, 0, 0, 0);
        workspace = target(true);
        session = target(false);
        if (inApp) {
            setClipChildren(false);
            setBaselineAligned(false);
        }
    }

    private TextView target(boolean folder) {
        Context c = getContext();
        TextView label = text(c, "", 13, RiceUi.INK, true);
        label.setSingleLine();
        label.setEllipsize(TextUtils.TruncateAt.END);
        label.setGravity(Gravity.CENTER);
        label.setPadding(dp(c,6),0,dp(c,4),0);
        if (!inApp) {
            // The visual pills have a gap. The entire 44 dp row remains tappable.
            android.graphics.drawable.StateListDrawable states = new android.graphics.drawable.StateListDrawable();
            states.addState(new int[]{android.R.attr.state_selected}, shape(c, RiceUi.LILAC, 17, RiceUi.PURPLE, 1));
            states.addState(new int[0], shape(c, WHITE, 17, 0xffddd4f1, 1));
            Drawable pill = new android.graphics.drawable.RippleDrawable(
                    android.content.res.ColorStateList.valueOf(0x288960ef), states, shape(c, WHITE, 17, 0, 0));
            label.setBackground(new android.graphics.drawable.InsetDrawable(
                    pill, dp(c,2), dp(c,5), dp(c,2), dp(c,5)));
            label.setPadding(dp(c,6),0,dp(c,6),0);
        }
        label.setForegroundGravity(Gravity.CENTER);
        label.setCompoundDrawablePadding(dp(c,3));
        surface.buttonRole(label, () -> {
            if (!inApp && label.isSelected() && surface.picker()) surface.back();
            else surface.pick(folder ? CompanionSurface.Page.WORK : CompanionSurface.Page.SESSIONS);
        });
        surface.dock.addView(label,new LayoutParams(0,-1,1));
        return label;
    }

    private void updateTarget(TextView view, String text, String description, boolean compact) {
        if ((view.getForeground() != null) != compact || (!compact && view.getCompoundDrawables()[0] == null)) {
            String key = view == workspace ? "folder" : "chat";
            Drawable icon = RiceUi.icon(getContext(), key, compact ? 20 : inApp ? 14 : 15, RiceUi.PURPLE);
            view.setForeground(compact ? icon : null);
            view.setCompoundDrawables(compact ? null : icon, null, null, null);
        }
        String title = compact ? "" : text;
        if (!title.contentEquals(view.getText())) view.setText(title);
        if (!description.equals(view.getContentDescription())) {
            view.setContentDescription(description);
            view.setTooltipText(description);
        }
    }

    V5Toolbar currentModel() {
        CompanionSession s = surface.s;
        return s.calling() ? V5Toolbar.call(s.state,s.connecting,s.paused,s.muted)
                : V5Toolbar.idle(inApp || surface.expanded || PhoneScreenService.active() != null,s.resumeRequested);
    }

    void update(boolean showTargets, EditText editor) {
        CompanionSession s = surface.s;
        V5Toolbar next = currentModel();
        if (editor != null) next = next.editor();
        if (inApp) showTargets &= s.target.host != null && (surface.chat() || surface.picker());
        surface.dock.setVisibility(showTargets && editor == null ? VISIBLE : GONE);
        if (showTargets) {
            workspace.setSelected(surface.picker() && surface.panel() == V5OverlayLayout.Panel.WORKSPACE);
            session.setSelected(surface.picker() && surface.panel() == V5OverlayLayout.Panel.SESSION);
            String ws = surface.pickerWorkspace();
            boolean preview = s.target.host != null && !ws.equals(s.target.workspace);
            String name = s.target.host == null ? "工作区" : (preview ? "浏览 · " : "") + surface.workspaceLabel(ws);
            String title = s.target.host == null ? "会话" : ws.equals(s.target.workspace) ? s.target.title : "选择会话";
            boolean compact = !inApp && surface.chat() && !s.enabled("pinned");
            updateTarget(workspace, name, s.target.host == null ? name : "工作区 " + name, compact);
            updateTarget(session, title, s.target.host == null ? title : "会话 " + title
                    + (preview ? "，当前仍是" + surface.workspaceLabel(s.target.workspace) + " · " + s.target.title : ""), compact);
        }
        Context c = getContext();
        if (getChildCount() == 0 || !model.actions.equals(next.actions) || draft != editor) {
            boolean refocus = editor != null && editor.hasFocus();
            removeAllViews();
            draft = editor;
            if (inApp) {
                setBackground(shape(c, WHITE, 26, EDGE, 1));
                setElevation(dp(c, 2));
                int inset = editor == null ? 0 : dp(c, 5);
                setPadding(inset, 0, inset, 0);
            }
            for (Action action : next.actions) {
                if (action == Action.DRAFT) {
                    if (editor.getParent() != null) ((ViewGroup)editor.getParent()).removeView(editor);
                    editor.setSingleLine();
                    // Keep the floating hang-up button reachable above landscape keyboards.
                    editor.setImeOptions(editor.getImeOptions() | EditorInfo.IME_FLAG_NO_FULLSCREEN);
                    if (inApp) {
                        editor.setImeOptions((editor.getImeOptions() & ~EditorInfo.IME_MASK_ACTION)
                                | EditorInfo.IME_ACTION_SEND);
                        editor.setOnEditorActionListener((view, id, event) -> {
                            if (id != EditorInfo.IME_ACTION_SEND || view != draft) return false;
                            surface.sendDraft();
                            return true;
                        });
                    }
                    editor.setMinHeight(0);
                    editor.setBackground(null);
                    int pad = inApp ? dp(c, 8) : 0;
                    editor.setPadding(pad,0,pad,0);
                    if (inApp) editor.setTextSize(16);
                    addView(editor, new LayoutParams(0,-1,1));
                } else {
                    if (!inApp && action == Action.HANG_UP) {
                        View divider = new View(c);
                        divider.setBackgroundColor(EDGE);
                        addView(divider,dp(c,1),dp(c,16));
                    }
                    ImageButton key = keys.computeIfAbsent(action, this::key);
                    int size = dp(c, inApp ? 48 : 44);
                    addView(key, size, size);
                }
            }
            if (refocus) editor.requestFocus();
        }
        model = next;
        for (Action action : next.actions) if (action != Action.DRAFT) {
            ImageButton key = keys.get(action);
            key.setEnabled(next.enabled(action,s.switching,s.connecting,s.waitingForReply()));
            key.setAlpha(key.isEnabled() ? 1f : .48f);
            if (action == Action.MUTE) key.setContentDescription("buffering".equals(s.state)
                    ? "本机收音中，连接后发送。点按静音" : "静音");
        }
    }

    @Override public boolean dispatchKeyEvent(android.view.KeyEvent event) {
        if (draft != null && event.getKeyCode() == android.view.KeyEvent.KEYCODE_BACK) {
            if (event.getAction() == android.view.KeyEvent.ACTION_UP) surface.back();
            return true;
        }
        return super.dispatchKeyEvent(event);
    }

    private ImageButton key(Action a) {
        Context c = getContext();
        ImageButton v = new ImageButton(c);
        v.setPadding(0,0,0,0);
        v.setStateListAnimator(null);
        StageButton.style(v, a);
        CompanionSession s = surface.s;
        String label;
        Runnable run;
        switch (a) {
            case START: case RESUME:
                label = a == Action.START ? "开始语音" : "继续语音";
                VoiceWarmup.onPress(v);
                run = surface::askVoice;
                break;
            case KEYBOARD: label = "键盘输入"; run = surface::requestKeyboard; break;
            case MORE:
                label = "更多";
                run = () -> {
                    Runnable more = inApp ? ((V5Stage)surface.host).more : null;
                    if (more != null && surface.chat()) more.run();
                    else surface.show(CompanionSurface.Page.MORE);
                };
                break;
            case INTERRUPT: label = "打断"; run = () -> s.voiceAction(ACTION_BARGE_IN); break;
            case MUTE: case UNMUTE:
                label = a == Action.MUTE ? "静音" : "已静音，点按开麦";
                run = () -> s.voiceAction(ACTION_TOGGLE_MUTE);
                break;
            case HANG_UP: label = "结束语音"; run = surface::endVoice; break;
            case CLOSE: label = "保留草稿并关闭"; run = surface::back; break;
            case SEND: case END_AND_SEND:
                label = a == Action.SEND ? "发送" : "结束语音并发送";
                run = surface::sendDraft; break;
            default: label = "连接中"; run = () -> {};
        }
        v.setContentDescription(label);
        v.setTooltipText(label);
        v.setOnClickListener(view -> {
            if (model.actions.contains(a)) run.run();
        });
        return v;
    }

}
