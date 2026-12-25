package com.keepwork.mobile;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.ColorFilter;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.drawable.Drawable;

/** Small companion controls share the same 24-unit grid and stroke as RiceUi. */
final class CompanionIcons extends Drawable {
    private final Paint pen = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path outline = new Path(), fill = new Path();
    private final int size;

    static Drawable icon(Context c, String name, int sizeDp, int color) {
        switch (name) {
            case "screen": case "stopShare": case "stop": case "play":
            case "night": case "stopOverlay":
            case "work": case "location": case "personSwap": case "focus":
            case "record": case "bubble": case "expand": case "shrink": case "send":
                return new CompanionIcons(name, PhoneUi.dp(c, sizeDp), color);
            case "profile": return RiceUi.icon(c, "user", sizeDp, color);
            default: return RiceUi.icon(c, name, sizeDp, color);
        }
    }

    private CompanionIcons(String name, int size, int color) {
        this.size = size;
        setBounds(0, 0, size, size);
        pen.setColor(color);
        pen.setStrokeWidth(1.8f);
        pen.setStrokeCap(Paint.Cap.ROUND);
        pen.setStrokeJoin(Paint.Join.ROUND);
        switch (name) {
            case "night":
                outline.moveTo(20.8f, 14);
                outline.cubicTo(13, 17, 7, 10, 10.5f, 3);
                outline.cubicTo(0, 5, 1, 21, 12, 21);
                outline.quadTo(19, 21, 20.8f, 14);
                break;
            case "stopOverlay":
                line(6, 16, 2, 16, 2, 3, 16, 3, 16, 6);
                outline.addRoundRect(9, 9, 22, 21, 2, 2, Path.Direction.CW);
                line(13.5f, 13, 17.5f, 17);
                line(13.5f, 17, 17.5f, 13);
                break;
            case "screen":
            case "stopShare":
                outline.addRoundRect(2.5f, 3.5f, 21.5f, 17, 2.5f, 2.5f, Path.Direction.CW);
                line(12, 17, 12, 20.5f);
                line(8, 20.5f, 16, 20.5f);
                if ("screen".equals(name)) {
                    line(12, 14, 12, 6.5f);
                    line(8.7f, 9.8f, 12, 6.5f, 15.3f, 9.8f);
                } else fill.addRoundRect(9, 7.25f, 15, 13.25f, 1, 1, Path.Direction.CW);
                break;
            case "stop":
                fill.addRoundRect(5, 5, 19, 19, 3, 3, Path.Direction.CW);
                break;
            case "play":
                fill.moveTo(6, 5);
                fill.quadTo(6, 3, 8, 4);
                fill.lineTo(20, 11);
                fill.quadTo(21.5f, 12, 20, 13);
                fill.lineTo(8, 20);
                fill.quadTo(6, 21, 6, 19);
                fill.close();
                break;
            case "work":
                outline.addRoundRect(2.5f, 6.5f, 21.5f, 20.5f, 2.5f, 2.5f, Path.Direction.CW);
                line(8, 6.5f, 8, 5);
                outline.quadTo(8, 3, 10, 3);
                outline.lineTo(14, 3);
                outline.quadTo(16, 3, 16, 5);
                outline.lineTo(16, 6.5f);
                outline.moveTo(2.5f, 11);
                outline.quadTo(12, 15, 21.5f, 11);
                line(12, 12, 12, 15);
                break;
            case "location":
                line(2.5f, 5.5f, 9, 3, 15, 5.5f, 21.5f, 3, 21.5f, 18.5f, 15, 21, 9, 18.5f, 2.5f, 21);
                outline.close();
                line(9, 3, 9, 18.5f);
                line(15, 5.5f, 15, 21);
                break;
            case "personSwap":
                outline.addCircle(8, 7.5f, 3.6f, Path.Direction.CW);
                outline.moveTo(2, 19.5f);
                outline.cubicTo(2, 15, 7, 12.5f, 11.5f, 14.5f);
                line(14, 9, 21.5f, 9);
                line(18.5f, 6, 21.5f, 9, 18.5f, 12);
                line(22, 17.5f, 14.5f, 17.5f);
                line(17.5f, 14.5f, 14.5f, 17.5f, 17.5f, 20.5f);
                break;
            case "focus":
                outline.addCircle(12, 13.5f, 7.8f, Path.Direction.CW);
                line(9.5f, 2.5f, 14.5f, 2.5f);
                line(12, 2.5f, 12, 5.7f);
                line(18, 8, 20, 6);
                line(12, 13.5f, 15, 10);
                break;
            case "record":
            case "bubble":
                outline.moveTo(12, 3);
                outline.cubicTo(6, 3, 2.5f, 6.5f, 2.5f, 11);
                outline.quadTo(2.5f, 15.5f, 6.5f, 17.5f);
                outline.lineTo(5.5f, 21);
                outline.lineTo(11, 19);
                outline.cubicTo(18, 19, 21.5f, 16, 21.5f, 11);
                outline.cubicTo(21.5f, 6.5f, 18, 3, 12, 3);
                if ("record".equals(name)) {
                    line(8, 9.5f, 16, 9.5f);
                    line(8, 13, 13.5f, 13);
                } else {
                    line(8, 10, 8, 12);
                    line(12, 7.5f, 12, 14.5f);
                    line(16, 9.5f, 16, 12.5f);
                }
                break;
            case "expand":
            case "shrink":
                line(20, 4, 14, 10);
                line(4, 20, 10, 14);
                if ("expand".equals(name)) {
                    line(15, 4, 20, 4, 20, 9);
                    line(9, 20, 4, 20, 4, 15);
                } else {
                    line(19, 10, 14, 10, 14, 5);
                    line(5, 14, 10, 14, 10, 19);
                }
                break;
            case "send":
                line(3, 10, 21, 3, 14, 21, 10.5f, 13.5f);
                outline.close();
                line(10.5f, 13.5f, 21, 3);
                break;
        }
    }

    private void line(float x, float y, float... next) {
        outline.moveTo(x, y);
        for (int i = 0; i < next.length; i += 2) outline.lineTo(next[i], next[i + 1]);
    }

    @Override public void draw(Canvas canvas) {
        Rect b = getBounds();
        int save = canvas.save();
        canvas.translate(b.left, b.top);
        canvas.scale(b.width() / 24f, b.height() / 24f);
        pen.setStyle(Paint.Style.STROKE);
        canvas.drawPath(outline, pen);
        pen.setStyle(Paint.Style.FILL);
        canvas.drawPath(fill, pen);
        canvas.restoreToCount(save);
    }

    @Override public int getIntrinsicHeight() { return size; }
    @Override public int getIntrinsicWidth() { return size; }
    @Override public int getOpacity() { return PixelFormat.TRANSLUCENT; }
    @Override public void setColorFilter(ColorFilter filter) { pen.setColorFilter(filter); invalidateSelf(); }
    @Override public void setAlpha(int alpha) { pen.setAlpha(alpha); invalidateSelf(); }
}
