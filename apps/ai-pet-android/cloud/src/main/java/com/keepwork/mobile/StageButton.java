package com.keepwork.mobile;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.text.TextUtils;
import android.view.Gravity;
import android.widget.FrameLayout;
import android.widget.ImageButton;
import android.widget.ImageView;
import android.widget.TextView;
import static com.keepwork.mobile.CompanionPicker.*;
import static com.keepwork.mobile.V5Toolbar.Action;

/** One in-app action. The actual button retains the same guarded action and press warmup as the overlay. */
@android.annotation.SuppressLint("ViewConstructor") // Built in code with a live session or action.
final class StageButton extends FrameLayout {
    static final int INK = 0xff201e2c;
    private final ImageButton button;
    private final TextView caption;
    private final int diameter;

    StageButton(ImageButton button, Action action, boolean call) {
        super(button.getContext());
        this.button = button;
        Context c = getContext();
        setClipChildren(false);
        boolean primary = action == Action.START || action == Action.RESUME;
        diameter = dp(c, call ? 60 : primary ? 84 : 56);
        int iconSize = call ? 25 : primary ? 36 : 24;
        style(button, action, iconSize, false);
        addView(button);
        String label;
        switch (action) {
            case START: label = "点击说话"; break;
            case RESUME: label = "继续语音"; break;
            case UNMUTE: label = "开麦"; break;
            default: label = call ? button.getContentDescription().toString() : "";
        }
        caption = text(c, label, 14, 0xff514f5d, false);
        caption.setSingleLine();
        caption.setGravity(Gravity.CENTER);
        caption.setEllipsize(TextUtils.TruncateAt.END);
        caption.setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        if (!label.isEmpty()) caption.setOnClickListener(view -> {
            if (button.isEnabled()) button.performClick();
        });
        caption.setFocusable(false);
        addView(caption);
    }

    static void editorKey(ImageButton key, Action action) {
        style(key, action, 21, true);
    }

    private static void style(ImageButton key, Action a, int size, boolean editor) {
        Context c = key.getContext();
        boolean primary = a == Action.START || a == Action.RESUME || a == Action.SEND || a == Action.END_AND_SEND;
        boolean end = a == Action.HANG_UP;
        GradientDrawable circle = new GradientDrawable();
        circle.setShape(GradientDrawable.OVAL);
        if (primary || end) {
            circle.setOrientation(GradientDrawable.Orientation.TL_BR);
            circle.setColors(end ? new int[]{0xffff8389, 0xffff3f55} : new int[]{0xffb58bff, 0xff7e4be4});
            if (primary && !editor) circle.setStroke(dp(c, 1), 0xbfffffff);
        } else circle.setColor(editor ? 0xfff3f2f8 : WHITE);
        key.setBackground(new RippleDrawable(ColorStateList.valueOf(0x286d48b2), circle, null));
        String glyph;
        switch (a) {
            case KEYBOARD: glyph = "keyboard"; break;
            case MUTE: glyph = "mute"; break;
            case MORE: case CONNECTING: glyph = "more"; break;
            case HANG_UP: glyph = "phone"; break;
            case CLOSE: case INTERRUPT: glyph = "voice"; break;
            case SEND: case END_AND_SEND: glyph = "arrow"; break;
            default: glyph = "mic";
        }
        key.setImageDrawable(RiceUi.icon(c, glyph, size, primary || end ? WHITE : INK));
        key.setScaleType(ImageView.ScaleType.CENTER_INSIDE);
        key.setElevation(editor ? 0 : dp(c, primary ? 7 : 3));
        if (android.os.Build.VERSION.SDK_INT >= 28) {
            key.setOutlineSpotShadowColor(0xff8a68bc);
            key.setOutlineAmbientShadowColor(0xff8a68bc);
        }
    }

    @Override protected void onMeasure(int widthSpec, int heightSpec) {
        int w = MeasureSpec.getSize(widthSpec), h = MeasureSpec.getSize(heightSpec);
        setMeasuredDimension(w, h);
        int label = h >= dp(getContext(), 74) ? dp(getContext(), 28) : 0;
        int size = Math.min(diameter, Math.min(w, h - label));
        int square = MeasureSpec.makeMeasureSpec(size, MeasureSpec.EXACTLY);
        button.measure(square, square);
        caption.measure(widthSpec, MeasureSpec.makeMeasureSpec(label, MeasureSpec.EXACTLY));
    }

    @Override protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
        int h = getHeight() - caption.getMeasuredHeight();
        int size = button.getMeasuredWidth();
        int x = (getWidth() - size) / 2, y = (h - size) / 2;
        button.layout(x, y, x + size, y + size);
        caption.layout(0, h, getWidth(), getHeight());
    }
}
