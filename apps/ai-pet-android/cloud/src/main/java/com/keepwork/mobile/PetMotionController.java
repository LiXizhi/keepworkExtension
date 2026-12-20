package com.keepwork.mobile;

import android.animation.ValueAnimator;
import android.os.Handler;
import android.os.Looper;
import android.view.View;
import android.view.animation.DecelerateInterpolator;
import android.view.animation.LinearInterpolator;
import android.view.animation.OvershootInterpolator;

/**
 * Layer 0 zero-asset procedural micro-motion engine.
 * Keeps the AI Chibi alive during cold start, offline mode, cloud asset fetch,
 * dragging, voice capture, and state transitions without adding any APK media bytes.
 */
final class PetMotionController {
    private final View target;
    private final float density;
    private final Handler main = new Handler(Looper.getMainLooper());
    private ValueAnimator loopAnimator;
    private ValueAnimator shakeAnimator;
    private PetState state = PetState.IDLE;
    private boolean active = true;
    private boolean automaticMotion = true;
    private boolean dragging = false;
    private float voiceLevel = 0f;
    private float dragTilt = 0f;

    private final Runnable clearDragTilt;

    PetMotionController(View target) {
        this.target = target;
        this.density = target.getResources().getDisplayMetrics().density;
        this.clearDragTilt = () -> {
            dragTilt = 0f;
            if (!dragging && animEnabled()) {
                this.target.animate().rotation(0f).setDuration(180L).start();
            }
        };
    }

    private boolean animEnabled() {
        return active && ValueAnimator.areAnimatorsEnabled();
    }

    // Authored clips supply their own breathing, speech and state transitions.
    // Keep explicit tap and drag feedback independent of automatic movement.
    void setAutomaticMotion(boolean enabled) {
        if (automaticMotion == enabled) return;
        automaticMotion = enabled;
        voiceLevel = 0f;
        resetTransformsImmediate();
        restartLoop();
    }

    void setActive(boolean value) {
        if (active == value) return;
        active = value;
        if (!active) {
            stopLoop();
            resetTransformsImmediate();
        } else {
            restartLoop();
        }
    }

    void setState(PetState next) {
        PetState resolved = next == null ? PetState.IDLE : next;
        boolean changed = resolved != state;
        state = resolved;
        if (!animEnabled()) {
            stopLoop();
            resetTransformsImmediate();
            return;
        }
        if (!automaticMotion) return;
        if (changed) {
            if (resolved == PetState.HAPPY) {
                playHappyHop();
            } else if (resolved == PetState.ERROR) {
                playErrorShake();
            } else if (resolved == PetState.WORKING) {
                playJellyBounce(1.09f, 0.91f, 340L);
            }
        }
        restartLoop();
    }

    void setVoiceLevel(float normalized) {
        if (!automaticMotion) return;
        float clamped = Math.max(0f, Math.min(1f, normalized));
        voiceLevel = voiceLevel * 0.45f + clamped * 0.55f;
        if (animEnabled() && (state == PetState.LISTENING || state == PetState.SPEAKING) && !dragging) {
            float boost = 1.0f + voiceLevel * 0.11f;
            target.setScaleX(boost);
            target.setScaleY(boost);
        }
    }

    void onDragMove(float dxPx) {
        if (!animEnabled()) return;
        if (!dragging) {
            dragging = true;
            stopLoop();
            target.animate().scaleX(1.06f).scaleY(1.06f).setDuration(110L).start();
        }
        float tilt = Math.max(-13f, Math.min(13f, dxPx * 0.42f));
        dragTilt = dragTilt * 0.5f + tilt * 0.5f;
        target.setRotation(dragTilt);
        main.removeCallbacks(clearDragTilt);
        main.postDelayed(clearDragTilt, 120L);
    }

    void onDragEnd() {
        main.removeCallbacks(clearDragTilt);
        dragging = false;
        dragTilt = 0f;
        if (!animEnabled()) {
            resetTransformsImmediate();
            return;
        }
        target.animate().cancel();
        target.setRotation(0f);
        playJellyBounce(1.13f, 0.87f, 400L);
        restartLoop();
    }

    void playTapBounce() {
        if (!animEnabled()) return;
        playJellyBounce(1.11f, 0.89f, 360L);
    }

    private void playHappyHop() {
        if (!animEnabled()) return;
        target.animate().cancel();
        float lift = -7f * density;
        target.animate()
                .translationY(lift)
                .scaleX(0.94f)
                .scaleY(1.08f)
                .setDuration(150L)
                .setInterpolator(new DecelerateInterpolator())
                .withEndAction(() -> {
                    if (!animEnabled()) {
                        resetTransformsImmediate();
                        return;
                    }
                    target.animate()
                            .translationY(0f)
                            .scaleX(1.10f)
                            .scaleY(0.90f)
                            .setDuration(130L)
                            .withEndAction(() -> {
                                if (!animEnabled()) return;
                                target.animate()
                                        .scaleX(1f)
                                        .scaleY(1f)
                                        .setDuration(180L)
                                        .setInterpolator(new OvershootInterpolator(1.6f))
                                        .start();
                            })
                            .start();
                })
                .start();
    }

    private void playErrorShake() {
        if (!animEnabled()) return;
        if (shakeAnimator != null) shakeAnimator.cancel();
        shakeAnimator = ValueAnimator.ofFloat(0f, 1f);
        shakeAnimator.setDuration(380L);
        shakeAnimator.addUpdateListener(anim -> {
            if (dragging || !animEnabled()) return;
            float t = (float) anim.getAnimatedValue();
            float damp = 1f - t;
            target.setTranslationX((float) Math.sin(t * Math.PI * 5.0) * 5.5f * density * damp);
        });
        shakeAnimator.start();
    }

    private void playJellyBounce(float stretchX, float stretchY, long durationMs) {
        target.animate().cancel();
        target.setScaleX(stretchX);
        target.setScaleY(stretchY);
        target.animate()
                .scaleX(1f)
                .scaleY(1f)
                .translationX(0f)
                .translationY(0f)
                .rotation(0f)
                .setDuration(durationMs)
                .setInterpolator(new OvershootInterpolator(2.1f))
                .start();
    }

    private void restartLoop() {
        stopLoop();
        if (!automaticMotion || !animEnabled() || dragging) return;

        final long periodMs;
        switch (state) {
            case SLEEPING:
                periodMs = 4200L;
                break;
            case WAITING_APPROVAL:
                periodMs = 1500L;
                break;
            case LISTENING:
            case SPEAKING:
                periodMs = 1300L;
                break;
            case THINKING:
                periodMs = 2000L;
                break;
            case WORKING:
                periodMs = 2400L;
                break;
            case HAPPY:
                periodMs = 1700L;
                break;
            case ERROR:
                periodMs = 2600L;
                break;
            case IDLE:
            default:
                periodMs = 2800L;
                break;
        }

        loopAnimator = ValueAnimator.ofFloat(0f, (float) (Math.PI * 2.0));
        loopAnimator.setDuration(periodMs);
        loopAnimator.setRepeatCount(ValueAnimator.INFINITE);
        loopAnimator.setInterpolator(new LinearInterpolator());
        loopAnimator.addUpdateListener(anim -> {
            if (dragging || !animEnabled()) return;
            float phase = (float) anim.getAnimatedValue();
            float sin = (float) Math.sin(phase);
            float cos = (float) Math.cos(phase);
            switch (state) {
                case SLEEPING:
                    target.setScaleX(1f - sin * 0.022f);
                    target.setScaleY(1f + sin * 0.032f);
                    target.setTranslationY(sin * 1.4f * density);
                    target.setRotation(-3.5f + sin * 1.8f);
                    break;
                case WAITING_APPROVAL:
                    target.setScaleX(1f + Math.abs(sin) * 0.035f);
                    target.setScaleY(1f + Math.abs(sin) * 0.035f);
                    target.setTranslationY(-Math.abs(sin) * 2.5f * density);
                    target.setRotation(sin * 6.5f);
                    break;
                case LISTENING: {
                    float boost = 1f + voiceLevel * 0.09f + sin * 0.022f;
                    target.setScaleX(boost);
                    target.setScaleY(boost);
                    target.setTranslationY(cos * 1.5f * density);
                    target.setRotation(sin * 2.2f);
                    break;
                }
                case SPEAKING: {
                    float bob = 1f + voiceLevel * 0.07f + Math.abs(sin) * 0.032f;
                    target.setScaleX(2f - bob * 0.98f);
                    target.setScaleY(bob);
                    target.setTranslationY(-Math.abs(sin) * 2.0f * density);
                    target.setRotation(sin * 2.0f);
                    break;
                }
                case THINKING:
                    target.setScaleX(1f - sin * 0.014f);
                    target.setScaleY(1f + sin * 0.018f);
                    target.setTranslationY(sin * 2.4f * density);
                    target.setRotation(sin * 3.0f);
                    break;
                case WORKING:
                    target.setScaleX(1f + sin * 0.012f);
                    target.setScaleY(1f - sin * 0.012f);
                    target.setTranslationY(sin * 1.0f * density);
                    target.setRotation(0f);
                    break;
                case HAPPY:
                    target.setScaleX(1f - sin * 0.022f);
                    target.setScaleY(1f + sin * 0.028f);
                    target.setTranslationY(-Math.abs(sin) * 3.2f * density);
                    target.setRotation(sin * 3.8f);
                    break;
                case ERROR:
                    target.setScaleX(1f + sin * 0.012f);
                    target.setScaleY(1f - sin * 0.014f);
                    target.setTranslationY(1.0f * density);
                    target.setRotation(-2.5f + sin * 1.5f);
                    break;
                case IDLE:
                default:
                    target.setScaleX(1f - sin * 0.016f);
                    target.setScaleY(1f + sin * 0.024f);
                    target.setTranslationY(sin * 2.0f * density);
                    target.setRotation(sin * 1.2f);
                    break;
            }
        });
        loopAnimator.start();
    }

    private void stopLoop() {
        if (loopAnimator != null) {
            loopAnimator.cancel();
            loopAnimator = null;
        }
    }

    private void resetTransformsImmediate() {
        main.removeCallbacks(clearDragTilt);
        dragging = false;
        dragTilt = 0f;
        if (shakeAnimator != null) {
            shakeAnimator.cancel();
            shakeAnimator = null;
        }
        target.animate().cancel();
        target.setScaleX(1f);
        target.setScaleY(1f);
        target.setTranslationX(0f);
        target.setTranslationY(0f);
        target.setRotation(0f);
    }

    void destroy() {
        active = false;
        stopLoop();
        resetTransformsImmediate();
    }
}
