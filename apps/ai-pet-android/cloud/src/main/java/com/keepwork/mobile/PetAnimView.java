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
import android.graphics.drawable.Animatable2;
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
 * - Tap and drag feedback for all roles, automatic micro-motion for legacy poses.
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
    // Local dialogue must not wait behind an outstanding gallery download.
    private static final ExecutorService localDecoder = Executors.newSingleThreadExecutor();
    private final FrameLayout stage;
    private final ImageView portrait;
    private final ImageView previous;
    private final ImageView animImage;
    private final LegacyAtlasView atlasView;
    private final ProgressBar loadingRing;
    private final PetMotionController motion;

    private String roleId = "gpt";
    private PetState state = PetState.IDLE;
    private String activeAssetKey = "";
    private boolean playingScene = false;
    private boolean loopCurrent = true;
    private boolean visible = true, requestedVisible = true, destroyed;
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

        previous = new ImageView(context);
        previous.setScaleType(ImageView.ScaleType.FIT_CENTER);
        previous.setVisibility(GONE);
        stage.addView(previous, new LayoutParams(-1, -1));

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
            motion.setAutomaticMotion(motionPack() == null);
            cancelPending();
            activeAssetKey = "";
            playingScene = false;
            clearActiveAnimation();
            if (cache != null && motionPack() == null) cache.prefetchRole(roleId);
            loadCorePoseForState(state);
        }
    }

    String roleId() {
        return roleId;
    }

    MotionPack motionPack() {
        return Build.VERSION.SDK_INT >= 28 ? MotionPack.forRole(roleId) : null;
    }

    /** Only an existing gallery ID may be prefetched, never a prompt or arbitrary tool name. */
    void prepareDragonWork(String slug, Runnable ready) {
        if (motionPack() != MotionPack.DRAGON || cache == null || destroyed
                || !cache.manifest().bundledScene("gpt", slug)) return;
        loader.execute(() -> {
            try {
                PetManifestStore.AssetDescriptor asset = cache.manifest().resolveScene("gpt", slug, "", slug);
                if (asset == null) return;
                File file = cache.peekCached(asset);
                if (file == null && (!cache.manifest().isWifiOnlyPrefetch() || cache.isOnWifi()))
                    file = cache.fetch(asset);
                if (file != null) main.post(() -> {
                    if (!destroyed && motionPack() == MotionPack.DRAGON) ready.run();
                });
            } catch (IOException | RuntimeException ignored) { /* Local work clips continue. */ }
        });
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
        if (motionPack() != null) {
            if (cache != null) playBundled(DragonMotion.pose(targetState), targetState, true, null);
            return;
        }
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

    // The caller only supplies identifiers from the bundled catalog. No external URL,
    // authentication, mutable cache entry or dialogue text enters the asset path.
    void playBundled(String id, PetState pose, boolean loop, Runnable onEnd) {
        playBundled(id, pose, loop, null, onEnd);
    }

    void playBundled(String id, PetState pose, boolean loop, Runnable onStart, Runnable onEnd) {
        MotionPack pack = motionPack();
        if (Build.VERSION.SDK_INT < 28 || destroyed || pack == null
                || id == null || !id.matches("[a-z0-9_]+")) return;
        String key = pack.folder + ":" + id;
        cancelPending();
        int ticket = generation;
        boolean interrupt = state == PetState.SPEAKING && pose != PetState.SPEAKING;
        playingScene = false;
        loopCurrent = loop;
        if (state != pose || activeAssetKey.isEmpty()) motion.setState(pose);
        state = pose;
        if (interrupt && activeDrawable != null) activeDrawable.stop();
        pendingLoad = localDecoder.submit(() -> {
            try {
                ImageDecoder.Source source = ImageDecoder.createSource(getContext().getAssets(), pack.folder + "/" + id + ".webp");
                Drawable decoded = ImageDecoder.decodeDrawable(source);
                if (!(decoded instanceof AnimatedImageDrawable)) throw new IOException("Expected animated WebP");
                AnimatedImageDrawable next = (AnimatedImageDrawable) decoded;
                main.post(() -> {
                    if (generation != ticket) return;
                    boolean dissolve = !interrupt && visible && activeDrawable != null
                            && ValueAnimator.areAnimatorsEnabled() && !activeAssetKey.equals(key);
                    AnimatedImageDrawable old = activeDrawable;
                    clearActiveAnimation();
                    activeAssetKey = key;
                    activeDrawable = next;
                    next.setRepeatCount(loop ? AnimatedImageDrawable.REPEAT_INFINITE : 0);
                    if (!loop && onEnd != null) next.registerAnimationCallback(new Animatable2.AnimationCallback() {
                        @Override public void onAnimationEnd(Drawable drawable) {
                            if (generation == ticket && visible && activeDrawable == drawable) onEnd.run();
                        }
                    });
                    portrait.setVisibility(INVISIBLE);
                    animImage.setImageDrawable(next);
                    animImage.setVisibility(VISIBLE);
                    if (dissolve) {
                        previous.setImageDrawable(old);
                        previous.setVisibility(VISIBLE);
                        previous.setAlpha(1f);
                        animImage.setAlpha(0f);
                        previous.animate().alpha(0f).setDuration(110L).withEndAction(this::clearPrevious).start();
                        animImage.animate().alpha(1f).setDuration(110L).start();
                    }
                    if (visible && ValueAnimator.areAnimatorsEnabled()) {
                        next.start();
                        if (onStart != null) onStart.run();
                    }
                });
            } catch (IOException | RuntimeException badAsset) {
                main.post(() -> {
                    if (ticket != generation) return;
                    if (!"idle_breath".equals(id)) {
                        // The fallback must not trigger the missing clip's sound.
                        playBundled("idle_breath", PetState.IDLE, loop, onEnd);
                    } else {
                        activeAssetKey = "";
                        clearActiveAnimation();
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
        requestedVisible = value;
        updateVisibility();
    }

    private void updateVisibility() {
        boolean value = requestedVisible && isShown() && getWindowVisibility() == VISIBLE;
        if (destroyed || visible == value) return;
        visible = value;
        if (!value) {
            clearPrevious();
            animImage.animate().cancel();
            animImage.setAlpha(1f);
        }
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

    private void clearPrevious() {
        previous.animate().cancel();
        previous.setImageDrawable(null);
        previous.setVisibility(GONE);
    }

    private void clearActiveAnimation() {
        clearPrevious();
        animImage.animate().cancel();
        animImage.setAlpha(1f);
        if (Build.VERSION.SDK_INT >= 28 && activeDrawable != null) {
            // Android 15 may already have queued an end callback. Clearing its list while
            // queued crashes the framework. The ticket and drawable identity reject stale ends.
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
        destroyed = true;
        cancelPending();
        loader.shutdownNow();
        motion.destroy();
        clearActiveAnimation();
    }

    @Override
    protected void onWindowVisibilityChanged(int visibility) {
        super.onWindowVisibilityChanged(visibility);
        if (motion != null) updateVisibility();
    }

    @Override protected void onVisibilityChanged(View changed, int visibility) {
        super.onVisibilityChanged(changed, visibility);
        if (motion != null) updateVisibility();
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
