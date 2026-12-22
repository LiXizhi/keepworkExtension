package com.keepwork.mobile;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.Typeface;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import static com.keepwork.mobile.CompanionNavigation.*;
import static com.keepwork.mobile.PhoneUi.dp;
import static com.keepwork.mobile.PhoneUi.pad;
import static com.keepwork.mobile.PhoneUi.text;
import static com.keepwork.mobile.RiceUi.*;

/** Persistent destinations share a single activity, session and set of system insets. */
final class CompanionTabs extends LinearLayout {
    private static final int[] PAGES = {HOME, BASE, CITY};
    private static final String[] LABELS = {"小家", "基地", "山城"};
    private static final String[] ICONS = {"home", "base", "city"};
    private final boolean compact;

    CompanionTabs(MainActivity owner) {
        super(owner);
        compact = getResources().getConfiguration().screenHeightDp < 500;
        setGravity(Gravity.CENTER);
        setBackgroundColor(Color.WHITE);
        setElevation(dp(owner, 5));
        setBaselineAligned(false);
        pad(this, 12, compact ? 2 : 6);
        for (int i = 0; i < PAGES.length; i++) {
            int page = PAGES[i];
            TextView item = text(owner, LABELS[i], 13, GRAY, false);
            item.setGravity(Gravity.CENTER);
            item.setSingleLine();
            item.setMinHeight(dp(owner, compact ? 48 : 56));
            item.setCompoundDrawablePadding(dp(owner, compact ? 8 : 3));
            item.setOnClickListener(v -> {
                if (!v.isSelected()) owner.selectPage(page);
            });
            LayoutParams slot = new LayoutParams(0, -2, 1);
            slot.setMargins(dp(owner, 4), 0, dp(owner, 4), 0);
            addView(item, slot);
        }
    }

    void select(int page) {
        for (int i = 0; i < PAGES.length; i++) {
            TextView item = (TextView) getChildAt(i);
            boolean chosen = PAGES[i] == page;
            if (item.getBackground() != null && item.isSelected() == chosen) continue;
            item.setSelected(chosen);
            int tint = chosen ? PURPLE : GRAY;
            item.setTextColor(tint);
            item.setTypeface(chosen ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
            item.setBackground(ripple(getContext(), chosen ? LILAC : Color.TRANSPARENT, 22));
            android.graphics.drawable.Drawable glyph = icon(getContext(), ICONS[i], 23, tint);
            item.setCompoundDrawablesRelative(compact ? glyph : null, compact ? null : glyph, null, null);
        }
    }

    View destination(int page) {
        Context c = getContext();
        ScrollView scroll = new ScrollView(c);
        scroll.setFillViewport(true);
        scroll.setBackground(sky());
        LinearLayout body = new LinearLayout(c);
        body.setOrientation(VERTICAL);
        body.setGravity(Gravity.CENTER);
        pad(body, 20, 12);
        scroll.addView(body);
        body.addView(new Landscape(c, page == CITY), new LayoutParams(-1, dp(c, compact ? 126 : 180)));
        TextView heading = title(c, page == CITY ? "山城" : "基地");
        pad(heading, 0, 8);
        body.addView(heading);
        TextView note = text(c, "敬请期待", 15, GRAY, false);
        note.setGravity(Gravity.CENTER);
        body.addView(note);
        return scroll;
    }

    /** Small, density-independent illustrations for the two unopened destinations. */
    private static final class Landscape extends View {
        private final boolean city;
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path path = new Path();

        Landscape(Context context, boolean city) {
            super(context);
            this.city = city;
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        }

        private void fill(Canvas canvas, int color, float... xy) {
            path.rewind();
            path.moveTo(xy[0], xy[1]);
            for (int i = 2; i < xy.length; i += 2) path.lineTo(xy[i], xy[i + 1]);
            path.close();
            paint.setColor(color);
            canvas.drawPath(path, paint);
        }

        @Override protected void onDraw(Canvas canvas) {
            float scale = Math.min(getWidth() / 264f, getHeight() / 180f);
            canvas.translate((getWidth() - 264 * scale)/2, (getHeight() - 180 * scale)/2);
            canvas.scale(scale, scale);
            paint.setColor(0xffe2d8fc);
            canvas.drawCircle(132, 92, 76, paint);
            paint.setColor(0xffffb68c);
            canvas.drawCircle(city ? 166 : 104, 65, 22, paint);
            paint.setColor(0xfffcfaff);
            canvas.drawRoundRect(34, 69, 94, 76, 4, 4, paint);
            canvas.drawRoundRect(185, 53, 225, 59, 3, 3, paint);
            fill(canvas, 0xffb6a3e7, 19,135, 73,78, 112,109, 150,74, 225,137);
            fill(canvas, 0xff8974c3, 49,145, 119,71, 161,107, 188,81, 244,142);
            paint.setColor(city ? 0xff6754a2 : 0xff62a898);
            canvas.drawOval(23, 122, 241, 156, paint);
            if (city) {
                for (int i = 0; i < 3; i++) {
                    int x = 65 + 42*i, y = i == 1 ? 65 : 93;
                    paint.setColor(i == 1 ? 0xffffc799 : 0xffffe8d2);
                    canvas.drawRoundRect(x,y,x+36,139,3,3,paint);
                    fill(canvas, 0xff4e427e, x-6,y+4, x+18,y-15, x+42,y+4);
                    paint.setColor(0xff91659c);
                    for (int j = y+12; j < 129; j += 17) {
                        canvas.drawRect(x+8,j,x+14,j+9,paint);
                        canvas.drawRect(x+22,j,x+28,j+9,paint);
                    }
                }
            } else {
                paint.setColor(0xff554279);
                canvas.drawRect(109,53,112,100,paint);
                fill(canvas, 0xfffa7e73,112,53,144,62,112,71);
                fill(canvas, 0xffffaa78,110,78,163,85,202,139,147,139);
                fill(canvas, 0xffffe8c7,66,139,110,78,153,139);
                fill(canvas, 0xff67518b,88,139,110,102,132,139);
                fill(canvas, 0xff327e77,177,119,194,82,211,119);
                fill(canvas, 0xff419889,173,134,194,98,215,134);
            }
        }
    }
}
