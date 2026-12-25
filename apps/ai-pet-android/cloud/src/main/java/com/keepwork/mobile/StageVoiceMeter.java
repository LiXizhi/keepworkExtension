package com.keepwork.mobile;

import android.content.Context;
import android.view.Gravity;
import android.widget.Chronometer;

/** The duration is available on demand, only while the shortcut menu is open. */
final class StageVoiceMeter extends Chronometer {
    StageVoiceMeter(Context context) {
        super(context);
        setTextColor(RiceUi.GRAY);
        setTextSize(14);
        setGravity(Gravity.CENTER);
        setSingleLine();
        setVisibility(GONE);
    }

    void sync(CompanionSession session) {
        long base = session.calling() ? VoiceSessionService.startedAt(session.voiceKey) : 0;
        if (base == 0) {
            stop();
            setVisibility(GONE);
        } else if (getVisibility() != VISIBLE || base != getBase()) {
            setBase(base);
            setVisibility(VISIBLE);
            start();
        }
    }

    @Override protected void onDetachedFromWindow() {
        stop();
        super.onDetachedFromWindow();
    }
}
