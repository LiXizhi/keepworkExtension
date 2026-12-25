package com.keepwork.mobile;

import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.view.View;
import android.widget.Button;

/** Font-independent, outlined expressions. The host owns gestures and permission checks. */
final class CompanionMark extends View {
    private static final int IRIS = 0xff8145dd, AMBER = 0xffee8d12, CORAL = 0xffff6556;
    private static final int MINT = 0xff13b38d, JADE = 0xff0a906c, SLATE = 0xff736c8f;
    private final Paint pen = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path path = new Path();
    private final float scale;
    private CompanionSignal current;

    CompanionMark(Context c) { this(c, 1f); }

    CompanionMark(Context c, float scale) {
        super(c);
        this.scale = scale;
        pen.setStrokeCap(Paint.Cap.ROUND);
        pen.setStrokeJoin(Paint.Join.ROUND);
    }

    static CompanionSignal signal(CompanionSurface surface) {
        CompanionSession s = surface.s;
        if (s.calling()) {
            return CompanionSignal.voice(s.state, s.connecting, s.paused, s.muted, s.showScreenPrompt());
        }
        if (surface.speakingReply()) return CompanionSignal.SPEAK;
        return CompanionSignal.idle(s.resumeRequested, s.waitingForReply() || s.switching, surface.hasAttention());
    }

    static String label(CompanionSignal signal) { return signal.label; }

    void setSignal(CompanionSignal next) {
        if (current == next) return;
        current = next;
        setContentDescription(label(next));
        invalidate();
    }

    @Override public CharSequence getAccessibilityClassName() {
        return isClickable() ? Button.class.getName() : super.getAccessibilityClassName();
    }

    @Override protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        if (current == CompanionSignal.IDLE && ValueAnimator.areAnimatorsEnabled()) {
            setScaleX(.9f);
            setScaleY(.9f);
            animate().scaleX(1f).scaleY(1f).setDuration(210).start();
        }
    }

    @Override protected void onDetachedFromWindow() {
        animate().cancel();
        setScaleX(1f);
        setScaleY(1f);
        super.onDetachedFromWindow();
    }

    @Override protected void onDraw(Canvas c) {
        super.onDraw(c);
        if (current == null) return;
        int save = c.save();
        float unit = Math.min(getWidth(), getHeight()) * scale * (isPressed() ? .93f : 1f) / 48f;
        c.translate(getWidth() * .5f, getHeight() * .5f);
        c.scale(unit, unit);
        c.translate(-24, -24);
        path.rewind();
        switch (current) {
            case IDLE: case SPEAK:
                bubble(c);
                break;
            case LISTEN: case BUFFERING:
                // Local buffering is not ready for a live conversation yet.
                path.moveTo(10, 20);
                path.quadTo(20, 20, 20, 34);
                path.moveTo(14, 8);
                path.quadTo(34, 9, 34, 34);
                sticker(c, current == CompanionSignal.LISTEN ? MINT : AMBER, 5.4f);
                break;
            case THINK:
                dot(c, 8, 35, 3.4f, IRIS);
                dot(c, 19, 24, 5, IRIS);
                dot(c, 35, 13, 7.4f, IRIS);
                break;
            case ASK:
                path.moveTo(13, 15);
                path.cubicTo(13, 3, 35, 2, 35, 14);
                path.cubicTo(35, 22.5f, 24, 22, 24, 29);
                sticker(c, AMBER, 6.5f);
                dot(c, 24, 40, 3.6f, AMBER);
                break;
            case ALERT:
                line(25, 7, 20, 27);
                sticker(c, CORAL, 8);
                dot(c, 17.5f, 39, 4.5f, CORAL);
                path.rewind();
                line(35, 18, 40, 14);
                line(34, 26, 40, 27);
                sticker(c, CORAL, 3.5f);
                break;
            case MUTED:
                path.moveTo(18, 18);
                path.lineTo(18, 21);
                path.quadTo(18, 29, 27, 26);
                path.moveTo(20, 8);
                path.cubicTo(22, 4, 30, 5, 30, 12);
                path.lineTo(30, 17);
                path.moveTo(11, 20);
                path.cubicTo(11, 31, 23, 38, 33, 29);
                line(37, 20, 37, 22);
                line(24, 33, 24, 41);
                line(18, 41, 30, 41);
                line(7, 7, 41, 41);
                sticker(c, SLATE, 4);
                break;
            case PAUSE:
                line(16, 11, 16, 37);
                line(32, 11, 32, 37);
                sticker(c, AMBER, 8);
                break;
            case CONNECTING:
                path.addArc(8, 8, 40, 40, -50, 270);
                sticker(c, SLATE, 5);
                break;
            case SHARE:
                c.drawRoundRect(1, 3, 47, 39, 9, 9, fill(Color.WHITE));
                c.drawRoundRect(4, 6, 44, 36, 6, 6, fill(JADE));
                line(24, 29, 24, 13);
                line(17, 20, 24, 13);
                path.lineTo(31, 20);
                c.drawPath(path, stroke(Color.WHITE, 4));
                path.rewind();
                line(17, 42, 31, 42);
                sticker(c, JADE, 3.5f);
                break;
        }
        c.restoreToCount(save);
    }

    private void bubble(Canvas c) {
        c.rotate(-9, 24, 24);
        path.moveTo(24, 6);
        path.cubicTo(12, 6, 4, 12, 4, 21.5f);
        path.quadTo(4, 31, 15, 35);
        path.lineTo(12, 42);
        path.lineTo(23, 37);
        path.cubicTo(36, 37, 44, 31, 44, 21.5f);
        path.cubicTo(44, 12, 36, 6, 24, 6);
        path.close();
        if (current == CompanionSignal.IDLE) {
            c.drawPath(path, fill(Color.WHITE));
            sticker(c, IRIS, 3);
            path.rewind();
            line(15, 18, 17, 25);
            line(24, 15, 24, 26);
            line(33, 18, 31, 25);
            c.drawPath(path, stroke(IRIS, 4));
        } else {
            c.drawPath(path, stroke(Color.WHITE, 5));
            c.drawPath(path, fill(IRIS));
            for (int x = 15; x <= 33; x += 9) c.drawCircle(x, 21.5f, 2.6f, fill(Color.WHITE));
        }
    }

    private void dot(Canvas c, float x, float y, float r, int color) {
        c.drawCircle(x, y, r + 2, fill(Color.WHITE));
        c.drawCircle(x, y, r, fill(color));
    }

    private void line(float x, float y, float endX, float endY) {
        path.moveTo(x, y);
        path.lineTo(endX, endY);
    }

    private void sticker(Canvas c, int color, float width) {
        c.drawPath(path, stroke(Color.WHITE, width + 5));
        c.drawPath(path, stroke(color, width));
    }

    private Paint fill(int color) {
        pen.setStyle(Paint.Style.FILL);
        pen.setColor(color);
        return pen;
    }

    private Paint stroke(int color, float width) {
        pen.setStyle(Paint.Style.STROKE);
        pen.setStrokeWidth(width);
        pen.setColor(color);
        return pen;
    }
}
