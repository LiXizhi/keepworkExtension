package com.keepwork.mobile;

import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.ImageDecoder;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.drawable.AnimatedImageDrawable;
import android.graphics.drawable.Drawable;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.ProgressBar;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;

import static com.keepwork.mobile.PhoneUi.dp;

/**
 * Unified AI Chibi animation view combining:
 * - Layer 0 procedural micro-motion (PetMotionController) so the character is always alive.
 * - API 28+ native AnimatedImageDrawable streaming for compact Animated WebP (<300 KB RAM).
 * - Legacy 1536x1024 12x8 WebP sprite atlas Canvas playback fallback.
 * - Portrait offline fallback + subtle non-blocking loading indicator.
 */
final class PetAnimView extends FrameLayout {

    interface LoadCallback {
        void onLoading(String label);
        void onReady(String label, boolean animatedWebp);
        void onFailed(String label, String reason);
    }

    private final SceneCache cache;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService loader = Executors.newSingleThreadExecutor();
    private final FrameLayout stage;
    private final ImageView portrait;
    private final ImageView animImage;
    private final LegacyAtlasView atlasView;
    private final ProgressBar loadingRing;
    private final PetMotionController motion;

    private String roleId = "gpt";
    private PetState state = PetState.IDLE;
    private String activeAssetKey = "";
    private boolean playingScene = false;
    private boolean loopCurrent = true;
    private boolean visible = true;
    private int generation = 0;
    private Future<?> pendingLoad;
    private AnimatedImageDrawable activeDrawable;

    PetAnimView(Context context, SceneCache cache) {
        super(context);
        this.cache = cache;
        setBackground(null);
        setClipChildren(false);
        setClipToPadding(false);

        stage = new FrameLayout(context);
        stage.setBackground(null);
        stage.setClipChildren(false);
        stage.setClipToPadding(false);
        addView(stage, new LayoutParams(-1, -1));

        portrait = new ImageView(context);
        portrait.setScaleType(ImageView.ScaleType.FIT_CENTER);
        stage.addView(portrait, new LayoutParams(-1, -1));

        animImage = new ImageView(context);
        animImage.setScaleType(ImageView.ScaleType.FIT_CENTER);
        animImage.setVisibility(GONE);
        stage.addView(animImage, new LayoutParams(-1, -1));

        atlasView = new LegacyAtlasView(context);
        atlasView.setVisibility(GONE);
        stage.addView(atlasView, new LayoutParams(-1, -1));

        loadingRing = new ProgressBar(context);
        loadingRing.setIndeterminate(true);
        loadingRing.setVisibility(GONE);
        int ringSize = dp(context, 18);
        LayoutParams ringLp = new LayoutParams(ringSize, ringSize, Gravity.BOTTOM | Gravity.END);
        ringLp.rightMargin = dp(context, 4);
        ringLp.bottomMargin = dp(context, 4);
        addView(loadingRing, ringLp);

        motion = new PetMotionController(stage);
        setRole("gpt");
    }

    void setRole(String nextRoleId) {
        CompanionPicker.Role role = CompanionPicker.Role.find(nextRoleId);
        if (role == null) role = CompanionPicker.Role.GPT;
        boolean changed = !role.id.equals(roleId) || portrait.getDrawable() == null;
        roleId = role.id;
        portrait.setImageResource(role.portrait);
        if (changed) {
            cancelPending();
            activeAssetKey = "";
            playingScene = false;
            clearActiveAnimation();
            if (cache != null) cache.prefetchRole(roleId);
            loadCorePoseForState(state);
        }
    }

    String roleId() {
        return roleId;
    }

    PetState state() {
        return state;
    }

    boolean isPlayingScene() {
        return playingScene;
    }

    boolean hasLoadedAnimation() {
        return activeDrawable != null || atlasView.hasAtlas();
    }

    /** Transitions the character state (updates L0 motion and loads L1 core pose Animated WebP). */
    void setState(PetState next) {
        PetState resolved = next == null ? PetState.IDLE : next;
        boolean stateChanged = resolved != state;
        state = resolved;
        motion.setState(resolved);
        if (resolved != PetState.WORKING) {
            boolean wasScene = playingScene;
            playingScene = false;
            if (stateChanged || wasScene || !hasLoadedAnimation()) {
                loadCorePoseForState(resolved);
            }
        }
    }

    /** Plays a 6-second L2 work scene (Animated WebP preferred, legacy 1536x1024 atlas supported). */
    void playScene(String actionSlug, String fallbackHash, String label, boolean loop, LoadCallback callback) {
        if (cache == null || actionSlug == null || actionSlug.isEmpty()) return;
        String key = "scene:" + roleId + "/" + actionSlug;
        state = PetState.WORKING;
        playingScene = true;
        loopCurrent = loop;
        motion.setState(PetState.WORKING);

        if (key.equals(activeAssetKey) && hasLoadedAnimation()) {
            replay();
            if (callback != null) callback.onReady(label, activeDrawable != null);
            return;
        }

        int ticket = ++generation;
        if (pendingLoad != null) pendingLoad.cancel(false);
        loadingRing.setVisibility(VISIBLE);
        if (callback != null) callback.onLoading(label);

        final String targetRole = roleId;
        pendingLoad = loader.submit(() -> {
            try {
                File file = cache.fetchScene(targetRole, actionSlug, fallbackHash, label);
                decodeAndDisplay(file, key, loop, ticket, label, callback);
            } catch (Exception e) {
                main.post(() -> {
                    if (ticket != generation) return;
                    loadingRing.setVisibility(GONE);
                    playingScene = false;
                    // Fall back smoothly to L1 thinking pose / L0 motion rather than freezing.
                    if (!hasLoadedAnimation()) loadCorePoseForState(PetState.THINKING);
                    if (callback != null) {
                        callback.onFailed(label, e.getMessage() == null ? "网络不可达" : e.getMessage());
                    }
                });
            }
        });
    }

    void retryCurrentPose() {
        if (!playingScene && !hasLoadedAnimation()) {
            loadCorePoseForState(state);
        }
    }

    private void loadCorePoseForState(PetState targetState) {
        if (cache == null) {
            if (activeAssetKey.startsWith("scene:")) {
                activeAssetKey = "";
                clearActiveAnimation();
            }
            return;
        }
        String poseName = targetState.corePose;
        String key = "pose:" + roleId + "/" + poseName;
        if (key.equals(activeAssetKey) && hasLoadedAnimation()) return;

        int ticket = ++generation;
        if (pendingLoad != null) pendingLoad.cancel(false);
        loadingRing.setVisibility(GONE);

        final String targetRole = roleId;
        pendingLoad = loader.submit(() -> {
            try {
                File file = cache.fetchPose(targetRole, poseName);
                decodeAndDisplay(file, key, true, ticket, targetState.label, null);
            } catch (Exception ignored) {
                // Keep current pose or static portrait + L0 micro-motion alive when offline/unpaired,
                // but clear any finished L2 work scene so it does not freeze on its final frame.
                main.post(() -> {
                    if (ticket == generation && !playingScene) {
                        loadingRing.setVisibility(GONE);
                        if (activeAssetKey.startsWith("scene:")) {
                            activeAssetKey = "";
                            clearActiveAnimation();
                        }
                    }
                });
            }
        });
    }

    private void decodeAndDisplay(File file, String assetKey, boolean loop,
                                  int ticket, String label, LoadCallback callback) throws IOException {
        boolean animated = isAnimatedWebp(file);
        if (animated && Build.VERSION.SDK_INT >= 28) {
            ImageDecoder.Source source = ImageDecoder.createSource(file);
            Drawable decoded = ImageDecoder.decodeDrawable(source, (decoder, info, src) -> {
                decoder.setAllocator(ImageDecoder.ALLOCATOR_SOFTWARE);
            });
            main.post(() -> {
                if (ticket != generation) {
                    if (decoded instanceof AnimatedImageDrawable) ((AnimatedImageDrawable) decoded).stop();
                    return;
                }
                loadingRing.setVisibility(GONE);
                clearActiveAnimation();
                activeAssetKey = assetKey;
                if (decoded instanceof AnimatedImageDrawable) {
                    AnimatedImageDrawable anim = (AnimatedImageDrawable) decoded;
                    anim.setRepeatCount(loop ? AnimatedImageDrawable.REPEAT_INFINITE : 0);
                    activeDrawable = anim;
                    animImage.setImageDrawable(anim);
                    animImage.setVisibility(VISIBLE);
                    portrait.setVisibility(INVISIBLE);
                    if (visible && ValueAnimator.areAnimatorsEnabled()) anim.start();
                } else {
                    animImage.setImageDrawable(decoded);
                    animImage.setVisibility(VISIBLE);
                    portrait.setVisibility(INVISIBLE);
                }
                if (callback != null) callback.onReady(label, true);
            });
            return;
        }

        // Legacy 1536x1024 12x8 atlas (or static first-frame fallback on API 26-27).
        Bitmap bitmap = BitmapFactory.decodeFile(file.getPath());
        if (bitmap == null) throw new IOException("Unable to decode WebP bitmap");
        boolean isLegacyAtlas = bitmap.getWidth() == 1536 && bitmap.getHeight() == 1024;
        main.post(() -> {
            if (ticket != generation) {
                bitmap.recycle();
                return;
            }
            loadingRing.setVisibility(GONE);
            clearActiveAnimation();
            activeAssetKey = assetKey;
            if (isLegacyAtlas) {
                atlasView.setLoop(loop);
                atlasView.setBitmap(bitmap);
                atlasView.setVisibility(VISIBLE);
                portrait.setVisibility(INVISIBLE);
            } else {
                animImage.setImageBitmap(bitmap);
                animImage.setVisibility(VISIBLE);
                portrait.setVisibility(INVISIBLE);
            }
            if (callback != null) callback.onReady(label, false);
        });
    }

    void replay() {
        motion.playTapBounce();
        if (Build.VERSION.SDK_INT >= 28 && activeDrawable != null) {
            activeDrawable.stop();
            if (visible && ValueAnimator.areAnimatorsEnabled()) activeDrawable.start();
        } else if (atlasView.hasAtlas()) {
            atlasView.replay();
        }
    }

    void setVoiceLevel(float normalized) {
        motion.setVoiceLevel(normalized);
    }

    void onDragMove(float dxPx) {
        motion.onDragMove(dxPx);
    }

    void onDragEnd() {
        motion.onDragEnd();
    }

    void playTapBounce() {
        motion.playTapBounce();
    }

    void setAnimVisible(boolean value) {
        visible = value;
        motion.setActive(value);
        atlasView.setActive(value);
        if (Build.VERSION.SDK_INT >= 28 && activeDrawable != null) {
            if (value && ValueAnimator.areAnimatorsEnabled()) activeDrawable.start();
            else activeDrawable.stop();
        }
    }

    private void cancelPending() {
        ++generation;
        if (pendingLoad != null) pendingLoad.cancel(false);
        loadingRing.setVisibility(GONE);
    }

    private void clearActiveAnimation() {
        if (Build.VERSION.SDK_INT >= 28 && activeDrawable != null) {
            activeDrawable.stop();
            activeDrawable = null;
        }
        animImage.setImageDrawable(null);
        animImage.setVisibility(GONE);
        atlasView.setBitmap(null);
        atlasView.setVisibility(GONE);
        portrait.setVisibility(VISIBLE);
    }

    void destroy() {
        cancelPending();
        loader.shutdownNow();
        motion.destroy();
        clearActiveAnimation();
    }

    @Override
    protected void onWindowVisibilityChanged(int visibility) {
        super.onWindowVisibilityChanged(visibility);
        setAnimVisible(visibility == VISIBLE);
    }

    static boolean isAnimatedWebp(File file) {
        if (file == null || !file.isFile() || file.length() < 30) return false;
        byte[] header = new byte[30];
        try (FileInputStream in = new FileInputStream(file)) {
            int n = in.read(header);
            if (n < 21) return false;
            return header[0] == 'R' && header[1] == 'I' && header[2] == 'F' && header[3] == 'F'
                    && header[8] == 'W' && header[9] == 'E' && header[10] == 'B' && header[11] == 'P'
                    && header[12] == 'V' && header[13] == 'P' && header[14] == '8' && header[15] == 'X'
                    && (header[20] & 0x02) != 0;
        } catch (IOException ignored) {
            return false;
        }
    }

    /** Canvas fallback for legacy 1536x1024 12x8 16fps WebP sprite sheets. */
    private static final class LegacyAtlasView extends View {
        private Bitmap atlas;
        private long startedAt;
        private boolean active = true;
        private boolean loop = true;
        private final Rect src = new Rect();
        private final Rect dst = new Rect();
        private final Paint paint = new Paint(Paint.FILTER_BITMAP_FLAG);

        LegacyAtlasView(Context context) {
            super(context);
        }

        boolean hasAtlas() {
            return atlas != null && !atlas.isRecycled();
        }

        void setLoop(boolean value) {
            loop = value;
        }

        void setActive(boolean value) {
            active = value;
            if (value) invalidate();
        }

        void setBitmap(Bitmap next) {
            Bitmap prev = atlas;
            atlas = next;
            if (prev != null && prev != next && !prev.isRecycled()) prev.recycle();
            replay();
        }

        void replay() {
            startedAt = SystemClock.uptimeMillis();
            invalidate();
        }

        @Override
        protected void onDraw(Canvas canvas) {
            super.onDraw(canvas);
            if (atlas == null || atlas.isRecycled() || !active) return;
            long elapsed = SystemClock.uptimeMillis() - startedAt;
            boolean animate = ValueAnimator.areAnimatorsEnabled();
            long rawFrame = animate ? (elapsed * 16L / 1000L) : 0L;
            int frame = loop ? (int) (rawFrame % 96L) : (int) Math.min(95L, rawFrame);
            int x = (frame % 12) * 128;
            int y = (frame / 12) * 128;
            src.set(x, y, x + 128, y + 128);
            dst.set(0, 0, getWidth(), getHeight());
            canvas.drawBitmap(atlas, src, dst, paint);
            if (animate && (loop || frame < 95)) {
                long nextTick = ((rawFrame + 1L) * 1000L + 15L) / 16L - elapsed;
                postInvalidateDelayed(Math.max(16L, Math.min(80L, nextTick)));
            }
        }
    }
}
