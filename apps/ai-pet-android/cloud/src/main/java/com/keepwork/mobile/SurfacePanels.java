package com.keepwork.mobile;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.drawable.RippleDrawable;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.Space;
import android.widget.TextView;
import java.util.function.Consumer;
import static com.keepwork.mobile.CompanionPicker.Role;
import static com.keepwork.mobile.CompanionPicker.dp;
import static com.keepwork.mobile.CompanionPicker.shape;
import static com.keepwork.mobile.CompanionPicker.text;

/** Activity presentation only. All selection and approval checks stay with CompanionSurface. */
final class SurfacePanels {
    private static final int INK = RiceUi.INK, MUTED = RiceUi.GRAY, PURPLE = RiceUi.PURPLE;
    private static final int WHITE = 0xfaffffff, LILAC = 0xff8960ef;
    private static final ColorStateList RIPPLE = ColorStateList.valueOf(0x258960ef);
    private final Context c;
    private final LinearLayout parent;

    SurfacePanels(LinearLayout parent) {
        this.parent = parent;
        c = parent.getContext();
    }

    private int d(int n) { return dp(c,n); }

    void header(String title, Runnable back) {
        LinearLayout top = new LinearLayout(c);
        top.setGravity(Gravity.CENTER_VERTICAL);
        top.setPadding(0,d(8),0,d(14));
        parent.addView(top, -1,-2);
        top.addView(RiceUi.circle(c,"back","返回",back));
        top.addView(RiceUi.title(c,title),new LinearLayout.LayoutParams(0,-2,1));
        top.addView(new Space(c),d(48),d(48));
    }

    void roles(String roleId, Consumer<String> select) {
        int width = c.getResources().getConfiguration().screenWidthDp;
        float scale = c.getResources().getConfiguration().fontScale;
        int columns = width >= 320 && scale <= 1.18f ? 3 : width >= 270 && scale <= 1.7f ? 2 : 1;
        int portraitSize = d(Math.min(122, Math.max(70,(width - 38) / columns - 13)));
        LinearLayout row = null;
        for (Role r : Role.values()) {
            if (r.ordinal() % columns == 0) {
                row = new LinearLayout(c);
                row.setBaselineAligned(false);
                parent.addView(row,-1,-2);
            }
            boolean selected = roleId.equals(r.id);
            LinearLayout tile = new LinearLayout(c);
            tile.setOrientation(LinearLayout.VERTICAL);
            tile.setGravity(Gravity.CENTER);
            tile.setPadding(d(4),d(7),d(4),d(11));
            tile.setBackground(new RippleDrawable(RIPPLE,
                    shape(c, WHITE, 20, LILAC, selected ? 2 : 0),null));
            tile.setSelected(selected);
            tile.setFocusable(true);
            tile.setTooltipText(r.focus);
            tile.setContentDescription(r.name + "，" + r.model + "，" + r.focus + (selected ? "，已选中" : ""));
            tile.setOnClickListener(v -> select.accept(r.id));
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0,-1,1);
            lp.setMargins(d(4),d(6),d(4),d(6));
            row.addView(tile,lp);

            FrameLayout art = new FrameLayout(c);
            tile.addView(art,-1,portraitSize);
            ImageView icon = new ImageView(c);
            icon.setImageResource(r.portrait);
            icon.setScaleType(ImageView.ScaleType.FIT_CENTER);
            art.addView(icon,-1,-1);
            if (selected) {
                ImageView check = new ImageView(c);
                check.setImageDrawable(RiceUi.icon(c,"check",16,WHITE));
                check.setPadding(d(3),d(3),d(3),d(3));
                check.setBackground(shape(c,LILAC,12,0,0));
                art.addView(check,new FrameLayout.LayoutParams(d(22),d(22),Gravity.TOP|Gravity.END));
            }
            TextView name = text(c,r.name,16,INK,true);
            name.setPadding(0,d(4),0,0);
            tile.addView(name,-2,-2);
            tile.addView(text(c,r.model,13,MUTED,false),-2,-2);
            if (r.ordinal() == Role.values().length - 1 && columns == 2)
                row.addView(new Space(c),new LinearLayout.LayoutParams(lp));
        }
    }

    LinearLayout group() {
        LinearLayout box = new LinearLayout(c);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setBackground(shape(c,WHITE,20,0,0));
        box.setPadding(d(6),d(6),d(6),d(6));
        LinearLayout.LayoutParams size = new LinearLayout.LayoutParams(-1,-2);
        size.setMargins(0,d(4),0,d(10));
        parent.addView(box,size);
        return box;
    }

    void route(LinearLayout box, String icon, String label, String value, Runnable action) {
        if (box.getChildCount() > 0) {
            View divider = new View(c);
            divider.setBackgroundColor(0xffeeeaf5);
            LinearLayout.LayoutParams size = new LinearLayout.LayoutParams(-1,1);
            size.setMargins(d(40),0,d(8),0);
            box.addView(divider,size);
        }
        LinearLayout line = new LinearLayout(c);
        line.setGravity(Gravity.CENTER_VERTICAL);
        line.setPadding(d(12),d(9),d(10),d(9));
        line.setMinimumHeight(d(52));
        line.setBackground(new RippleDrawable(RIPPLE,null,shape(c,WHITE,14,0,0)));
        line.setOnClickListener(v -> action.run());
        line.setFocusable(true);
        line.setContentDescription(label + "，" + value);
        TextView name = text(c,label,16,INK,true);
        name.setCompoundDrawables(RiceUi.icon(c,icon,21,PURPLE),null,null,null);
        name.setCompoundDrawablePadding(d(10));
        name.setMaxLines(2);
        name.setEllipsize(TextUtils.TruncateAt.END);
        line.addView(name,new LinearLayout.LayoutParams(0,-2,1));
        TextView detail = text(c,value,14,MUTED,false);
        detail.setGravity(Gravity.END|Gravity.CENTER_VERTICAL);
        detail.setCompoundDrawables(null,null,RiceUi.icon(c,"chevron",15,MUTED),null);
        detail.setCompoundDrawablePadding(d(5));
        detail.setMaxLines(2);
        detail.setEllipsize(TextUtils.TruncateAt.END);
        line.addView(detail,new LinearLayout.LayoutParams(0,-2,1));
        box.addView(line,-1,-2);
    }
}
