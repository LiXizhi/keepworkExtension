package com.keepwork.mobile;

import android.content.Context;
import android.view.Gravity;
import android.widget.ImageButton;
import android.widget.ImageView;
import android.widget.LinearLayout;
import java.util.Collections;
import java.util.List;
import static com.keepwork.mobile.CompanionActions.*;
import static com.keepwork.mobile.CompanionPicker.dp;

/** One wrap-content row on both hosts. Never replace a pressed action with another action. */
@android.annotation.SuppressLint("ViewConstructor")
final class SurfaceFloatingPanel extends LinearLayout {
    private final CompanionSurface surface;
    private List<CompanionActions> actions = Collections.emptyList();
    private String call = "";
    private long selection = -1;
    private PhoneScreenService sharing;

    SurfaceFloatingPanel(Context c, CompanionSurface surface) {
        super(c);
        this.surface = surface;
        setOrientation(HORIZONTAL);
        setGravity(Gravity.CENTER);
        setBackground(CompanionPicker.shape(c, 0xfafefcff, 25, 0xffe7def9, 1));
        setPadding(dp(c, 3), 0, dp(c, 3), 0);
        setElevation(dp(c, 3));
        setBaselineAligned(false);
    }

    private List<CompanionActions> current(V5Toolbar model, PhoneScreenService active) {
        CompanionSession s = surface.s;
        return CompanionActions.row(model, active != null, s.showScreenPrompt(),
                !s.connecting && CompanionTextClient.supported());
    }

    void bind() {
        CompanionSession s = surface.s;
        PhoneScreenService active = PhoneScreenService.active();
        List<CompanionActions> next = current(surface.tools.model, active);
        if (!next.equals(actions) || sharing != active || !call.equals(s.voiceKey) || selection != s.selectionEpoch()) {
            removeAllViews();
            actions = next;
            sharing = active;
            call = s.voiceKey;
            selection = s.selectionEpoch();
            for (CompanionActions action : actions) addKey(action);
        }
        for (int i = 0; i < actions.size(); i++) {
            CompanionActions action = actions.get(i);
            ImageButton key = (ImageButton)getChildAt(i);
            String label = action.label;
            if (action == END && sharing != null) label = "结束语音并停止共享";
            if (action == MUTE && "buffering".equals(s.state)) label = "本机收音中，连接后发送。点按静音";
            if (!label.equals(key.getContentDescription())) {
                key.setContentDescription(label);
                key.setTooltipText(label);
            }
            boolean enabled = action != CONNECTING;
            if (action == START || action == RESUME || action == SCREEN)
                enabled &= !s.switching && !s.connecting && !s.waitingForReply();
            key.setEnabled(enabled);
            key.setAlpha(enabled ? 1f : .45f);
        }
    }

    private void addKey(CompanionActions action) {
        Context c = getContext();
        ImageButton key = new ImageButton(c);
        key.setStateListAnimator(null);
        key.setBackground(RiceUi.ripple(c, 0x00000000, 24));
        key.setScaleType(ImageView.ScaleType.CENTER_INSIDE);
        key.setPadding(0,0,0,0);
        int color = action == STOP_SCREEN ? 0xff007958 : action == END ? 0xff8557cb : RiceUi.PURPLE;
        key.setImageDrawable(CompanionIcons.icon(c, action.icon, 23, color));
        if (action == START || action == RESUME) VoiceWarmup.onPress(key);
        key.setOnClickListener(v -> {
            CompanionSession s = surface.s;
            if (v.getParent() != this || !isShown() || !surface.chat() || !call.equals(s.voiceKey)
                    || selection != s.selectionEpoch() || sharing != PhoneScreenService.active()
                    || !current(surface.tools.currentModel(), sharing).contains(action)) return;
            switch (action) {
                case START: case RESUME: surface.askVoice(); break;
                case MUTE: case UNMUTE:
                    if (s.calling() && !s.paused && s.muted == (action == UNMUTE))
                        s.voiceAction(VoiceSessionService.ACTION_TOGGLE_MUTE);
                    break;
                case DECLINE: s.dismissScreenPrompt(); break;
                case REVIEW: case SCREEN: surface.requestScreen(); break;
                case STOP_SCREEN: surface.stopScreen(sharing); break;
                case END: surface.endVoice(); break;
                default: break;
            }
        });
        addView(key,dp(c,48),dp(c,48));
    }
}
