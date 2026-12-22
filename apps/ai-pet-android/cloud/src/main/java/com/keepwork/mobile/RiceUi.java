package com.keepwork.mobile;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.*;
import android.graphics.drawable.*;
import android.view.Gravity;
import android.view.View;
import android.widget.*;
import static com.keepwork.mobile.PhoneUi.dp;

/** Shared, density-independent navigation components for the Android companion. */
final class RiceUi {
    static final int PAPER = 0xfffaf8ff, INK = 0xff201e2c, PURPLE = 0xff7141d5;
    static final int GRAY = 0xff686575, LILAC = 0xffeee7ff;
    private RiceUi() {}

    static Drawable sky() {
        return new GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM,
                new int[]{PAPER, 0xffefe6ff, 0xfff5edff, PAPER});
    }

    static Drawable ripple(Context c, int fill, int radius) {
        return new RippleDrawable(ColorStateList.valueOf(0x238360ec),
                PhoneUi.surface(c, fill, radius, false), PhoneUi.surface(c, Color.WHITE, radius, false));
    }

    static LinearLayout bar(Context c) {
        LinearLayout bar = new LinearLayout(c);
        bar.setGravity(Gravity.CENTER);
        PhoneUi.pad(bar, 18, c.getResources().getConfiguration().screenHeightDp < 500 ? 2 : 10);
        return bar;
    }

    static TextView title(Context c, String label) {
        TextView t = PhoneUi.text(c, label, 22, INK, true);
        t.setTypeface(Typeface.DEFAULT_BOLD);
        t.setGravity(Gravity.CENTER);
        t.setMaxLines(2);
        if (android.os.Build.VERSION.SDK_INT >= 28) t.setAccessibilityHeading(true);
        return t;
    }

    static ImageButton circle(Context c, String glyph, String label, Runnable click) {
        ImageButton v = new ImageButton(c);
        v.setContentDescription(label);
        v.setImageDrawable(icon(c, glyph, "account".equals(glyph) ? 46 : 24, INK));
        v.setScaleType(ImageView.ScaleType.CENTER);
        v.setPadding(0,0,0,0);
        v.setStateListAnimator(null);
        v.setElevation(dp(c, 2));
        v.setBackground(ripple(c, 0xfaffffff, 30));
        v.setLayoutParams(new LinearLayout.LayoutParams(dp(c, 48), dp(c, 48)));
        v.setOnClickListener(x -> click.run());
        return v;
    }

    static Drawable icon(Context c, String name, int sizeDp, int color) {
        return new Icon(name, dp(c, sizeDp), color);
    }

    private static final class Icon extends Drawable {
        private final Paint pen = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final String name;
        private final int size;
        private final Path path = new Path();

        Icon(String name, int size, int color) {
            this.name = name;
            this.size = size;
            pen.setColor(color);
            pen.setStyle(Paint.Style.STROKE);
            pen.setStrokeWidth(1.75f);
            pen.setStrokeCap(Paint.Cap.ROUND);
            pen.setStrokeJoin(Paint.Join.ROUND);
            setBounds(0, 0, size, size);
        }

        private void stroke(Canvas c, float... points) {
            path.rewind();
            path.moveTo(points[0],points[1]);
            for (int i=2; i<points.length; i+=2) path.lineTo(points[i],points[i+1]);
            c.drawPath(path, pen);
        }
        private void box(Canvas c, float l, float t, float r, float b, float radius) {
            c.drawRoundRect(l,t,r,b,radius,radius,pen);
        }

        @Override public void draw(Canvas c) {
            Rect b = getBounds();
            int saved = c.save();
            c.translate(b.left, b.top);
            c.scale(b.width()/24f, b.height()/24f);
            switch(name) {
                case "home":
                    stroke(c,2,11,12,2.5f,22,11); stroke(c,4.5f,9,4.5f,21,9.5f,21,9.5f,14,14.5f,14,14.5f,21,19.5f,21,19.5f,9); break;
                case "base":
                    stroke(c,12,8,12,2,18,4.5f,12,6);
                    stroke(c,2,20.5f,12,8,22,20.5f,2,20.5f); stroke(c,8,20,12,14,16,20); break;
                case "city":
                    c.drawCircle(17,5,2.3f,pen);
                    stroke(c,1.5f,20,9.5f,6,17.5f,20,1.5f,20);
                    stroke(c,14,14,17,10,22.5f,20,17.5f,20); stroke(c,7,11,9,12,11,10.5f); break;
                case "account":
                    path.rewind();
                    path.addCircle(12,12,12,Path.Direction.CW);
                    c.clipPath(path);
                    c.drawColor(0xfffaf2e6);
                    pen.setStyle(Paint.Style.FILL);
                    pen.setColor(0xffffaf80);
                    c.drawCircle(16.7f,7,3.1f,pen);
                    pen.setColor(0xffb5d7ca);
                    stroke(c,0,14,4,10,10,13,17,10,21,12,24,11,24,25,0,25);
                    pen.setColor(0xff6da99c);
                    stroke(c,0,14,4,13,7,10,15,17,20,14,24,13,24,25,0,25);
                    pen.setColor(0xff477c73);
                    stroke(c,0,16,7,19,13,16,17,17,21,15,24,16,24,25,0,25);
                    break;
                case "back": stroke(c,15,4,7,12,15,20); break;
                case "chevron": stroke(c,9,5,16,12,9,19); break;
                case "down": stroke(c,5,9,12,16,19,9); break;
                case "check": stroke(c,4,12,10,18,20,6); break;
                case "close": stroke(c,5,5,19,19); stroke(c,19,5,5,19); break;
                case "history":
                    c.drawArc(3,3,21,21,-147,293,false,pen);
                    stroke(c,2.5f,3.5f,2.5f,9,8,9); stroke(c,12,7,12,12,15.5f,14.5f); break;
                case "monitor":
                    box(c,2,3,22,17,2); stroke(c,12,17,12,21); stroke(c,7,21,17,21); break;
                case "folder": stroke(c,2,9,2,5,9,5,12,8,22,8,22,20,2,20,2,9,22,9); break;
                case "file": stroke(c,5,2,14,2,19,7,19,22,5,22,5,2); stroke(c,14,2,14,8,19,8); stroke(c,8,13,16,13); stroke(c,8,17,13,17); break;
                case "chat":
                    box(c,2,4,21,18,6); stroke(c,7,18,5,22,12,18);
                    c.drawPoints(new float[]{7,11,11.5f,11,16,11},pen); break;
                case "globe":
                    c.drawCircle(12,12,9.5f,pen); c.drawOval(8,2.5f,16,21.5f,pen); stroke(c,3,12,21,12); break;
                case "search":
                    c.drawCircle(10,10,7,pen); stroke(c,15,15,21,21); break;
                case "mic": case "mute":
                    box(c,8.5f,2,15.5f,14,4); c.drawArc(5,4,19,18,0,180,false,pen);
                    stroke(c,12,18,12,22); stroke(c,9,22,15,22);
                    if ("mute".equals(name)) stroke(c,2,2,22,22);
                    break;
                case "voice": case "sound":
                    stroke(c,3,10,3,14); stroke(c,7.5f,6,7.5f,18); stroke(c,12,3,12,21);
                    stroke(c,16.5f,7,16.5f,17); stroke(c,21,10,21,14); break;
                case "overlay": box(c,2,3,16,16,2.5f); box(c,9,9,22,21,2.5f); break;
                case "user":
                    c.drawCircle(12,7,4.2f,pen); c.drawArc(3,13,21,28,180,180,false,pen);
                    stroke(c,3,20.5f,21,20.5f); break;
                case "photo":
                    box(c,2,3,22,21,3); c.drawCircle(8,9,2,pen); stroke(c,3,18,8,14,11,17,17,11,22,16); break;
                case "info":
                    c.drawCircle(12,12,9.5f,pen); stroke(c,12,11,12,17); c.drawPoint(12,7,pen); break;
                case "keyboard":
                    box(c,1.5f,5,22.5f,19,2.5f);
                    for (int x=5;x<=19;x+=3) { c.drawPoint(x,9,pen); c.drawPoint(x,12,pen); }
                    stroke(c,8,15.5f,16,15.5f); break;
                case "phone":
                    path.rewind(); path.moveTo(2,15); path.cubicTo(2,7,22,7,22,15);
                    path.lineTo(17,16); path.lineTo(16,13); path.lineTo(8,13); path.lineTo(7,16);
                    path.close(); pen.setStyle(Paint.Style.FILL_AND_STROKE); c.drawPath(path,pen); break;
                case "arrow": stroke(c,12,21,12,4); stroke(c,5,11,12,4,19,11); break;
                case "tools":
                    stroke(c,10,3,12,10,19,12,12,14,10,21,8,14,1,12,8,10,10,3);
                    stroke(c,19,2,19,8); stroke(c,16,5,22,5); break;
                case "settings":
                    stroke(c,3,7,8,7); stroke(c,13,7,21,7); c.drawCircle(10.5f,7,2.5f,pen);
                    stroke(c,3,17,12,17); stroke(c,17,17,21,17); c.drawCircle(14.5f,17,2.5f,pen); break;
                case "more":
                default: pen.setStrokeWidth(3.5f); c.drawPoints(new float[]{5,12,12,12,19,12},pen);
            }
            c.restoreToCount(saved);
        }
        @Override public int getIntrinsicWidth() { return size; }
        @Override public int getIntrinsicHeight() { return size; }
        @Override public int getOpacity() { return PixelFormat.TRANSLUCENT; }
        @Override public void setAlpha(int a) { pen.setAlpha(a); invalidateSelf(); }
        @Override public void setColorFilter(ColorFilter filter) { pen.setColorFilter(filter); invalidateSelf(); }
    }
}
