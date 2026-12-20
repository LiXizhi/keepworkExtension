package com.keepwork.mobile;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.view.Gravity;
import android.view.View;
import android.widget.Chronometer;
import android.widget.LinearLayout;
import java.util.Arrays;
import static com.keepwork.mobile.CompanionPicker.dp;

/** Only the current, visible call's level history. Never opens the microphone. */
final class StageVoiceMeter extends LinearLayout {
    private final Chronometer clock;
    private final Wave wave;
    private String description = "";
    private long start;

    StageVoiceMeter(Context c) {
        super(c);
        setOrientation(VERTICAL);
        setGravity(Gravity.CENTER);
        wave = new Wave(c);
        addView(wave, new LayoutParams(dp(c, 190), 0, 1));
        clock = new Chronometer(c);
        clock.setTextColor(RiceUi.GRAY);
        clock.setTextSize(15);
        clock.setGravity(Gravity.CENTER);
        clock.setSingleLine();
        addView(clock, new LayoutParams(-1, -2));
        setVisibility(GONE);
    }

    void sync(CompanionSession s, boolean visible) {
        if (!visible || !s.calling()) {
            clock.stop();
            wave.bind("");
            setVisibility(GONE);
            description = "";
            start = 0;
            return;
        }
        setVisibility(VISIBLE);
        String status = s.paused ? "语音已暂停" : s.muted ? "已静音" :
                "buffering".equals(s.state) ? "本机收音中，连接后发送" :
                s.connecting ? "正在连接" : "speaking".equals(s.state) ? "正在说话" :
                "thinking".equals(s.state) ? "正在思考" : "listening".equals(s.state) ? "正在听" : "通话中";
        wave.bind(s.paused || s.muted ? "" : s.voiceKey);
        long base = VoiceSessionService.startedAt(s.voiceKey);
        if (start == base && description.equals(status)) return;
        description = status;
        start = base;
        clock.stop();
        if (base == 0) {
            clock.setFormat(null);
            clock.setText(status);
        } else {
            clock.setFormat(status + "  ·  %s");
            clock.setBase(base);
            clock.start();
        }
    }

    private static final class Wave extends View {
        private final Paint pen = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final float[] levels = new float[15];
        private String key = "";
        private long nextFrame;

        Wave(Context c) {
            super(c);
            pen.setColor(0xff9864ed);
            pen.setStrokeCap(Paint.Cap.ROUND);
            pen.setStrokeWidth(dp(c, 3));
        }

        void bind(String value) {
            if (key.equals(value)) return;
            key = value;
            nextFrame = 0;
            Arrays.fill(levels, 0);
            invalidate();
        }

        @Override protected void onDraw(Canvas canvas) {
            if (key.isEmpty()) return;
            long now = android.os.SystemClock.uptimeMillis();
            if (now >= nextFrame) {
                System.arraycopy(levels, 0, levels, 1, levels.length - 1);
                levels[0] = VoiceSessionService.level(key);
                nextFrame = now + 75;
            }
            float mid = getHeight() * .5f;
            float unit = getWidth() / (levels.length * 2f);
            for (int i = 1 - levels.length; i < levels.length; i++) {
                float x = getWidth() * .5f + unit * i;
                float h = levels[Math.abs(i)] * mid * .9f;
                pen.setAlpha(255 - Math.abs(i) * 9);
                canvas.drawLine(x, mid - h, x, mid + h, pen);
            }
            postInvalidateDelayed(nextFrame - now);
        }
    }
}
