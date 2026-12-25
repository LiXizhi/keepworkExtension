package com.keepwork.mobile;

import java.util.Random;
import static com.keepwork.mobile.V5OverlayLayout.*;
import static com.keepwork.mobile.V5Toolbar.Action.*;

public final class V5OverlayLayoutTest {
    private static final V5Toolbar OPEN = V5Toolbar.idle(true, false);
    private static final V5Toolbar CALL = V5Toolbar.call("speaking", false, false, false);
    private static final Anchor RIGHT = new Anchor(1, 0.75f, false);
    private static final Anchor CENTER = new Anchor(0.5f, 0.75f, false);
    private static final int CASES = 30000;

    private static void check(boolean ok, String reason) {
        if (!ok) throw new AssertionError(reason);
    }

    private static boolean inside(Box parent, Box b) {
        return b.width > 0 && b.height > 0 && b.x >= parent.x && b.y >= parent.y
                && b.right() <= parent.right() && b.bottom() <= parent.bottom();
    }

    private static boolean apart(Box a, Box b) {
        return a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y;
    }

    private static boolean same(Box a, Box b) {
        return a.x == b.x && a.y == b.y && a.width == b.width && a.height == b.height;
    }

    private static Input phone(int width, Anchor anchor, V5Toolbar toolbar) {
        return new Input(new Box(0, 0, width, 852), 1, anchor, toolbar);
    }

    private static void controls() {
        check(sizeDp(0) == 120 && sizeDp(134) == 130 && sizeDp(135) == 140
                && sizeDp(200) == 200 && sizeDp(395) == 400 && sizeDp(Integer.MAX_VALUE) == 400, "clamp & step");
        for (boolean v5 : new boolean[]{true, false}) {
            for (int shortDp : new int[]{0, 320, 360, 393, 412})
                check(avatarDp(v5, "gpt", shortDp, 0) == 160, "shared phone dragon size");
            check(avatarDp(v5, "gpt", 480, 0) == 190, "wide logical display");
            check(avatarDp(v5, "gpt", 600, 0) == 240 && avatarDp(v5, "gpt", 1120, 0) == 240,
                    "bounded adaptive dragon size");
            for (int size = MIN_DP; size <= MAX_DP; size += STEP_DP) {
                check(avatarDp(v5, "gpt", 320, size) == size && avatarDp(v5, "gpt", 980, size) == size,
                        "manual size wins over display size");
                check(avatarDp(v5, "other", 600, size) == (v5 ? size : 88), "other roles unchanged");
                check(avatarDp(v5, "gpt", 600, size) == size, "restore dragon after role switch");
            }
            check(avatarDp(v5, "other", 600, 0) == (v5 ? 160 : 88), "other defaults unchanged");
        }
        Input in = phone(393, RIGHT, OPEN);
        Result normal = place(in);
        check(normal.pet.width == 160 && normal.pet.x == 223, "default");
        check(normal.bar.width == 132 && normal.bar.height == 44, "expanded");
        check(normal.micCircle.width == 38 && normal.micCircle.height == 38, "mic disk");
        check(normal.workspace.height == 44 && normal.targetVisual.height == 34, "foot height");
        check(normal.workspace.right() == normal.session.x && normal.workspace.y == normal.session.y,
                "split targets");
        in = phone(440, RIGHT, OPEN);
        for (int size = 120; size <= 400; size += 10) {
            in.sizeDp = size;
            Result r = place(in);
            check(r.pet.width == size && r.pet.height == size, "only pet scales");
            check(r.bar.bottom() + 6 == r.pet.y && r.pet.bottom() + 6 == r.workspace.y, "gaps");
            check(r.session.right() - r.workspace.x == Math.max(144, size), "minimum body");
            verify(in, r);
        }
        in = phone(393, RIGHT, OPEN);
        in.sizeDp = DEFAULT_DP;
        check(same(place(in).pet, normal.pet), "reset");
        in.showTargets = false;
        check(place(in).workspace == null && place(in).session == null, "quick switch off");
        Result mini = place(phone(393, RIGHT, V5Toolbar.idle(false, false)));
        check(mini.bar.width == 44 && same(normal.pet, mini.pet), "collapse without zoom");
        Result active = place(phone(393, RIGHT, CALL));
        check(active.bar.width == 133 && active.divider.width == 1 && active.divider.height == 16,
                "speaking");
        check(same(active.pet, normal.pet), "call without zoom");
        Result muted = place(phone(393, RIGHT, V5Toolbar.call("speaking", false, false, true)));
        check(same(active.icons.get(MUTE), muted.icons.get(UNMUTE)), "mute in place");
        check(same(active.hits.get(HANG_UP), muted.hits.get(HANG_UP)), "stable hang-up");
        // Pressed/enabled state is deliberately absent from geometry.
        check(!OPEN.enabled(START, true, false, false), "disabled mic");
        check(same(normal.icons.get(START), place(phone(393, RIGHT, OPEN)).icons.get(START)), "no zoom");
    }

    private static void floatingActions() {
        for (float density : new float[]{1, 1.875f, 2.75f, 3.5f}) {
            for (int[] screen : new int[][]{{393, 790}, {320, 500}, {852, 280}, {304, 212}}) {
                Box safe = new Box(12, 44, Math.round(screen[0]*density), Math.round(screen[1]*density));
                for (float horizontal : new float[]{0, .5f, 1}) {
                    for (float vertical : new float[]{0, .55f, 1}) {
                        Anchor anchor = new Anchor(horizontal, vertical, false);
                        for (int preferred : new int[]{MIN_DP, DEFAULT_DP, MAX_DP}) {
                            Input in = new Input(safe, density, anchor, CALL);
                            in.sizeDp = preferred;
                            in.showTargets = false;
                            int width = 3 * in.dp(48) + 2 * in.dp(3), height = in.dp(48);
                            Result idle = floatingChat(in, false, width, height);
                            check(inside(safe, idle.pet) && idle.bar == null && idle.workspace == null
                                    && idle.callPanel == null && idle.hits.isEmpty(), "only avatar when closed");
                            Anchor drop = idle.drop(safe.x, safe.bottom() - idle.pet.height, false);
                            check((idle.pet.width == safe.width || drop.x == 0)
                                    && (idle.pet.height == safe.height || drop.y == 1), "free drag");
                            Result open = floatingChat(in, true, width, height);
                            check(same(idle.pet, open.pet) && open.bar == null && open.hits.isEmpty(),
                                    "no duplicate toolbar or jump");
                            Box panel = open.callPanel;
                            check(panel != null && inside(safe, panel) && apart(panel, open.pet)
                                    && panel.width == width && panel.height == height, "full action row fits");
                            if (safe.bottom() >= open.pet.bottom() + in.dp(6) + height)
                                check(panel.y == open.pet.bottom() + in.dp(6), "prefer the feet");
                            in.showTargets = true;
                            Result pinned = floatingChat(in, false, width, height);
                            check(same(idle.pet, pinned.pet) && pinned.bar == null && pinned.callPanel == null,
                                    "pinned dock does not open controls");
                            if (pinned.workspace != null) {
                                check(inside(safe, pinned.workspace) && inside(safe, pinned.session)
                                        && apart(pinned.pet, pinned.workspace) && apart(pinned.pet, pinned.session),
                                        "pinned targets remain independent");
                            }
                            Result all = floatingChat(in, true, width, height);
                            check(same(panel, all.callPanel), "targets never displace call controls");
                            if (all.workspace != null)
                                check(apart(panel, all.workspace) && apart(panel, all.session), "no panel overlap");
                            in.dragging = true;
                            Result drag = floatingChat(in, true, width, height);
                            check(same(drag.pet, idle.pet) && drag.workspace == null && drag.callPanel == null
                                    && drag.bar == null && drag.reply == null, "drag clears all other layers");
                            Input standby = new Input(safe, density, anchor, OPEN);
                            standby.sizeDp = preferred;
                            standby.compactTargets = true;
                            Result options = floatingChat(standby, true, 0, 0);
                            if (options.workspace != null)
                                check(options.workspace.width == in.dp(48) && options.session.width == in.dp(48),
                                        "icon targets keep their hit width");
                            check(same(options.pet, idle.pet) && options.bar != null, "idle options fit");
                            verify(standby, options);
                        }
                    }
                }
            }
        }
    }

    private static void sharingAvatar() {
        for (float d : new float[]{1, 1.875f, 2.75f, 3.5f}) {
            for (int[] screen : new int[][]{{393, 790}, {852, 320}}) {
                Box safe = new Box(12, 44, Math.round(screen[0]*d), Math.round(screen[1]*d));
                for (float edge : new float[]{0f, .5f, 1f}) {
                    for (V5Toolbar bar : new V5Toolbar[]{OPEN, CALL}) {
                        Input in = new Input(safe, d, new Anchor(edge, edge, false), bar);
                        in.sizeDp = 240;
                        Result normal = place(in);
                        in.sharing = true;
                        in.keepAvatar = true;
                        in.replyWidth = in.replyHeight = in.dp(128);
                        Result tiny = floatingChat(in, false, in.dp(150), in.dp(48));
                        check(inside(safe, tiny.pet) && tiny.pet.width == 200 && tiny.pet.height == 200,
                                "sharing uses physical pixels");
                        check(tiny.workspace == null && tiny.session == null && tiny.bar == null
                                && tiny.hits.isEmpty() && tiny.reply == null && tiny.callPanel == null,
                                "no invisible targets, toolbar or bubbles");
                        in.fitReply = true;
                        Result notice = floatingChat(in, false, in.dp(150), in.dp(48));
                        check(same(tiny.pet, notice.pet) && notice.bar == null && notice.callPanel == null
                                && notice.reply != null && inside(safe, notice.reply) && apart(tiny.pet, notice.reply),
                                "collapsed recording notice is independent of controls");
                        in.fitReply = false;
                        Anchor drop = tiny.drop(safe.x, safe.bottom() - tiny.pet.height, false);
                        check(drop.x == 0 && drop.y == 1, "entire display available for sharing drag");
                        Result open = floatingChat(in, true, in.dp(150), in.dp(48));
                        check(same(tiny.pet, open.pet) && open.workspace == null && open.session == null,
                                "tap keeps avatar in place without shortcuts");
                        check(open.reply != null && inside(safe, open.reply) && apart(open.pet, open.reply),
                                "notice available on demand");
                        Box controls = open.callPanel;
                        check(controls != null && inside(safe, controls) && apart(controls, open.pet)
                                && apart(controls, open.reply), "tap keeps avatar reachable");
                        check(open.bar == null && open.hits.isEmpty(), "one row even before voice starts");
                        Result menu = liveSheet(in, in.dp(294), in.dp(360));
                        check(menu.pet.width == 200 && menu.pet.height == 200 && menu.reply != null,
                                "sharing menu keeps small pet");
                        in.sharing = in.keepAvatar = false;
                        in.replyWidth = in.replyHeight = 0;
                        Result restored = place(in);
                        check(same(normal.pet, restored.pet) && restored.workspace != null && restored.session != null,
                                "usual size, anchor and both shortcuts restored");
                    }
                }
            }
        }
    }

    private static void sharingBounds() {
        for (float d : new float[]{.75f, 1, 2.75f, 3.5f}) {
            for (int[] screen : new int[][]{{199, 710}, {710, 120}, {200, 200}, {1080, 2100}, {2100, 1080}}) {
                Box safe = new Box(12, 44, screen[0], screen[1]);
                for (V5Toolbar bar : new V5Toolbar[]{OPEN, CALL, V5Toolbar.call("listening", false, false, true)}) {
                    Input in = new Input(safe, d, RIGHT, bar);
                    in.sharing = true;
                    in.sizeDp = MAX_DP;
                    for (int h : new int[]{safe.height, 90, safe.height}) {
                        in.imeTop = safe.y + h;
                        Result r = floatingChat(in, false, in.dp(150), in.dp(48));
                        int expected = Math.min(200, Math.min(safe.width, h));
                        check(inside(r.usable, r.pet) && r.pet.width == expected && r.pet.height == expected,
                                "sharing square fits the physical short edge, including keyboard changes");
                        check(r.bar == null && r.callPanel == null && r.workspace == null && r.session == null
                                && r.hits.isEmpty(), "compact state leaves only the pet");
                    }
                }
            }
        }
        for (float x : new float[]{0, .5f, 1}) {
            Input landscape = new Input(new Box(0, 0, 852, 280), 1, new Anchor(x, .5f, false), CALL);
            landscape.sharing = true;
            landscape.replyWidth = landscape.replyHeight = 128;
            Result idle = floatingChat(landscape, false, 0, 0);
            Result controls = floatingChat(landscape, true, 0, 0);
            check(controls.hits.containsKey(HANG_UP) && controls.reply != null && controls.reply.height == 128,
                    "short landscape keeps hang-up and sharing notice reachable");
            check(same(idle.pet, controls.pet), "side controls keep sharing anchor");
            verify(landscape, controls);
        }
    }

    private static void floatingShare() {
        for (float d : new float[]{1, 2.75f, 3.5f}) {
            for (int[] screen : new int[][]{{393, 790}, {320, 500}, {852, 300}, {304, 212}}) {
                Box bounds = new Box(10, 33, Math.round(screen[0]*d), Math.round(screen[1]*d));
                for (float x : new float[]{0, .5f, 1}) {
                    for (V5Toolbar bar : new V5Toolbar[]{CALL, OPEN}) {
                        Input in = new Input(bounds, d, new Anchor(x, 0, false), bar);
                        in.sizeDp = 400;
                        in.keepAvatar = true;
                        Result normal = place(in);
                        int w = Math.min(bounds.width, in.dp(336));
                        Result menu = liveSheet(in, w, in.dp(540));
                        verify(in, menu);
                        check(menu.pet != null && menu.reply != null && menu.reply.height >= in.dp(44),
                                "live menu scrolls without hiding the avatar");
                        check(bar != CALL || menu.hits.containsKey(HANG_UP), "live hang-up");
                        check(in.sizeDp == 400 && same(normal.pet, place(in).pet), "restore position and size");
                        in.fitReply = true;
                        in.replyWidth = in.dp(260);
                        in.replyHeight = in.dp(208);
                        Result reply = place(in);
                        verify(in, reply);
                        check(reply.pet != null && reply.reply != null && reply.reply.height >= in.dp(44),
                                "stop sharing stays reachable beside the avatar");
                    }
                }
            }
        }
    }

    private static void largeAvatar() {
        for (boolean left : new boolean[]{true, false}) {
            Anchor anchor = new Anchor(left ? 0 : 1, .5f, left);
            Input wide = phone(768, anchor, CALL);
            wide.sizeDp = 400;
            Result original = place(wide);
            check(original.pet.width == 400 && original.workspace != null, "full 400");
            verify(wide, original);
            wide.panel = Panel.SESSION;
            Result side = place(wide);
            check(side.panel != null && side.visibleRows == 4, "400 side list");
            verify(wide, side);
            wide.panel = Panel.NONE;
            for (int width : new int[]{240, 320, 360, 393, 400, 430}) {
                Input narrow = phone(width, anchor, OPEN);
                narrow.sizeDp = 400;
                Result fit = place(narrow);
                check(fit.pet != null && fit.pet.width == Math.min(width,400)
                        && fit.pet.height == fit.pet.width && fit.workspace != null, "temporary width fit");
                check(fit.left == left && narrow.sizeDp == 400, "retain preference");
                verify(narrow, fit);
                narrow.panel = Panel.WORKSPACE;
                Result picker = place(narrow);
                check(picker.panel == null && picker.fallback == Fallback.PANEL_WIDTH, "large picker sheet");
                verify(narrow, picker);
                narrow.panel = Panel.NONE;
                check(same(place(narrow).pet, fit.pet), "restore after picker");
            }
            Input land = new Input(new Box(18, 24, 852, 320), 1, anchor, CALL.editor());
            land.sizeDp = 400;
            Result fit = place(land);
            check(fit.pet != null && fit.pet.width == 220 && fit.workspace != null, "rotate with targets");
            check(fit.hits.containsKey(HANG_UP) && fit.hits.containsKey(END_AND_SEND), "editor actions");
            verify(land, fit);
            land.imeTop = 24 + 160;
            Result typing = place(land);
            check(typing.pet == null && typing.hits.containsKey(HANG_UP), "tiny IME area");
            verify(land, typing);
            land.imeTop = land.safe.bottom();
            check(same(place(land).pet, fit.pet) && same(place(wide).pet, original.pet), "rotate back");
            land.replyWidth = 400;
            land.replyHeight = 200;
            land.fitReply = true;
            Result reply = place(land);
            check(reply.reply.height == 44 && reply.workspace != null && reply.hits.containsKey(HANG_UP),
                    "readable reply and call controls");
            verify(land, reply);
            land.hideAvatar = true;
            Result sheet = place(land);
            check(sheet.pet == null && sheet.workspace == null && sheet.bar.bottom() == land.safe.bottom()
                    && sheet.hits.containsKey(HANG_UP), "sheet keeps live toolbar");
            verify(land, sheet);
            land = new Input(land.safe, 1, anchor, CALL);
            land.sizeDp = 400;
            land.fitReply = true;
            land.replyWidth = 400;
            land.replyHeight = 200;
            land.panel = Panel.SESSION;
            Result list = place(land);
            check(list.panel != null && list.reply.width <= list.pet.width, "reply beside landscape list");
            verify(land, list);
        }
    }

    private static void pickers() {
        Input in = phone(393, RIGHT, OPEN);
        in.panel = Panel.WORKSPACE;
        Result r = place(in);
        check(r.panel.width == 188 && r.panel.right() + 10 == r.pet.x, "left panel");
        check(r.rows.height == 176 && r.visibleRows == 4, "four rows");
        in.sizeDp = 200;
        check(place(in).panel.width == 163, "large pet on 393");
        in.sizeDp = 120;
        check(place(in).panel.right() + 10 == place(in).workspace.x, "small pet reserves 144");
        in = phone(393, new Anchor(0, 1, true), CALL);
        in.panel = Panel.SESSION;
        check(place(in).panel.x == 180, "right panel");
        in.minPanelWidth = 189;
        check(place(in).fallback == Fallback.PANEL_WIDTH, "large type");
        for (int width : new int[]{320, 360, 365, 366, 393}) {
            in = phone(width, CENTER, OPEN);
            in.fullscreen = true;
            in.sizeDp = 200;
            Box saved = place(in).pet;
            in.panel = Panel.WORKSPACE;
            r = place(in);
            check(r.panelMaxWidth == width - 230, "computed capacity");
            if (width < 366) {
                check(r.fallback == Fallback.PANEL_WIDTH && r.panel == null && same(saved, r.pet),
                        "native picker, no preemptive move");
            } else {
                check(r.temporarilyDocked && r.panel.right() < r.pet.x, "midpoint respects last right");
            }
            in.panel = Panel.NONE;
            check(same(saved, place(in).pet), "close restores center");
        }
        in = phone(393, new Anchor(0.5f, 0, true), OPEN);
        in.panel = Panel.WORKSPACE;
        check(place(in).temporarilyDocked && place(in).panel.x == 180, "midpoint last left");
        in = phone(393, new Anchor(0.25f, 0, true), OPEN);
        in.panel = Panel.SESSION;
        r = place(in);
        check(!r.temporarilyDocked && r.panel.width == 150, "actual room, no needless snap");
        in.rowHeight = 84;
        in.imeTop = 256;
        check(place(in).visibleRows == 2, "exactly two");
        in.imeTop = 255;
        check(place(in).fallback == Fallback.PANEL_HEIGHT, "unreadable");
    }

    private static void messagesAndIme() {
        Input in = phone(393, RIGHT, CALL);
        Box pet = place(in).pet;
        in.userWidth = 72;
        in.userHeight = 40;
        in.replyWidth = 900;
        in.replyHeight = 110;
        Result r = place(in);
        check(r.user.width == 72 && r.reply.width == 283 && r.user.right() == r.reply.right(), "wrap");
        check(r.user.bottom() + 7 == r.reply.y && r.reply.bottom() + 12 == r.bar.y, "bubble gaps");
        in.replyHeight = 4000;
        r = place(in);
        check(r.user == null && r.reply.height == r.bubbleMaxHeight && same(pet, r.pet), "scroll long reply");
        in = phone(393, CENTER, CALL);
        in.fullscreen = true;
        in.replyWidth = 600;
        in.replyHeight = 40;
        check(place(in).reply.width == 312, "fullscreen cap");
        in = new Input(new Box(25, 44, 360, 700), 1, RIGHT, CALL.editor());
        in.imeTop = 310;
        r = place(in);
        check(r.usable.height == 266 && r.pet != null && r.workspace != null, "safe area");
        check(r.hits.containsKey(CLOSE) && r.hits.containsKey(END_AND_SEND) && r.hits.containsKey(HANG_UP)
                && r.hits.get(DRAFT).width == 174, "editing and end");
        Input resized = new Input(new Box(25, 44, 360, 266), 1, RIGHT, CALL.editor());
        resized.imeTop = 310;
        check(same(r.bar, place(resized).bar), "do not subtract IME twice");
        in.imeTop = 254;
        check(place(in).workspace == null && place(in).pet != null, "fold targets");
        in.imeTop = 230;
        in.replyWidth = 250;
        in.replyHeight = 300;
        r = place(in);
        check(r.fallback == Fallback.AVATAR && r.pet == null && inside(r.usable, r.hits.get(HANG_UP)),
                "short landscape retains controls");
        check(r.reply.height == 130 && r.reply.bottom() + 12 == r.bar.y, "remaining space above editor");
        in.imeTop = 74;
        check(place(in).fallback == Fallback.CONTROLS && place(in).bar == null, "host handoff");
        in.imeTop = 744;
        check(place(in).pet.width == 160 && place(in).workspace != null, "IME dismissed");
    }

    private static void positioning() {
        Anchor migrated = Anchor.legacy(552, 1100, 838, 2200, null);
        check(migrated.x == 1 && migrated.y == 0.5f, "old px to right");
        check(Anchor.legacy(552, 0, 838, 0, true).x == 0, "explicit side wins");
        Input in = phone(393, migrated, OPEN);
        Result before = place(in);
        in.dragging = true;
        in.panel = Panel.MORE;
        Result moving = place(in);
        check(moving.panel == null && moving.workspace == null && moving.bar == null
                && same(moving.pet, before.pet), "only avatar while dragging");
        Anchor free = before.drop(72, 346, false);
        check(place(phone(393, free, OPEN)).pet.x == 72 && free.y == 0.5f, "free drop");
        Input preview = phone(393, free, OPEN);
        preview.dragging = true;
        Result dragged = place(preview);
        check(dragged.pet.x == 72 && dragged.pet.y == 346 && dragged.pet.width == before.pet.width
                && dragged.bar == null, "move tracks pointer without resizing");
        Anchor snapped = before.drop(72, 346, true);
        check(snapped.x == 0 && snapped.lastLeft && snapped.y == 0.5f, "snap left");
        Result rotated = place(new Input(new Box(30, 12, 852, 360), 1, snapped, OPEN));
        check(rotated.pet.x == 40 && rotated.pet.y == 112, "rotation");
        Anchor off = rotated.drop(2000, -500, false);
        check(off.x == 1 && off.y == 0, "clamped drop");
        check(same(before.pet, place(phone(393, migrated, OPEN)).pet), "cancel restores original");
    }

    private static void verify(Input in, Result r) {
        Box[] layers = {r.pet, r.bar, r.workspace, r.session, r.panel, r.user, r.reply};
        for (int i = 0; i < layers.length; i++) {
            if (layers[i] == null) continue;
            check(inside(r.usable, layers[i]), "outside usable");
            for (int j = 0; j < i; j++) {
                if (layers[j] != null) check(apart(layers[i], layers[j]), "overlap");
            }
        }
        if (r.panel != null) {
            check(inside(r.panel, r.rows) && r.visibleRows >= 2 && r.visibleRows <= 4, "rows");
            check(r.panel.width >= in.dp(136) && r.panel.width <= in.dp(188), "width");
        }
        if (r.bar == null) {
            check(in.dragging || r.fallback == Fallback.CONTROLS, "missing bar");
            return;
        }
        int last = r.bar.x;
        for (V5Toolbar.Action action : in.toolbar.actions) {
            Box b = r.hits.get(action);
            check(inside(r.bar, b) && b.x >= last && b.height == in.dp(44), "hit slot");
            last = b.right();
            if (action == DRAFT) continue;
            Box icon = r.icons.get(action);
            check(b.width == in.dp(44) && inside(b, icon)
                    && icon.width == in.dp(20) && icon.height == in.dp(20), "fixed glyph");
        }
        check(last == r.bar.right(), "toolbar extent");
    }

    private static void matrix() {
        Random rng = new Random(20261215);
        int[] widths = {100, 132, 176, 240, 320, 360, 393, 768, 1024};
        float[] densities = {0.75f, 1, 1.5f, 2.625f, 2.75f, 3.5f};
        V5Toolbar[] bars = {OPEN, OPEN.editor(), CALL, CALL.editor(), V5Toolbar.idle(false, false)};
        for (int i = 0; i < CASES; i++) {
            float d = densities[rng.nextInt(densities.length)];
            Box safe = new Box(23, 61, Math.round(widths[rng.nextInt(widths.length)] * d),
                    Math.round((150 + rng.nextInt(800)) * d));
            Input in = new Input(safe, d, new Anchor(rng.nextFloat(), rng.nextFloat(), true),
                    bars[rng.nextInt(bars.length)]);
            in.fullscreen = rng.nextBoolean();
            in.showTargets = rng.nextBoolean();
            in.dragging = i % 17 == 0;
            in.fitReply = i % 2 == 0;
            in.sizeDp = 120 + rng.nextInt(29) * 10;
            in.panel = Panel.values()[i % 4];
            in.userWidth = in.replyWidth = in.dp(450);
            in.userHeight = in.dp(110);
            in.replyHeight = in.dp(120);
            in.rowHeight = in.dp(44 + rng.nextInt(40));
            if (i % 3 == 0) in.imeTop = safe.bottom() - in.dp(rng.nextInt(350));
            try {
                verify(in, place(in));
                if (!in.fullscreen && !in.toolbar.editing() && !in.dragging) {
                    in.keepAvatar = true;
                    verify(in, place(in));
                    verify(in, liveSheet(in, Math.min(safe.width, in.dp(336)), in.dp(540)));
                }
            } catch (AssertionError e) {
                throw new AssertionError("matrix case " + i, e);
            }
        }
    }

    public static void main(String[] args) {
        controls();
        floatingActions();
        sharingAvatar();
        sharingBounds();
        floatingShare();
        largeAvatar();
        pickers();
        messagesAndIme();
        positioning();
        matrix();
        System.out.println("V5 geometry scenarios and " + CASES + " deterministic layout checks passed");
    }
}
