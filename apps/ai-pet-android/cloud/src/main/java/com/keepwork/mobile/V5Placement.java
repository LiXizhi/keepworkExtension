package com.keepwork.mobile;

import android.content.Context;
import android.content.SharedPreferences;
import android.view.View;
import static android.view.View.MeasureSpec.*;
import static com.keepwork.mobile.V5OverlayLayout.*;

/** Shared measurement for the activity and independent TYPE_APPLICATION_OVERLAY windows. */
final class V5Placement {
    final Result layout;
    final Box popup, targets;
    final boolean sheet;

    static SharedPreferences prefs(Context c) { return c.getSharedPreferences("working-pet", 0); }
    static int size(Context c, boolean v5, String role) {
        return avatarDp(v5, role, c.getResources().getConfiguration().smallestScreenWidthDp,
                prefs(c).getInt("v5-size", 0));
    }

    V5Placement(CompanionSurface surface, int width, int height, Anchor anchor, boolean minimal, View callPanel) {
        Context c = surface.dock.getContext();
        boolean full = surface.host instanceof V5Stage;
        Input in = new Input(new Box(0,0,width,height), c.getResources().getDisplayMetrics().density,
                anchor, surface.tools.model);
        int selected = size(c, true, surface.s.target.role);
        in.sizeDp = selected;
        in.fullscreen = full;
        in.sharing = !full && PhoneScreenService.active() != null;
        in.keepAvatar = !full && !in.toolbar.editing()
                && (surface.s.calling() || PhoneScreenService.active() != null);
        in.showTargets = surface.dock.getVisibility() == View.VISIBLE;
        if (surface.picker()) {
            in.panel = surface.panel();
            in.rowHeight = surface.rowHeight();
            in.headerHeight = surface.pickerHeader();
            in.minPanelWidth = in.dp(Math.round(136 * c.getResources().getConfiguration().fontScale));
        }
        boolean open = surface.popup.getVisibility() == View.VISIBLE;
        if (open && (surface.chat() || in.toolbar.editing())) {
            in.fitReply = true;
            in.replyHeight = measure(surface.popup, in.bubbleMaxWidth(), Math.max(1, height - in.dp(56)), false);
            in.replyWidth = surface.popup.getMeasuredWidth();
        }
        if (!full && surface.chat()) {
            in.compactTargets = !surface.s.enabled("pinned");
            in.showTargets &= !in.compactTargets || (!minimal && !surface.s.calling());
            in.showTargets &= !surface.s.showScreenPrompt();
            layout = floatingChat(in, !minimal, callPanel == null ? 0 : callPanel.getMeasuredWidth(),
                    callPanel == null ? 0 : callPanel.getMeasuredHeight());
            sheet = false;
            popup = layout.reply;
            targets = shortcuts(layout);
            return;
        }
        Result result = place(in);
        // Inline dialogs and narrow pickers become a bounded sheet. The call bar remains reachable.
        sheet = open && !surface.chat() && result.panel == null && !in.toolbar.editing();
        if (sheet && in.keepAvatar) {
            int w = Math.min(width, in.dp(336));
            int h = surface.picker() ? height : measure(surface.popup, w, height, true);
            result = liveSheet(in, w, h);
            popup = result.reply;
            if (surface.picker() && popup != null) surface.pickerHeight(popup.height);
        } else if (sheet) {
            int gap = in.dp(6);
            int available = Math.max(1, height - in.dp(44) - gap);
            int w = Math.min(width, in.dp(full ? 370 : 336));
            if (surface.picker()) surface.pickerHeight(available);
            int h = measure(surface.popup, w, available, true);
            if (h > result.bubbleMaxHeight) {
                in = new Input(in.safe, in.density, new Anchor(anchor.x, 1f, anchor.lastLeft), in.toolbar);
                in.sizeDp = selected;
                in.fullscreen = full;
                in.sharing = !full && PhoneScreenService.active() != null;
                in.showTargets = false;
                result = place(in);
            }
            int y = Math.max(0, height - in.dp(44) - gap - h);
            int x = full ? (width - w) / 2 : result.left ? 0 : width - w;

            // A sheet may cover the avatar, never hang-up or the underlying app outside the sheet.
            if (result.bar != null && h > result.bubbleMaxHeight) {
                in.hideAvatar = true;
                result = place(in);
            } else if (result.bar != null) {
                y = result.bar.y - gap - h;
            }
            popup = new Box(x, y, w, h);
        } else if (result.panel != null) {
            surface.pickerHeight(result.panel.height);
            popup = result.panel;
        } else popup = result.reply;
        layout = result;
        targets = shortcuts(result);
    }

    private static Box shortcuts(Result result) {
        return result.workspace == null ? null : new Box(result.workspace.x, result.workspace.y,
                result.session.right() - result.workspace.x, result.workspace.height);
    }

    private static int measure(View view, int width, int height, boolean exactWidth) {
        view.measure(makeMeasureSpec(width, exactWidth ? EXACTLY : AT_MOST),
                makeMeasureSpec(height, AT_MOST));
        return view.getMeasuredHeight();
    }
}
