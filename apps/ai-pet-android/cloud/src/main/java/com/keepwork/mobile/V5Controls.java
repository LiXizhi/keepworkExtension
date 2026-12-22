package com.keepwork.mobile;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.drawable.Drawable;
import android.graphics.ColorFilter;
import android.graphics.PixelFormat;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.widget.*;
import android.text.TextUtils;
import java.util.ArrayList;
import java.util.EnumMap;
import java.util.List;
import static com.keepwork.mobile.CompanionPicker.*;
import static com.keepwork.mobile.V5Toolbar.Action;
import static com.keepwork.mobile.VoiceSessionService.*;

final class V5Controls extends LinearLayout {
    private final CompanionSurface surface;
    private final boolean inApp;
    private boolean onHome;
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
        TextView label = text(c, "", 13, inApp ? StageButton.INK : RiceUi.INK, true);
        label.setSingleLine();
        label.setEllipsize(TextUtils.TruncateAt.END);
        label.setGravity(Gravity.CENTER);
        label.setPadding(dp(c,6),0,dp(c,4),0);
        Drawable glyph;
        if (inApp) {
            glyph = new Glyph(null, folder);
            glyph.setBounds(0,0,dp(c,14),dp(c,14));
        } else {
            glyph = RiceUi.icon(c, folder ? "folder" : "chat", 15, RiceUi.PURPLE);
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
        label.setCompoundDrawables(glyph,null,null,null);
        label.setCompoundDrawablePadding(dp(c,3));
        surface.buttonRole(label, () -> {
            if (!inApp && label.isSelected() && surface.picker()) surface.back();
            else surface.pick(folder ? CompanionSurface.Page.WORK : CompanionSurface.Page.SESSIONS);
        });
        surface.dock.addView(label,new LayoutParams(0,-1,1));
        return label;
    }

    void update(boolean showTargets, EditText editor) {
        CompanionSession s = surface.s;
        V5Toolbar next = s.calling() ? V5Toolbar.call(s.state,s.connecting,s.paused,s.muted)
                : V5Toolbar.idle(inApp || surface.expanded || PhoneScreenService.active() != null,s.resumeRequested);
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
            if (!name.contentEquals(workspace.getText())) workspace.setText(name);
            if (!title.contentEquals(session.getText())) session.setText(title);
            workspace.setContentDescription(s.target.host == null ? name : "工作区 " + name);
            session.setContentDescription(s.target.host == null ? title : "会话 " + title
                    + (preview ? "，当前仍是" + surface.workspaceLabel(s.target.workspace) + " · " + s.target.title : ""));
        }
        Context c = getContext();
        if (getChildCount() == 0 || !model.actions.equals(next.actions) || draft != editor
                || (inApp && onHome != surface.chat())) {
            boolean refocus = editor != null && editor.hasFocus();
            removeAllViews();
            draft = editor;
            onHome = surface.chat();
            List<Action> actions = next.actions;
            if (inApp) {
                setBackground(editor == null ? null : shape(c, WHITE, 32, 0, 0));
                setElevation(editor == null ? 0 : dp(c,4));
                int inset = editor == null ? 0 : dp(c, 5);
                setPadding(inset, 0, inset, 0);
                if (editor == null && onHome) {
                    actions = new ArrayList<>(next.actions);
                    actions.remove(Action.MORE);
                    actions.add(Action.MORE);
                }
            }
            for (Action action : actions) {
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
                    if (inApp) {
                        if (key.getParent() != null) ((ViewGroup)key.getParent()).removeView(key);
                        if (editor == null) {
                            addView(new StageButton(key, action, next.mode == V5Toolbar.Mode.CALL),
                                    new LayoutParams(0, -1, 1));
                        } else {
                            StageButton.editorKey(key, action);
                            addView(key, dp(c, 44), dp(c, 44));
                        }
                    } else addView(key,dp(c,44),dp(c,44));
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
        v.setScaleType(ImageView.ScaleType.CENTER);
        boolean primary = primary(a);
        int inset = dp(c,3);
        Drawable circle = new android.graphics.drawable.InsetDrawable(shape(c,
                primary ? 0xff118462 : 0x00ffffff,20,0,0), inset);
        v.setBackground(new android.graphics.drawable.RippleDrawable(
                android.content.res.ColorStateList.valueOf(0x35218978), circle, shape(c,WHITE,22,0,0)));
        Glyph icon = new Glyph(a, false) {
            @Override public int getIntrinsicWidth() { return dp(c,20); }
            @Override public int getIntrinsicHeight() { return dp(c,20); }
        };
        v.setImageDrawable(icon);
        CompanionSession s = surface.s;
        String label;
        Runnable run;
        switch (a) {
            case START: case RESUME:
                label = a == Action.START ? "开始语音" : "继续语音";
                VoiceWarmup.onPress(v);
                run = surface::askVoice;
                break;
            case KEYBOARD: label = "键盘输入"; run = () -> surface.show(CompanionSurface.Page.CHAT_INPUT); break;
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
            case HANG_UP: label = "挂断"; run = () -> { s.hangup(); surface.collapse(); }; break;
            case CLOSE: label = "保留草稿并关闭"; run = surface::back; break;
            case SEND: case END_AND_SEND:
                label = a == Action.SEND ? "发送" : "挂断并发送";
                run = surface::sendDraft; break;
            default: label = "连接中"; run = () -> {};
        }
        v.setContentDescription(label);
        v.setOnClickListener(view -> {
            if (model.actions.contains(a) || (inApp && a == Action.MORE && surface.chat())) run.run();
        });
        return v;
    }

    private static boolean primary(Action a) {
        return a == Action.START || a == Action.SEND || a == Action.END_AND_SEND || a == Action.RESUME;
    }

    /** Vectors in a 20-unit viewport. Pressed state uses ripple only. */
    private static class Glyph extends Drawable {
        private final Paint pen = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Action action;
        private final boolean folder;
        Glyph(Action a, boolean folder) {
            action = a;
            this.folder = folder;
            pen.setStrokeWidth(1.75f);
            pen.setStyle(Paint.Style.STROKE);
            pen.setStrokeJoin(Paint.Join.ROUND);
            pen.setStrokeCap(Paint.Cap.ROUND);
            pen.setColor(primary(a) ? WHITE : a == Action.HANG_UP ? 0xffcd423b :
                    a == Action.INTERRUPT ? 0xff7051bb : GREEN);
        }
        @Override public void draw(Canvas c) {
            c.save();
            c.translate(getBounds().left,getBounds().top);
            c.scale(getBounds().width()/20f,getBounds().height()/20f);
            if (action == null) {
                c.drawRoundRect(1,5,19,17,3,3,pen);
                if (folder) c.drawLine(3,2,8,2,pen); else c.drawLine(8,11,12,11,pen);
            } else switch (action) {
                case KEYBOARD:
                    c.drawRoundRect(1,3,19,17,3,3,pen);
                    for (int i=4;i<=16;i+=3) { c.drawPoint(i,7,pen); c.drawPoint(i,10,pen); }
                    c.drawLine(7,13,13,13,pen); break;
                case MORE: case CONNECTING:
                    for (int i=4;i<=16;i+=6) c.drawCircle(i,10,1,pen); break;
                case SEND: case END_AND_SEND: case RESUME:
                    c.drawLine(10,3,10,17,pen); c.drawLine(4,9,10,3,pen); c.drawLine(16,9,10,3,pen); break;
                case HANG_UP:
                    Path path = new Path();
                    path.moveTo(1,13); path.cubicTo(1,4,19,4,19,13);
                    path.lineTo(15,14); path.lineTo(14,11); path.lineTo(6,11); path.lineTo(5,14);
                    path.close(); c.drawPath(path,pen); break;
                case INTERRUPT:
                    for (int i=-2;i<=2;i++) c.drawLine(10+i*4,2+Math.abs(i)*3,10+i*4,18-Math.abs(i)*3,pen);
                    break;
                case CLOSE: c.drawLine(4,4,16,16,pen); c.drawLine(4,16,16,4,pen); break;
                default:
                    c.drawRoundRect(7,1,13,12,3,3,pen);
                    c.drawArc(4,3,16,15,0,180,false,pen);
                    c.drawLine(10,15,10,19,pen);
                    if (action == Action.UNMUTE) c.drawLine(2,2,18,18,pen);
            }
            c.restore();
        }
        @Override public void setAlpha(int alpha) { pen.setAlpha(alpha); }
        @Override public void setColorFilter(ColorFilter filter) { pen.setColorFilter(filter); }
        @Override public int getOpacity() { return PixelFormat.TRANSLUCENT; }
    }
}
