package com.keepwork.mobile;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.view.View;
import android.widget.Button;
import android.widget.TextView;

final class PhoneUi {
    static final int PAPER = 0xfff8f7f2, WHITE = 0xffffffff, INK = 0xff182d28;
    static final int GREEN = 0xff204c42, MINT = 0xffe7f0e9, MUTED = 0xff51655d, LINE = 0xffd5ddd6;
    static int dp(Context c, int value) {
        return Math.round(c.getResources().getDisplayMetrics().density * value);
    }
    static GradientDrawable surface(Context c, int fill, int radius, boolean border) {
        GradientDrawable shape = new GradientDrawable();
        shape.setColor(fill);
        shape.setCornerRadius(dp(c, radius));
        if (border) shape.setStroke(dp(c, 1), LINE);
        return shape;
    }
    static void pad(View v, int x, int y) {
        int px = dp(v.getContext(), x), py = dp(v.getContext(), y);
        v.setPadding(px, py, px, py);
    }
    static TextView text(Context c, String label, int size, int color, boolean medium) {
        TextView view = new TextView(c);
        view.setText(label);
        view.setTextColor(color);
        view.setTextSize(size);
        if (medium) view.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        return view;
    }
    static Button button(Context c, String label, int fill, int color, boolean border) {
        Button b = new Button(c);
        b.setText(label);
        b.setTextColor(color);
        b.setTextSize(14);
        b.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        b.setAllCaps(false);
        b.setLetterSpacing(0);
        b.setMinWidth(0);
        b.setMinimumWidth(0);
        b.setMinHeight(dp(c, 48));
        b.setStateListAnimator(null);
        b.setBackground(new RippleDrawable(ColorStateList.valueOf(0x22245548), surface(c, fill, 12, border), null));
        pad(b, 8, 5);
        return b;
    }
    private PhoneUi() {}
}
