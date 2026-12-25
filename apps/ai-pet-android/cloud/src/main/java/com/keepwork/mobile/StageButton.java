package com.keepwork.mobile;

import android.content.Context;
import android.widget.ImageButton;
import android.widget.ImageView;
import static com.keepwork.mobile.V5Toolbar.Action;

/** Icons for the keyboard, expanded idle shortcuts and compact secondary pages. */
final class StageButton {
    private StageButton() {}

    static void style(ImageButton key, Action action) {
        Context c = key.getContext();
        String icon;
        switch (action) {
            case START: icon = "bubble"; break;
            case RESUME: icon = "play"; break;
            case MUTE: icon = "mic"; break;
            case UNMUTE: icon = "mute"; break;
            case INTERRUPT: icon = "voice"; break;
            case HANG_UP: icon = "stop"; break;
            case KEYBOARD: icon = "keyboard"; break;
            case CLOSE: icon = "close"; break;
            case SEND: case END_AND_SEND: icon = "send"; break;
            default: icon = "more";
        }
        boolean send = action == Action.SEND || action == Action.END_AND_SEND;
        key.setBackground(RiceUi.ripple(c, send ? RiceUi.PURPLE : 0x00000000, 24));
        key.setImageDrawable(CompanionIcons.icon(c, icon, 22, send ? 0xffffffff : RiceUi.PURPLE));
        key.setScaleType(ImageView.ScaleType.CENTER_INSIDE);
        key.setPadding(0, 0, 0, 0);
    }
}
