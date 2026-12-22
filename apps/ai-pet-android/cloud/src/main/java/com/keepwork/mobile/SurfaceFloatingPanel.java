package com.keepwork.mobile;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.RippleDrawable;
import android.view.Gravity;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.TextView;
import static com.keepwork.mobile.CompanionPicker.dp;
import static com.keepwork.mobile.CompanionPicker.shape;
import static com.keepwork.mobile.CompanionPicker.text;
import static com.keepwork.mobile.V5Toolbar.Action;

/** Compact call HUD. It owns no audio, authorizations or session state. */
@android.annotation.SuppressLint("ViewConstructor") // Built in code with a live session or action.
final class SurfaceFloatingPanel extends LinearLayout {
    private static final int INK = 0xff201e2c, IRIS = 0xff6843c8;
    private final CompanionSurface surface;
    private final TextView status, voice, stop, invite;
    private final ImageButton hangup, share;
    private final Drawable voiceIcon;
    private PhoneScreenService sharing;
    private String call;
    private long selection;
    private Action voiceAction;

    SurfaceFloatingPanel(Context c, CompanionSurface surface) {
        super(c);
        this.surface = surface;
        setOrientation(VERTICAL);
        setPadding(d(10),d(5),d(10),d(10));
        setBackground(shape(c,0xfcfdfbff,24,0xffe3dcfa,1));
        LinearLayout header = new LinearLayout(c);
        header.setGravity(Gravity.CENTER_VERTICAL);
        addView(header,-1,-2);
        status = text(c,"",13,INK,true);
        voiceIcon = RiceUi.icon(c,"voice",19,IRIS);
        status.setCompoundDrawables(voiceIcon,null,null,null);
        status.setCompoundDrawablePadding(d(6));
        status.setPadding(d(4),0,0,0);
        header.addView(status,new LayoutParams(0,-2,1));
        voice = action("",IRIS,0x00ffffff);
        voice.setOnClickListener(v -> {
            if (!validCall() || !surface.tools.model.actions.contains(voiceAction)) return;
            if (voiceAction == Action.RESUME) surface.askVoice();
            else surface.s.voiceAction(VoiceSessionService.ACTION_TOGGLE_MUTE);
        });
        header.addView(voice,-2,-2);
        share = icon("monitor","开始看屏",IRIS,0x00ffffff);
        share.setOnClickListener(v -> requestScreen(false));
        header.addView(share,d(44),d(44));
        // Keep the requested action in the same always-visible row as the
        // monitor icon. The separate bubble window can be clipped or scrolled.
        invite = action("看手机屏幕",0xffffffff,IRIS);
        invite.setVisibility(GONE);
        invite.setSingleLine(true);
        invite.setPadding(d(6),0,d(6),0);
        surface.buttonRole(invite,() -> requestScreen(true));
        header.addView(invite,-2,-2);
        ImageButton more = icon("more","更多",INK,0x00ffffff);
        more.setOnClickListener(v -> surface.show(CompanionSurface.Page.MORE));
        header.addView(more,d(44),d(44));

        LinearLayout row = new LinearLayout(c);
        row.setGravity(Gravity.CENTER_VERTICAL);
        addView(row,-1,-2);
        TextView home = action("返回应用",IRIS,0xffece5ff);
        home.setOnClickListener(v -> surface.returnToApp());
        row.addView(home,new LayoutParams(0,-2,1));
        stop = action("停止共享",0xffbe243b,0xffffe1e6);
        stop.setOnClickListener(v -> {
            if (sharing != null) surface.stopScreen(sharing);
            else if (validCall() && surface.tools.model.actions.contains(Action.INTERRUPT))
                surface.s.voiceAction(VoiceSessionService.ACTION_BARGE_IN);
        });
        LayoutParams middle = new LayoutParams(0,-2,1);
        middle.setMarginStart(d(7));
        row.addView(stop,middle);
        hangup = icon("phone","挂断",0xffffffff,0xffff5367);
        hangup.setOnClickListener(v -> {
            if (!validCall()) return;
            surface.s.hangup();
            surface.collapse();
        });
        LayoutParams end = new LayoutParams(d(44),d(44));
        end.setMarginStart(d(7));
        row.addView(hangup,end);
    }

    private int d(int n) { return dp(getContext(),n); }

    private RippleDrawable buttonShape(int color) {
        return new RippleDrawable(ColorStateList.valueOf(0x288960ef),
                shape(getContext(),color,22,0,0),shape(getContext(),0xffffffff,22,0,0));
    }

    private TextView action(String title, int foreground, int background) {
        TextView key = text(getContext(),title,14,foreground,true);
        key.setMinHeight(d(44));
        key.setMinWidth(d(44));
        key.setGravity(Gravity.CENTER);
        key.setBackground(buttonShape(background));
        return key;
    }

    private ImageButton icon(String name, String label, int color, int fill) {
        ImageButton key = new ImageButton(getContext());
        key.setPadding(d(10),d(10),d(10),d(10));
        key.setBackground(buttonShape(fill));
        key.setImageDrawable(RiceUi.icon(getContext(),name,24,color));
        key.setContentDescription(label);
        return key;
    }

    private boolean validCall() {
        return surface.s.calling() && surface.s.voiceKey.equals(call);
    }

    private void requestScreen(boolean prompted) {
        if (!isAttachedToWindow() || !surface.chat() || !validCall()
                || surface.s.selectionEpoch() != selection || PhoneScreenService.active() != null
                || prompted != surface.s.showScreenPrompt()) return;
        surface.requestScreen();
    }

    void bind() {
        CompanionSession s = surface.s;
        call = s.voiceKey;
        selection = s.selectionEpoch();
        sharing = PhoneScreenService.active();
        V5Toolbar bar = surface.tools.model;
        String state = !s.calling() ? "未开麦" : s.paused ? "语音已暂停" :
                s.muted ? "已静音" : s.connecting ? "连接中" : "通话中";
        status.setText(sharing == null ? state : getContext().getString(R.string.call_sharing, state));
        voiceAction = s.paused ? Action.RESUME : s.muted ? Action.UNMUTE : Action.MUTE;
        voice.setVisibility(s.calling() && bar.enabled(voiceAction,s.switching,s.connecting,s.waitingForReply())
                ? VISIBLE : GONE);
        voice.setText(s.paused ? "继续" : s.muted ? "开麦" : "静音");
        boolean prompted = s.showScreenPrompt();
        if (prompted != (invite.getVisibility() == VISIBLE)) {
            invite.setVisibility(prompted ? VISIBLE : GONE);
            status.setCompoundDrawables(prompted ? null : voiceIcon,null,null,null);
        }
        share.setVisibility(!prompted && sharing == null && s.calling() && !s.paused && !s.connecting
                && CompanionTextClient.supported() ? VISIBLE : GONE);
        stop.setText(sharing == null ? "打断" : "停止共享");
        stop.setVisibility(sharing != null || bar.actions.contains(Action.INTERRUPT) ? VISIBLE : GONE);
        hangup.setVisibility(s.calling() ? VISIBLE : GONE);
    }
}
