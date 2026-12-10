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

    static final class Bounds {
        final int left, top, right, bottom;

        Bounds(int left, int top, int right, int bottom) {
            this.left = left;
            this.top = top;
            this.right = Math.max(left, right);
            this.bottom = Math.max(top, bottom);
        }

        int clampX(int x) {
            return Math.max(left, Math.min(right, x));
        }

        int clampY(int y) {
            return Math.max(top, Math.min(bottom, y));
        }

        int snapEdgeX(int x) {
            int mid = left + (right - left) / 2;
            return x <= mid ? left : right;
        }
    }

    interface Callbacks {
        void onMove(int x, int y);
        default void onDragDelta(float dxPx) {}
        void onDragEnd(int finalX, int finalY);
        void onTap();
        void onLongPress();
    }

    private final WindowManager windowManager;
    private final WindowManager.LayoutParams params;
    private final float touchSlopSq;
    private final int viewWidth;
    private final int viewHeight;
    private final Callbacks callbacks;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private int startX, startY;
    private float downX, downY, lastRawX;
    private boolean tracking, dragging, longPressed;
    private final Runnable longPressTask;

    OverlayDragHelper(Context context, WindowManager windowManager, WindowManager.LayoutParams params,
                      int viewWidth, int viewHeight, Callbacks callbacks) {
        this.windowManager = windowManager;
        this.params = params;
        this.viewWidth = viewWidth;
        this.viewHeight = viewHeight;
        this.callbacks = callbacks;
        float slop = ViewConfiguration.get(context).getScaledTouchSlop();
        this.touchSlopSq = slop * slop;
        this.longPressTask = () -> {
            if (tracking && !dragging) {
                longPressed = true;
                tracking = false;
                this.callbacks.onLongPress();
            }
        };
    }

    Bounds safeBounds() {
        if (Build.VERSION.SDK_INT >= 30) {
            WindowMetrics metrics = windowManager.getCurrentWindowMetrics();
            Insets insets = metrics.getWindowInsets().getInsetsIgnoringVisibility(
                    WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            int right = Math.max(insets.left, metrics.getBounds().width() - insets.right - viewWidth);
            int bottom = Math.max(insets.top, metrics.getBounds().height() - insets.bottom - viewHeight);
            return new Bounds(insets.left, insets.top, right, bottom);
        }
        Point size = new Point();
        @SuppressWarnings("deprecation")
        android.view.Display display = windowManager.getDefaultDisplay();
        if (display != null) {
            @SuppressWarnings("deprecation")
            Runnable ignored = () -> display.getSize(size);
            ignored.run();
        }
        return new Bounds(0, 0, Math.max(0, size.x - viewWidth), Math.max(0, size.y - viewHeight));
    }

    View.OnTouchListener listener() {
        return (view, event) -> {
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    cancelPending();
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
                        cancelPending();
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
                        Bounds b = safeBounds();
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
                    boolean wasTracking = tracking;
                    boolean wasDragging = dragging;
                    tracking = false;
                    dragging = false;
                    if (wasDragging) {
                        Bounds b = safeBounds();
                        params.x = b.snapEdgeX(params.x);
                        params.y = b.clampY(params.y);
                        callbacks.onDragEnd(params.x, params.y);
                    } else if (wasTracking) {
                        view.performClick();
                        handler.post(callbacks::onTap);
                    }
                    return true;
                case MotionEvent.ACTION_CANCEL:
                    cancelPending();
                    return true;
                default:
                    return false;
            }
        };
    }

    void cancelPending() {
        handler.removeCallbacks(longPressTask);
        tracking = false;
        dragging = false;
        longPressed = false;
    }
}
