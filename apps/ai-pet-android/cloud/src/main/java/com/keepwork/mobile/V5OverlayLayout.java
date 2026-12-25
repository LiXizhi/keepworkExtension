package com.keepwork.mobile;

import java.util.EnumMap;
import java.util.Map;
import static com.keepwork.mobile.V5Toolbar.Action;

/**
 * Window geometry in physical pixels, relative to a single TOP|LEFT origin.
 * Pass a fresh Input for each layout. No View, WindowManager or session access.
 * Null boxes mean remove that window. A fallback is a host routing decision.
 */
final class V5OverlayLayout {
    static final int DEFAULT_DP = 160, MIN_DP = 120, MAX_DP = 400, STEP_DP = 10;
    static final int CLASSIC_DP = 88;
    static final int SHARING_PX = 200;
    static final int USER_LINES = 2, REPLY_LINES = 3;
    enum Panel { NONE, WORKSPACE, SESSION, MORE }
    enum Fallback { NONE, PANEL_WIDTH, PANEL_HEIGHT, CONTROLS, AVATAR }

    static int sizeDp(int value) {
        int bounded = Math.max(MIN_DP, Math.min(MAX_DP, value));
        return ((bounded + STEP_DP / 2) / STEP_DP) * STEP_DP;
    }

    /** Older workspaces and V5 display the same dragon, including its saved size.
     * Use the short edge, independent of rotation and the on-screen keyboard. */
    static int avatarDp(boolean v5, String role, int shortDp, int savedDp) {
        boolean dragon = "gpt".equals(role);
        if (!v5 && !dragon) return CLASSIC_DP;
        if (savedDp != 0) return sizeDp(savedDp);
        if (!dragon) return DEFAULT_DP;
        return sizeDp(Math.max(DEFAULT_DP, Math.min(240, (int) (shortDp * .4f))));
    }

    static final class Box {
        final int x, y, width, height;

        Box(int x, int y, int width, int height) {
            this.x = x;
            this.y = y;
            this.width = Math.max(0, width);
            this.height = Math.max(0, height);
        }

        int right() { return x + width; }
        int bottom() { return y + height; }
        Box center(int w, int h) {
            return new Box(x + (width - w) / 2, y + (height - h) / 2, w, h);
        }
    }

    /** Fractions of available travel. lastLeft resolves a tie at the midpoint. */
    static final class Anchor {
        final float x, y;
        final boolean lastLeft;

        Anchor(float x, float y, boolean lastLeft) {
            this.x = unit(x);
            this.y = unit(y);
            this.lastLeft = lastLeft;
        }

        private static float unit(float value) {
            return Float.isFinite(value) ? Math.max(0, Math.min(1, value)) : 0.5f;
        }

        static Anchor legacy(int x, int y, int oldMaxX, int oldMaxY, Boolean dockedLeft) {
            boolean left = dockedLeft != null ? dockedLeft : x <= oldMaxX / 2;
            return new Anchor(left ? 0 : 1, oldMaxY > 0 ? (float) y / oldMaxY : 0.5f, left);
        }
    }

    static final class Input {
        final Box safe;
        final float density;
        final Anchor anchor;
        final V5Toolbar toolbar;
        int imeTop; // absolute in safe's coordinate system, even with ADJUST_RESIZE
        int sizeDp = DEFAULT_DP;
        boolean fullscreen, showTargets = true, dragging;
        boolean fitReply, hideAvatar, keepAvatar, compactTargets;
        boolean sharing;
        Panel panel = Panel.NONE;
        int minPanelWidth, rowHeight, headerHeight, footerHeight;
        int userWidth, userHeight, replyWidth, replyHeight; // measured at bubbleMaxWidth

        Input(Box safe, float density, Anchor anchor, V5Toolbar toolbar) {
            if (!Float.isFinite(density) || density <= 0) throw new IllegalArgumentException("density");
            this.safe = safe;
            this.density = density;
            this.anchor = anchor;
            this.toolbar = toolbar;
            imeTop = safe.bottom();
            minPanelWidth = dp(136);
            rowHeight = headerHeight = footerHeight = dp(44);
        }

        int dp(int value) { return Math.max(1, Math.round(value * density)); }

        // Search is part of the picker. The separate chat editor replaces any picker.
        boolean showingPanel() { return panel != Panel.NONE && !toolbar.editing(); }

        int bubbleMaxWidth() {
            if (showingPanel()) return Math.min(safe.width, Math.max(dp(144), dp(V5OverlayLayout.sizeDp(sizeDp))));
            return Math.max(0, Math.min(dp(fullscreen ? 312 : 283), safe.width - 2 * dp(12)));
        }
    }

    static final class Result {
        final Box usable;
        final Map<Action, Box> hits = new EnumMap<>(Action.class);
        final Map<Action, Box> icons = new EnumMap<>(Action.class);
        final int bubbleMaxWidth;
        int bubbleMaxHeight, panelMaxWidth, visibleRows;
        Box pet, bar, micCircle, divider, workspace, session, targetVisual, callPanel;
        Box user, reply, panel, rows;
        boolean left, temporarilyDocked;
        Fallback fallback = Fallback.NONE;
        private int minX, minY, travelX, travelY;
        private final Anchor original;

        private Result(Input in) {
            Box s = in.safe;
            usable = new Box(s.x, s.y, s.width, Math.min(in.imeTop, s.bottom()) - s.y);
            original = in.anchor;
            left = original.x == 0.5f ? original.lastLeft : original.x < 0.5f;
            bubbleMaxWidth = in.bubbleMaxWidth();
        }

        /** Call on DROP only, using the raw final avatar top-left and the pre-drag layout. */
        Anchor drop(int x, int y, boolean snap) {
            if (pet == null) return original;
            float fx = travelX > 0 ? (float) (x - minX) / travelX : original.x;
            float fy = travelY > 0 ? (float) (y - minY) / travelY : original.y;
            boolean toLeft = fx == 0.5f ? left : fx < 0.5f;
            return new Anchor(snap ? (toLeft ? 0 : 1) : fx, fy, toLeft);
        }
    }

    /** Keep a live call's scrollable menu beside the pet, or above the controls on narrow screens. */
    static Result liveSheet(Input in, int width, int height) {
        Input fit = new Input(in.safe, in.density, in.anchor, in.toolbar);
        fit.imeTop = in.imeTop;
        fit.sizeDp = in.sizeDp;
        fit.keepAvatar = true;
        fit.sharing = in.sharing;
        fit.showTargets = false;
        Result r = place(fit);
        if (r.pet != null) {
            Box u = r.usable;
            int x = r.left ? u.right() - width : u.x;
            int gap = in.dp(6);
            if (r.left ? x >= Math.max(r.bar.right(), r.pet.right()) + gap
                    : x + width + gap <= Math.min(r.bar.x, r.pet.x)) {
                int h = Math.min(height, u.height);
                r.reply = new Box(x, Math.max(u.y, r.pet.bottom() - h), width, h);
                return r;
            }
        }
        fit.fitReply = true;
        fit.replyWidth = width;
        fit.replyHeight = height;
        r = place(fit);
        if (r.reply != null) {
            int x = r.left ? r.usable.x : r.usable.right() - width;
            r.reply = new Box(x, r.reply.y, width, r.reply.height);
        }
        return r;
    }

    /** A tap must not move the pet out from under the user's finger. Use only the
     * space around it for the controls and any pending sharing or approval notice. */
    static Result floatingChat(Input in, boolean controls, int panelWidth, int panelHeight) {
        Result out = new Result(in);
        Box u = out.usable;
        int gap = in.dp(6), hit = in.dp(44);
        int preferred = in.sharing ? SHARING_PX : in.dp(sizeDp(in.sizeDp));
        int size = Math.min(preferred, Math.min(u.width, u.height));
        // On a short, narrow display even a centered avatar must leave space for
        // one complete row, either above/below or alongside it. Do not resize on tap.
        int rowWidth = 3 * in.dp(48) + 2 * in.dp(3);
        if (!in.sharing && u.width - size < 2 * (rowWidth + gap)) {
            int maximum = Math.max(in.dp(56), u.height - 2 * (in.dp(48) + gap));
            size = Math.min(size, maximum);
        }
        if (size <= 0) return out;
        out.minX = u.x;
        out.minY = u.y;
        out.travelX = u.width - size;
        out.travelY = u.height - size;
        out.pet = new Box(u.x + Math.round(out.travelX * in.anchor.x),
                u.y + Math.round(out.travelY * in.anchor.y), size, size);
        if (in.dragging) return out;
        PetSpace space = new PetSpace(out, gap);
        if (controls) out.callPanel = space.take(panelWidth, panelHeight, true);
        if (controls && out.callPanel == null) {
            int width = in.toolbar.actions.size() * hit + (in.toolbar.mode == V5Toolbar.Mode.CALL ? in.dp(1) : 0);
            Box bar = space.take(width, hit, true);
            if (bar != null) toolbar(in, out, bar.x, bar.y, width);
        }
        if (!in.sharing && in.showTargets) {
            int width = Math.min(u.width, in.compactTargets ? 2 * in.dp(48) : Math.max(in.dp(144), size));
            Box dock = space.take(width, hit, true);
            if (dock != null) targets(in, out, dock);
        }
        if (controls || in.fitReply) out.reply = space.take(in.replyWidth, in.replyHeight, false);
        return out;
    }

    private static final class PetSpace {
        final Box bounds, pet;
        final int gap;
        int top, bottom, left, right;

        PetSpace(Result out, int gap) {
            bounds = out.usable;
            pet = out.pet;
            this.gap = gap;
            top = pet.y;
            bottom = pet.bottom();
            left = pet.x;
            right = pet.right();
        }

        Box take(int width, int height, boolean fixed) {
            if (width <= 0 || height <= 0) return null;
            int above = top - bounds.y, below = bounds.bottom() - bottom;
            // On short landscape displays a centered pet can leave less than one
            // button above and below. Keep side controls within the pet's vertical band.
            if (height > Math.max(above, below) - gap && height <= pet.height) {
                int before = left - bounds.x, after = bounds.right() - right;
                if (width + gap <= Math.max(before, after)) {
                    int y = pet.y + (pet.height - height) / 2;
                    if (after >= before) {
                        right += gap + width;
                        return new Box(right - width, y, width, height);
                    }
                    left -= gap + width;
                    return new Box(left, y, width, height);
                }
            }
            if (fixed && (height + gap > Math.max(above, below) || width > bounds.width)) return null;
            height = Math.min(height, Math.max(above, below) - gap);
            width = Math.min(width, bounds.width);
            if (width <= 0 || height <= 0) return null;
            int x = Math.max(bounds.x, Math.min(bounds.right() - width, pet.x + (pet.width - width) / 2));
            if (below >= height + gap) {
                bottom += gap + height;
                return new Box(x, bottom - height, width, height);
            }
            top -= gap + height;
            return new Box(x, top, width, height);
        }
    }

    private static void targets(Input in, Result out, Box dock) {
        int half = dock.width / 2;
        out.workspace = new Box(dock.x, dock.y, half, dock.height);
        out.session = new Box(dock.x + half, dock.y, dock.width - half, dock.height);
        out.targetVisual = dock.center(dock.width, in.dp(34));
    }

    static Result place(Input in) {
        Result out = new Result(in);
        Box u = out.usable;
        int hit = in.dp(44), gap = in.dp(6), edge = in.dp(10);
        int minBar = in.toolbar.actions.size() * hit + (in.toolbar.mode == V5Toolbar.Mode.CALL ? in.dp(1) : 0);
        if (u.width < minBar || u.height < hit) {
            out.fallback = Fallback.CONTROLS;
            return out;
        }
        int barWidth = in.toolbar.editing()
                ? Math.max(minBar, Math.min(in.dp(307), u.width - 2 * in.dp(12))) : minBar;
        // Fit only this layout. A narrow viewport or keyboard must never rewrite the preference.
        int replySpace = in.replyWidth > 0 && in.replyHeight > 0 ? in.dp(12) + in.replyHeight : 0;
        int room = u.height - hit - gap;
        // Fit the sharing actions before optional shortcuts. Allow a smaller, temporary
        // pet on very short displays, without replacing its saved size or drag anchor.
        int reserve = in.dp(12) + hit;
        if (in.keepAvatar) reserve = Math.max(reserve, room - in.dp(MIN_DP));
        room -= Math.min(replySpace, reserve);
        boolean targets = !in.sharing && in.showTargets && room >= in.dp(MIN_DP) + gap + hit;
        if (targets) room -= gap + hit;
        int preferred = in.sharing ? SHARING_PX : in.dp(sizeDp(in.sizeDp));
        int size = Math.min(preferred, Math.min(u.width, room));
        if (in.hideAvatar || size < (in.sharing ? 1 : in.dp(in.keepAvatar ? 56 : MIN_DP))) {
            // Preserve the editor and hang-up even when the avatar cannot fit above the IME.
            out.fallback = Fallback.AVATAR;
            toolbar(in, out, u.x + (u.width - barWidth) / 2, u.bottom() - hit, barWidth);
            bubbles(in, out, u.x, u.width);
            return out;
        }

        int body = Math.min(Math.max(in.dp(144), size), u.width);
        int inset = Math.min(edge, (u.width - body) / 2);
        int first = u.x + inset;
        out.travelX = u.width - body - 2 * inset;
        out.minX = first + (body - size) / 2;
        int bodyX = first + Math.round(out.travelX * in.anchor.x);
        int groupHeight = hit + gap + size;
        if (targets) groupHeight += gap + hit;
        out.minY = u.y + hit + gap;
        out.travelY = u.height - groupHeight;
        int barY = u.y + Math.round(in.anchor.y * out.travelY);
        if (in.fitReply) barY = Math.max(barY, u.y + Math.min(replySpace, out.travelY));
        int groupBottom = barY + groupHeight;
        if (in.showingPanel() && !in.dragging) {
            bodyX = panel(in, out, bodyX, body, groupBottom);
        }
        out.pet = new Box(bodyX + (body - size) / 2, barY + hit + gap, size, size);
        if (in.dragging) return out;

        int barX = in.toolbar.editing() ? align(in, out, bodyX, body, barWidth)
                : bodyX + (body - barWidth) / 2;
        toolbar(in, out, barX, barY, barWidth);
        if (targets) targets(in, out, new Box(bodyX, groupBottom - hit, body, hit));
        bubbles(in, out, bodyX, body);
        return out;
    }

    /** Return a temporary body origin only after the entire picker fits. */
    private static int panel(Input in, Result out, int x, int body, int bottom) {
        Box u = out.usable;
        int edge = in.dp(10), minWidth = Math.max(in.dp(136), in.minPanelWidth);
        int room = (out.left ? u.right() - x - body : x - u.x) - 2 * edge;
        boolean dock = room < minWidth;
        if (dock) room = u.width - body - 3 * edge;
        out.panelMaxWidth = Math.max(0, Math.min(in.dp(188), room));
        if (out.panelMaxWidth < minWidth) {
            out.fallback = Fallback.PANEL_WIDTH;
            return x;
        }
        int row = Math.max(in.dp(44), in.rowHeight);
        int head = Math.max(0, in.headerHeight), foot = Math.max(0, in.footerHeight);
        int count = Math.min(4, (u.height - head - foot) / row);
        if (count < 2) {
            out.fallback = Fallback.PANEL_HEIGHT;
            return x;
        }
        out.visibleRows = count;
        out.temporarilyDocked = dock;
        if (dock) x = out.left ? u.x + edge : u.right() - edge - body;
        int px = out.left ? x + body + edge : x - edge - out.panelMaxWidth;
        int y = Math.max(u.y, bottom - head - count * row - foot);
        out.panel = new Box(px, y, out.panelMaxWidth, head + count * row + foot);
        out.rows = new Box(px, y + head, out.panelMaxWidth, count * row);
        return x;
    }

    private static void toolbar(Input in, Result out, int x, int y, int width) {
        int hit = in.dp(44), icon = in.dp(20), circle = in.dp(38);
        out.bar = new Box(x, y, width, hit);
        for (Action action : in.toolbar.actions) {
            if (action == Action.HANG_UP) {
                out.divider = new Box(x, y + (hit - in.dp(16)) / 2, in.dp(1), in.dp(16));
                x += out.divider.width;
            }
            int w = action == Action.DRAFT ? width - (in.toolbar.actions.size() - 1) * hit
                    - (in.toolbar.mode == V5Toolbar.Mode.CALL ? in.dp(1) : 0) : hit;
            Box slot = new Box(x, y, w, hit);
            out.hits.put(action, slot);
            if (action != Action.DRAFT) out.icons.put(action, slot.center(icon, icon));
            if (action == Action.START || action == Action.SEND || action == Action.END_AND_SEND
                    || (action == Action.RESUME && in.toolbar.mode != V5Toolbar.Mode.CALL)) {
                out.micCircle = slot.center(circle, circle);
            }
            x += w;
        }
    }

    private static int align(Input in, Result out, int x, int body, int width) {
        int desired = in.fullscreen && out.panel == null ? x + (body - width) / 2
                : out.left ? x : x + body - width;
        return Math.max(out.usable.x, Math.min(out.usable.right() - width, desired));
    }

    private static void bubbles(Input in, Result out, int x, int body) {
        int bottom = out.bar.y - in.dp(12);
        out.bubbleMaxHeight = Math.max(0, bottom - out.usable.y);
        // Keep the most recent reply nearest the toolbar. The host scrolls clipped text.
        out.reply = bubble(in, out, x, body, bottom, in.replyWidth, in.replyHeight);
        if (out.reply != null) bottom = out.reply.y - in.dp(7);
        out.user = bubble(in, out, x, body, bottom, in.userWidth, in.userHeight);
    }

    private static Box bubble(Input in, Result out, int x, int body, int bottom, int w, int h) {
        int width = Math.min(w, out.bubbleMaxWidth);
        if (out.panel != null) width = Math.min(width, body);
        int height = Math.min(h, bottom - out.usable.y);
        if (width <= 0 || height < Math.min(h, in.dp(34)) || height <= 0) return null;
        return new Box(align(in, out, x, body, width), bottom - height, width, height);
    }
}
