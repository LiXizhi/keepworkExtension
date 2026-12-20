package com.keepwork.mobile;

import android.content.Context;
import android.graphics.Insets;
import android.graphics.Point;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.view.WindowMetrics;
import java.util.UUID;

/**
 * Port of :core OverlayDrag, DragBounds, and OverlayStartGate for the :cloud service overlay.
 * Keeps drag, tap, long-press, safe-insets clamping, and anti-resurrection admission clean.
 */
final class OverlayDragHelper {

    /** Volatile one-use admission token preventing OS ghost resurrection after process restart. */
    static final class StartGate {
        private final String nonce = UUID.randomUUID().toString();
        private long seq = 0L;
        private String pending;

        synchronized String issue() {
            pending = nonce + ":" + (++seq);
            return pending;
        }

        synchronized boolean consume(String token) {
            if (token == null || !token.equals(pending)) return false;
            pending = null;
            return true;
        }

        synchronized void cancel() {
            pending = null;
        }
    }

    interface Callbacks {
        void onMove(int x, int y);
        default void onDragDelta(float dxPx) {}
        void onDragEnd(int finalX, int finalY);
        default void onDragCancel() {}
        void onTap();
        void onLongPress();
    }

    private final WindowManager windowManager;
    private final WindowManager.LayoutParams params;
    private final float touchSlopSq;
    private int viewWidth, viewHeight;
    private final V5PetGesture gesture;
    private Runnable hold;
    private final Callbacks callbacks;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private int startX, startY;
    private float downX, downY, lastRawX;
    private boolean tracking, dragging, longPressed;
    private final Runnable longPressTask;

    OverlayDragHelper(Context context, WindowManager windowManager, WindowManager.LayoutParams params,
                      int viewWidth, int viewHeight, boolean v5, Callbacks callbacks) {
        this.windowManager = windowManager;
        this.params = params;
        this.viewWidth = viewWidth;
        this.viewHeight = viewHeight;
        this.callbacks = callbacks;
        float slop = ViewConfiguration.get(context).getScaledTouchSlop();
        this.touchSlopSq = slop * slop;
        gesture = v5 ? new V5PetGesture((int)slop) : null;
        this.longPressTask = () -> {
            if (tracking && !dragging) {
                longPressed = true;
                tracking = false;
                this.callbacks.onLongPress();
            }
        };
    }

    boolean isDragging() { return dragging; }

    OverlayBounds safeBounds() { return bounds(viewWidth, viewHeight); }

    OverlayBounds viewport() { return bounds(0,0); }

    private OverlayBounds bounds(int viewWidth, int viewHeight) {
        if (Build.VERSION.SDK_INT >= 30) {
            WindowMetrics metrics = windowManager.getCurrentWindowMetrics();
            Insets insets = metrics.getWindowInsets().getInsetsIgnoringVisibility(
                    WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            // TOP|START offsets are relative to the usable window frame. The
            // system already placed its origin below the status bar/cutout.
            return new OverlayBounds(metrics.getBounds().width() - insets.left - insets.right,
                    metrics.getBounds().height() - insets.top - insets.bottom, viewWidth, viewHeight);
        }
        Point size = new Point();
        @SuppressWarnings("deprecation")
        android.view.Display display = windowManager.getDefaultDisplay();
        if (display != null) {
            @SuppressWarnings("deprecation")
            Runnable ignored = () -> display.getSize(size);
            ignored.run();
        }
        return new OverlayBounds(size.x, size.y, viewWidth, viewHeight);
    }

    void resize(int size) { viewWidth = viewHeight = size; }

    private boolean touchV5(View view, MotionEvent event) {
        float x = event.getRawX(), y = event.getRawY();
        V5PetGesture.Event result;
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
                cancelPending();
                long token = gesture.down(x,y);
                startX = params.x;
                startY = params.y;
                lastRawX = downX = x;
                downY = y;
                hold = () -> {
                    if (gesture.hold(token) == V5PetGesture.Event.MORE) callbacks.onLongPress();
                };
                handler.postDelayed(hold, V5PetGesture.HOLD_MS);
                return true;
            case MotionEvent.ACTION_MOVE: result = gesture.move(x,y); break;
            case MotionEvent.ACTION_UP: result = gesture.up(x,y); break;
            case MotionEvent.ACTION_POINTER_DOWN:
            case MotionEvent.ACTION_CANCEL: result = gesture.cancel(); break;
            default: return true;
        }
        if (result == V5PetGesture.Event.NONE) return true;
        if (hold != null) handler.removeCallbacks(hold);
        if (result == V5PetGesture.Event.TAP) {
            view.performClick();
            callbacks.onTap();
        } else if (result == V5PetGesture.Event.CANCEL) {
            if (dragging) {
                dragging = false;
                callbacks.onDragCancel();
            }
        } else {
            OverlayBounds b = safeBounds();
            params.x = b.clampX(startX + Math.round(x - downX));
            params.y = b.clampY(startY + Math.round(y - downY));
            dragging = result == V5PetGesture.Event.MOVE;
            if (dragging) {
                callbacks.onDragDelta(x - lastRawX);
                lastRawX = x;
                callbacks.onMove(params.x,params.y);
            } else callbacks.onDragEnd(params.x,params.y);
        }
        return true;
    }

    View.OnTouchListener listener() {
        if (gesture != null) return this::touchV5;
        return (view, event) -> {
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    finishDrag();
                    if (!Float.isFinite(event.getRawX()) || !Float.isFinite(event.getRawY())) return false;
                    tracking = true;
                    dragging = false;
                    longPressed = false;
                    startX = params.x;
                    startY = params.y;
                    downX = event.getRawX();
                    downY = event.getRawY();
                    lastRawX = downX;
                    handler.postDelayed(longPressTask, ViewConfiguration.getLongPressTimeout());
                    return true;
                case MotionEvent.ACTION_MOVE:
                    if (!tracking) return longPressed;
                    if (!Float.isFinite(event.getRawX()) || !Float.isFinite(event.getRawY())) {
                        finishDrag();
                        return false;
                    }
                    float dx = event.getRawX() - downX;
                    float dy = event.getRawY() - downY;
                    float stepDx = event.getRawX() - lastRawX;
                    lastRawX = event.getRawX();
                    if (!dragging && (dx * dx + dy * dy) > touchSlopSq) {
                        dragging = true;
                        handler.removeCallbacks(longPressTask);
                    }
                    if (dragging) {
                        OverlayBounds b = safeBounds();
                        params.x = b.clampX(startX + Math.round(dx));
                        params.y = b.clampY(startY + Math.round(dy));
                        callbacks.onDragDelta(stepDx);
                        callbacks.onMove(params.x, params.y);
                    }
                    return true;
                case MotionEvent.ACTION_UP:
                    handler.removeCallbacks(longPressTask);
                    if (longPressed) {
                        longPressed = false;
                        return true;
                    }
                    boolean tap = tracking && !dragging;
                    finishDrag();
                    if (tap) {
                        view.performClick();
                        handler.post(callbacks::onTap);
                    }
                    return true;
                case MotionEvent.ACTION_CANCEL:
                    finishDrag();
                    return true;
                default:
                    return false;
            }
        };
    }

    private void finishDrag() {
        boolean moved = dragging;
        cancelPending();
        if (moved) {
            OverlayBounds b = safeBounds();
            params.x = b.edgeX(b.onLeft(params.x));
            params.y = b.clampY(params.y);
            callbacks.onDragEnd(params.x, params.y);
        }
    }

    void cancelPending() {
        if (gesture != null) gesture.cancel();
        if (hold != null) handler.removeCallbacks(hold);
        handler.removeCallbacks(longPressTask);
        tracking = false;
        dragging = false;
        longPressed = false;
    }
}
