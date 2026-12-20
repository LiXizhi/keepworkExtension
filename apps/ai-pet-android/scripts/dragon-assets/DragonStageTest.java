package com.keepwork.mobile;

import java.util.ArrayList;
import java.util.List;
import java.util.function.Consumer;

/** Host-side regression for transforms layered on top of authored WebP frames. */
final class DragonStageTest {
    private static void check(boolean ok, String reason) {
        if (!ok) throw new AssertionError(reason);
    }

    private static void stable(View stage, String label) {
        for (float phase : new float[]{0f, .25f, .5f, .75f, 1f}) {
            ValueAnimator.tick(phase);
            check(stage.neutral(), label + " at " + phase + " scale=" + stage.sx + "/" + stage.sy
                    + " translation=" + stage.x + "/" + stage.y + " rotation=" + stage.angle);
        }
        check(ValueAnimator.running.isEmpty(), label + " leaked an animator");
    }

    public static void main(String[] args) {
        View stage = new View();
        PetMotionController motion = new PetMotionController(stage);
        motion.setState(PetState.IDLE);
        ValueAnimator.tick(.25f);
        check(!stage.neutral(), "lost legacy portrait motion");
        motion.setAutomaticMotion(false);
        stable(stage, "switch to dragon");
        for (PetState pose : PetState.values()) {
            int before = stage.transforms;
            motion.setState(pose);
            motion.setVoiceLevel(1f);
            stable(stage, pose.name());
            check(stage.transforms == before, pose + " triggered an automatic bounce");
        }
        motion.setActive(false);
        motion.setActive(true);
        stable(stage, "resume");
        int before = stage.transforms;
        motion.playTapBounce();
        check(stage.transforms > before, "lost tap feedback");
        stable(stage, "tap settled");
        motion.onDragMove(30f);
        check(!stage.neutral(), "lost drag feedback");
        motion.onDragEnd();
        stable(stage, "drop settled");
        motion.setAutomaticMotion(true);
        motion.setState(PetState.ERROR);
        motion.setAutomaticMotion(false);
        stable(stage, "switch during error shake");
        motion.setAutomaticMotion(true);
        motion.onDragMove(-15f);
        motion.setAutomaticMotion(false);
        check(Handler.pending == null, "stale drag callback");
        stable(stage, "switch during drag");
        motion.setAutomaticMotion(true);
        ValueAnimator.tick(.25f);
        check(!stage.neutral(), "legacy loop did not resume");
        motion.destroy();
        stable(stage, "destroy");
        System.out.println("PASS dragon stage: all poses, voice, visibility, tap, drag and legacy transitions");
    }
}

// Host clock advances only when the test asks. Save property animation endpoints
// synchronously so assertions inspect the settled stage after a touch.
class ValueAnimator {
    static final int INFINITE = -1;
    static final List<ValueAnimator> running = new ArrayList<>();
    private float to, value;
    private boolean repeat;
    private Consumer<ValueAnimator> listener;
    static ValueAnimator ofFloat(float from, float to) {
        ValueAnimator animator = new ValueAnimator();
        animator.to = to;
        return animator;
    }
    static boolean areAnimatorsEnabled() { return true; }
    void setDuration(long ms) {}
    void setRepeatCount(int count) { repeat = count == INFINITE; }
    void setInterpolator(Object i) {}
    void addUpdateListener(Consumer<ValueAnimator> fn) { listener = fn; }
    Object getAnimatedValue() { return value; }
    void start() { running.add(this); }
    void cancel() { running.remove(this); }
    static void tick(float progress) {
        for (ValueAnimator a : new ArrayList<>(running)) {
            a.value = a.to * progress;
            a.listener.accept(a);
            if (!a.repeat && progress >= 1) a.cancel();
        }
    }
}
class DecelerateInterpolator {}
class LinearInterpolator {}
class OvershootInterpolator { OvershootInterpolator(float tension) {} }
class Looper { static Looper getMainLooper() { return null; } }
class Handler {
    static Runnable pending;
    Handler(Looper l) {}
    void postDelayed(Runnable r, long ms) { pending = r; }
    void removeCallbacks(Runnable r) { if (pending == r) pending = null; }
}
class View {
    float sx = 1, sy = 1, x, y, angle;
    final float density = 2f;
    int transforms;
    boolean neutral() { return sx == 1 && sy == 1 && x == 0 && y == 0 && angle == 0; }
    private void record() { if (!neutral()) transforms++; }
    View getResources() { return this; }
    View getDisplayMetrics() { return this; }
    void setScaleX(float v) { sx = v; record(); }
    void setScaleY(float v) { sy = v; record(); }
    void setRotation(float v) { angle = v; record(); }
    void setTranslationX(float v) { x = v; record(); }
    void setTranslationY(float v) { y = v; record(); }
    View animate() { return this; }
    View scaleX(float v) { setScaleX(v); return this; }
    View scaleY(float v) { setScaleY(v); return this; }
    View translationX(float v) { setTranslationX(v); return this; }
    View translationY(float v) { setTranslationY(v); return this; }
    View rotation(float v) { setRotation(v); return this; }
    View setDuration(long ms) { return this; }
    View setInterpolator(Object i) { return this; }
    View withEndAction(Runnable next) { next.run(); return this; }
    void start() {}
    void cancel() {}
}
