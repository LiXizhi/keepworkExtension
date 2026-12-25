package com.keepwork.mobile;

import android.content.Context;
import android.graphics.PixelFormat;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;
import android.view.WindowInsets;
import static android.view.WindowManager.LayoutParams.*;
import static com.keepwork.mobile.CompanionPicker.dp;
import static com.keepwork.mobile.V5OverlayLayout.*;

/** No screen-sized touch surface. Each layer wraps its own visible controls. */
final class FloatingCompanion implements CompanionSurface.Host {
    final CompanionSurface surface;
    private final Context context;
    private final WindowManager wm;
    private final WindowManager.LayoutParams pet, controls, bubbles, tools;
    private final WindowManager.LayoutParams callWindow;
    private final SurfaceFloatingPanel panel;
    private final OverlayPetView avatar;
    private final CompanionMark mark;
    private CompanionSignal signal, pressedSignal;
    private long pressedSelection;
    private int imeHeight;
    private Anchor anchor;
    private PhoneScreenService sharing;
    private Anchor sharingAnchor;
    private boolean wasCalling, asking, timed;
    private final Runnable hideControls = this::hideControls;
    private Result last;
    private final OverlayDragHelper drag;
    private final Runnable console, close;
    private boolean hidden, disposed, editor, imeVisible, wasPeeking;
    private int screenPrompts;

    FloatingCompanion(Context context, CompanionSession s, WindowManager wm, WindowManager.LayoutParams pet,
                      OverlayDragHelper drag, OverlayPetView avatar, Runnable console, Runnable close) {
        this.context = context;
        this.wm = wm;
        this.pet = pet;
        this.drag = drag;
        this.avatar = avatar;
        tools = params("语音工具栏");
        callWindow = params("白饭军团 · 通话与画面共享");
        this.console = console;
        this.close = close;
        controls = params("白饭军团 · 语音与目标");
        bubbles = params("白饭军团 · 对话");
        surface = new CompanionSurface(context, s, this);
        panel = new SurfaceFloatingPanel(context,surface);
        mark = surface.tools == null ? null : avatar.installMarks();
        if (surface.tools != null) {
            // A press beginning on the bubble follows the very same drag/hold path
            // as a press on the character. Only a completed click may start voice.
            View.OnTouchListener gestures = drag.listener();
            mark.setOnTouchListener((view, event) -> {
                if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
                    pressedSignal = signal;
                    pressedSelection = s.selectionEpoch();
                }
                boolean handled = gestures.onTouch(view, event);
                if (event.getActionMasked() == MotionEvent.ACTION_UP ||
                        event.getActionMasked() == MotionEvent.ACTION_CANCEL) pressedSignal = null;
                return handled;
            });
            mark.setOnClickListener(v -> {
                if (!visiblePet() || !surface.chat() || mark.getVisibility() != View.VISIBLE ||
                        signal != CompanionMark.signal(surface) ||
                        (pressedSignal != null && (pressedSignal != signal || pressedSelection != s.selectionEpoch()))) return;
                switch (signal) {
                    case IDLE: case ASK: case ALERT: case PAUSE: surface.tapSignal(signal); break;
                    default: surface.tapPet();
                }
            });
            android.content.SharedPreferences prefs = V5Placement.prefs(context);
            anchor = new Anchor(prefs.getFloat("v5-x",1f), prefs.getFloat("v5-y",.55f),
                    prefs.getBoolean("v5-left",false));
            hidden = V5Stage.visible();
            if (hidden) { avatar.setVisibility(View.GONE); avatar.setAnimVisible(false); }
            if (android.os.Build.VERSION.SDK_INT >= 30) surface.tools.setOnApplyWindowInsetsListener(this::ime);
            else {
                surface.popup.getViewTreeObserver().addOnGlobalLayoutListener(() -> legacyIme(surface.popup));
                surface.tools.getViewTreeObserver().addOnGlobalLayoutListener(() -> legacyIme(surface.tools));
            }
        }
        surface.dock.addOnLayoutChangeListener((v,l,t,r,b,ol,ot,or,ob) -> {
            if (r-l != or-ol || b-t != ob-ot) v.post(this::move);
        });
        surface.popup.addOnLayoutChangeListener((v,l,t,r,b,ol,ot,or,ob) -> {
            // EditText can finish wrapping while WindowManager is in layout.
            // Re-anchor from the new size after this pass, including IME dismissal.
            if (r-l != or-ol || b-t != ob-ot) v.post(this::move);
        });
        if (android.os.Build.VERSION.SDK_INT >= 30) {
            if (surface.tools != null) surface.popup.setOnApplyWindowInsetsListener(this::ime);
            else surface.popup.setOnApplyWindowInsetsListener((view, insets) -> {
                boolean visible = insets.isVisible(WindowInsets.Type.ime());
                if (imeVisible != visible) {
                    imeVisible = visible;
                    view.post(this::move);
                }
                return view.onApplyWindowInsets(insets);
            });
        }
        surface.attach();
    }

    private static WindowManager.LayoutParams params(String title) {
        WindowManager.LayoutParams p = new WindowManager.LayoutParams(WRAP_CONTENT, WRAP_CONTENT,
                TYPE_APPLICATION_OVERLAY, FLAG_NOT_TOUCH_MODAL | FLAG_NOT_FOCUSABLE | FLAG_SECURE, PixelFormat.TRANSLUCENT);
        p.gravity = Gravity.TOP | Gravity.START;
        // Interpolating the old origin while applying the new width can
        // push a growing subtitle past the edge for several frames.
        if (android.os.Build.VERSION.SDK_INT >= 34) p.setCanPlayMoveAnimation(false);
        p.softInputMode = SOFT_INPUT_ADJUST_RESIZE;
        p.setTitle(title);
        return p;
    }

    void show(boolean visible) {
        hidden = !visible;
        if (hidden) surface.silenceReply();
        if (hidden && surface.tools != null) {
            drag.cancelPending();
            avatar.onDragEnd();
            if (editor) surface.show(CompanionSurface.Page.CHAT);
        }
        move();
    }

    // All callers run on the main thread. Two Activity lifetimes may overlap,
    // so only the last release restores the current session's controls.
    Runnable holdScreenPrompt() {
        if (++screenPrompts == 1) {
            if (drag.isDragging()) avatar.onDragEnd();
            drag.cancelPending();
            move();
            onPetMoved.run();
        }
        return () -> {
            if (--screenPrompts == 0 && !disposed) {
                move();
                onPetMoved.run();
            }
        };
    }

    // Use a separate window layout even on rotation or late drag callbacks.
    // The saved anchor, preferred size and normal touch flags stay untouched.
    WindowManager.LayoutParams petLayout() {
        if (screenPrompts == 0) return pet;
        WindowManager.LayoutParams small = new WindowManager.LayoutParams();
        small.copyFrom(pet);
        OverlayBounds bounds = drag.viewport();
        small.width = small.height = Math.max(1, Math.min(dp(context, 56),
                Math.min(bounds.width, bounds.height / 5)));
        small.gravity = Gravity.TOP | Gravity.END;
        small.x = small.y = 0;
        small.flags |= FLAG_NOT_TOUCHABLE;
        if (android.os.Build.VERSION.SDK_INT >= 34) small.setCanPlayMoveAnimation(false);
        return small;
    }

    void move() { layout(editor); }

    boolean visiblePet() {
        return !hidden && !disposed && screenPrompts == 0 && avatar.isAttachedToWindow()
                && avatar.isShown() && avatar.getWindowVisibility() == View.VISIBLE;
    }

    boolean toggleControls() {
        if (mark == null || !surface.chat() || !visiblePet()) return false;
        surface.toggle();
        return true;
    }

    private void hideControls() {
        timed = false;
        if (disposed || !surface.chat() || !surface.expanded || surface.s.switching) return;
        // A timeout must never cancel a selection, dismiss consent or change voice state.
        surface.expanded = false;
        surface.changed();
    }

    private void syncControls(boolean sharingChanged) {
        boolean call = surface.s.calling();
        boolean blocked = hidden || drag.isDragging() || screenPrompts != 0;
        boolean invite = !blocked && surface.chat() && surface.s.showScreenPrompt();
        boolean reveal = invite && !asking;
        asking = invite;
        if (surface.chat() && (reveal || blocked || sharingChanged || call != wasCalling)) {
            if (surface.expanded != reveal) {
                surface.expanded = reveal;
                surface.changed();
            }
        }
        if (wasCalling && !call && !blocked && visiblePet() && surface.voiceFailure())
            android.widget.Toast.makeText(context, surface.s.status, android.widget.Toast.LENGTH_LONG).show();
        wasCalling = call;
        boolean shouldTime = !blocked && surface.chat() && surface.expanded && !surface.s.switching;
        if (timed == shouldTime && !reveal) return;
        surface.s.main.removeCallbacks(hideControls);
        timed = shouldTime;
        if (!timed) return;
        int timeout = 6000;
        android.view.accessibility.AccessibilityManager access =
                context.getSystemService(android.view.accessibility.AccessibilityManager.class);
        if (android.os.Build.VERSION.SDK_INT >= 29 && access != null)
            timeout = access.getRecommendedTimeoutMillis(timeout,
                    android.view.accessibility.AccessibilityManager.FLAG_CONTENT_CONTROLS);
        surface.s.main.postDelayed(hideControls, timeout);
    }

    @Override public void layout(boolean focus) {
        editor = focus;
        if (disposed) return;
        PhoneScreenService active = PhoneScreenService.active();
        boolean sharingChanged = sharing != active;
        if (sharingChanged) {
            if (drag.isDragging()) avatar.onDragEnd();
            drag.cancelPending();
            sharing = active;
            sharingAnchor = active == null ? null : anchor;
        }
        if (mark != null) syncControls(sharingChanged);
        avatar.setDragonQuiet(hidden || !surface.chat() || surface.peeking());
        if (screenPrompts != 0 || hidden || drag.isDragging() || !surface.s.enabled("overlayV2")) {
            remove(panel);
            remove(surface.dock);
            remove(surface.popup);
            if (surface.tools != null) remove(surface.tools);
            return;
        }
        if (surface.tools != null) {
            layoutV5(focus);
            return;
        }
        OverlayBounds viewport = drag.viewport();
        boolean left = viewport.width > pet.width ? pet.x <= (viewport.width - pet.width) / 2
                : V5Placement.prefs(context).getBoolean("overlay-docked-left", false);
        if (surface.left != left) { surface.left = left; surface.changed(); }
        int gap = dp(context, 5);
        int maxWidth = Math.max(1, viewport.width - 2 * gap);
        boolean open = surface.popup.getVisibility() == View.VISIBLE;
        // Use the same editor width for measuring and for the actual window.
        // Otherwise WRAP_CONTENT can expand when typing and change the line count.
        int popupWidth = focus ? Math.min(maxWidth, dp(context, 336)) : maxWidth;
        int h = open ? measure(surface.popup, popupWidth, viewport.height) : 0;
        int dh = measure(surface.dock, maxWidth, Math.max(1, viewport.height - gap - 1));
        int dw = surface.dock.getMeasuredWidth();
        int requested = dp(context, V5Placement.size(context, false, avatar.roleId()));
        int reserve = open ? Math.min(h, dp(context, 156)) + gap : 0;
        int edge = viewport.fitEdgePet(requested, dp(context, CLASSIC_DP), dw, dh, gap, reserve);
        OverlayBounds b = new OverlayBounds(viewport.width, viewport.height, edge, edge);
        int x = b.edgeX(left);
        OverlayBounds.Placement p = b.place(x, pet.y, dw, dh, h, gap);
        if (pet.y != p.petY || pet.x != x || pet.width != edge) {
            drag.resize(edge);
            pet.width = pet.height = edge;
            pet.x = x;
            pet.y = p.petY;
            surface.s.main.post(() -> { if (!disposed) onPetMoved.run(); });
        }
        controls.x = p.dockX;
        controls.y = p.dockY;
        controls.width = dw;
        controls.height = dh;
        controls.flags = FLAG_NOT_TOUCH_MODAL | FLAG_NOT_FOCUSABLE | (surface.s.target.host == null || surface.testTarget() ? 0 : FLAG_SECURE);
        // HyperOS independently moves each resize window above the IME. The
        // shortcut bar must not sit on top of the last editable search results.
        if (focus && (imeVisible || android.os.Build.VERSION.SDK_INT < 30)) remove(surface.dock);
        else place(surface.dock, controls);
        if (!open || p.popupHeight == 0) { remove(surface.popup); return; }
        // Anchor the physical edge in the same WindowManager pass that
        // resolves WRAP_CONTENT. A subtitle can grow between two layouts.
        bubbles.gravity = Gravity.TOP | (left ? Gravity.LEFT : Gravity.RIGHT);
        bubbles.x = gap;
        bubbles.y = p.popupY;
        bubbles.width = focus ? popupWidth : WRAP_CONTENT;
        bubbles.height = p.popupHeight < h ? p.popupHeight : WRAP_CONTENT;
        bubbles.flags = FLAG_NOT_TOUCH_MODAL | (surface.showingGreeting() || surface.testPanel() ? 0 : FLAG_SECURE)
                | (focus ? 0 : FLAG_NOT_FOCUSABLE);
        place(surface.popup, bubbles);
    }

    private void legacyIme(View v) {
        if (disposed || hidden || !editor || !v.isAttachedToWindow() || (v == surface.tools) != surface.editorBar()) return;
        android.graphics.Rect visible = new android.graphics.Rect();
        v.getWindowVisibleDisplayFrame(visible);
        int diff = drag.viewport().height - visible.height();
        int height = diff > dp(context,96) ? diff : 0;
        if (imeHeight != height) {
            imeHeight = height;
            v.post(this::move);
        }
    }

    private WindowInsets ime(View v, WindowInsets insets) {
        if (android.os.Build.VERSION.SDK_INT >= 30 && editor && (v == surface.tools) == surface.editorBar()) {
            int height = Math.max(0, insets.getInsets(WindowInsets.Type.ime()).bottom -
                    insets.getInsetsIgnoringVisibility(WindowInsets.Type.systemBars()).bottom);
            if (imeHeight != height) {
                imeHeight = height;
                v.post(this::move);
            }
        }
        return v.onApplyWindowInsets(insets);
    }

    void drop(int x, int y) {
        if (last == null) return;
        if (sharing != null) {
            // Dragging the small pet must not overwrite the usual size or position.
            sharingAnchor = last.drop(x, y, surface.s.enabled("v5-snap"));
            move();
            return;
        }
        anchor = last.drop(x, y, surface.s.enabled("v5-snap"));
        V5Placement.prefs(context).edit().putFloat("v5-x",anchor.x).putFloat("v5-y",anchor.y)
                .putBoolean("v5-left",anchor.lastLeft).apply();
        move();
    }

    // Icons do not depend on font scale. Keep the editor and non-chat sheets independent.
    boolean compactCall() {
        return surface.tools != null && surface.chat() && !surface.peeking()
                && (surface.s.calling() || PhoneScreenService.active() != null);
    }

    private void layoutV5(boolean focus) {
        if (!focus) imeHeight = 0;
        OverlayBounds b = drag.viewport();
        int height = Math.max(1,b.height - imeHeight);
        boolean minimal = surface.chat() && !surface.expanded;
        boolean compact = !minimal && compactCall();
        if (compact) {
            panel.bind();
            measure(panel, b.width, height);
        }
        V5Placement stage = new V5Placement(surface,b.width,height,
                sharing == null ? anchor : sharingAnchor, minimal, compact ? panel : null);
        last = stage.layout;
        boolean peek = surface.peeking();
        signal = CompanionMark.signal(surface);
        boolean showSignal = surface.chat() && !peek && (signal != CompanionSignal.IDLE || minimal);
        if (showSignal) mark.setSignal(signal);
        mark.setVisibility(showSignal ? View.VISIBLE : View.GONE);
        avatar.setSharingMode(sharing != null, surface.expanded, last.left);
        if (peek && !wasPeeking) avatar.peekDragon();
        wasPeeking = peek;
        if (surface.left != last.left) { surface.left = last.left; surface.changed(); }
        Box position = last.pet;
        int visibility = position == null ? View.GONE : View.VISIBLE;
        if (avatar.getVisibility() != visibility) {
            avatar.setVisibility(visibility);
            avatar.setAnimVisible(position != null);
        }
        if (position != null) {
            // Drag and window bounds follow the fitted avatar. Keep the preferred size for restoration.
            int edgeSize = peek ? Math.min(dp(context,56), Math.min(b.width,height)) : position.width;
            drag.resize(edgeSize);
            int x = peek ? (last.left ? 0 : b.width - edgeSize) : position.x;
            if (pet.x != x || pet.y != position.y || pet.width != edgeSize) {
                pet.x = x;
                pet.y = position.y;
                pet.width = pet.height = edgeSize;
                onPetMoved.run();
            }
        }
        boolean typing = surface.editorBar();
        present(panel, callWindow, compact ? last.callPanel : null, false);
        present(surface.tools,tools,peek ? null : last.bar,focus && typing);
        present(surface.dock,controls,peek ? null : stage.targets,false);
        present(surface.popup,bubbles,peek ? null : stage.popup,focus && !typing);
    }

    private void present(View v, WindowManager.LayoutParams p, Box box, boolean focus) {
        if (box == null || box.height <= 0 || box.width <= 0) { remove(v); return; }
        p.gravity = Gravity.TOP | Gravity.LEFT;
        p.x = box.x;
        p.y = box.y;
        p.width = box.width;
        p.height = box.height;
        boolean safe = v == surface.popup ? surface.testPanel() || surface.showingGreeting()
                : v == surface.tools ? !surface.editorBar() || surface.testPanel() : surface.testTarget();
        p.flags = FLAG_NOT_TOUCH_MODAL | (safe ? 0 : FLAG_SECURE) | (focus ? 0 : FLAG_NOT_FOCUSABLE);
        place(v,p);
    }

    Runnable onPetMoved = () -> {};
    private int measure(View view, int width, int height) {
        view.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.AT_MOST),
                View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.AT_MOST));
        return view.getMeasuredHeight();
    }
    private void place(View v, WindowManager.LayoutParams p) {
        try {
            if (v.getParent() == null) wm.addView(v, p);
            else wm.updateViewLayout(v, p);
        } catch (RuntimeException unavailable) {
            surface.s.main.post(() -> { if (!disposed) close.run(); });
        }
    }
    private void remove(View v) {
        if (v.getParent() != null) try { wm.removeViewImmediate(v); } catch (IllegalArgumentException ignored) {}
    }
    @Override public void console() { console.run(); }
    @Override public void close() { close.run(); }
    @Override public void voice(CompanionSession.VoiceRequest request) {
        MainActivity owner = MainActivity.voiceOwner();
        surface.s.start(owner == null ? context : owner, request);
    }
    void destroy() {
        disposed = true;
        surface.s.main.removeCallbacks(hideControls);
        remove(panel);
        surface.detach();
        if (surface.tools != null) remove(surface.tools);
        remove(surface.popup);
        remove(surface.dock);
    }
}
