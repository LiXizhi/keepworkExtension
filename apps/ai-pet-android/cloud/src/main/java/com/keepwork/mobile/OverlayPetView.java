package com.keepwork.mobile;

import android.content.Context;
import android.graphics.drawable.GradientDrawable;
import android.os.Handler;
import android.os.Looper;
import android.view.Gravity;
import android.widget.FrameLayout;
import android.widget.TextView;
import org.json.JSONObject;
import java.util.List;
import java.util.Random;

import static com.keepwork.mobile.PhoneUi.dp;
import static com.keepwork.mobile.PhoneUi.text;

/**
 * Transparent 192dp (2x) cross-app floating AI Chibi powered by PetAnimView:
 * - No outer ring, no white disk, no elevation shadow — pure transparent sprite overlay.
 * - L0 procedural micro-motion (breathing, drag velocity tilt, drop jelly bounce, voice pulse).
 * - L1 7 core poses via SceneCache (idle, listening, thinking, speaking, happy, sleeping, error).
 * - L2 900+ 6-second work scenes via Animated WebP / legacy Atlas failover.
 * - Autonomous ambient action cycling + on-demand action showcase and non-silent load status callback.
 */
final class OverlayPetView extends FrameLayout {
    static final int SIZE_DP = 192;
    static final int BADGE_IDLE = 0;
    static final int BADGE_RUNNING = 1;
    static final int BADGE_APPROVAL = 2;
    static final int BADGE_DONE = 3;
    static final int BADGE_ERROR = 4;
    static final int BADGE_LISTENING = 5;
    static final int BADGE_SPEAKING = 6;

    interface StatusListener {
        void onAssetNote(String note);
    }

    private static final long AMBIENT_INITIAL_DELAY_MS = 8_000L;
    private static final long AMBIENT_IDLE_INTERVAL_MS = 16_000L;
    private static final long AMBIENT_SCENE_DURATION_MS = 6_400L;
    private static final long AMBIENT_POSE_DURATION_MS = 4_200L;
    private static final long SHOWCASE_SCENE_DURATION_MS = 12_400L;
    private static final PetState[] AMBIENT_POSES = {
            PetState.HAPPY, PetState.THINKING, PetState.LISTENING, PetState.SPEAKING
    };

    private final SceneCache cache;
    private final PetAnimView anim;
    private final TextView badge;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Random random = new Random();
    private StatusListener statusListener;
    private boolean animVisible = true;
    private boolean ambientPlaying = false;
    private String lastAmbientSlug = "";
    private int ambientCycleCount = 0;

    private final Runnable ambientReturnTask = this::onAmbientReturn;
    private final Runnable ambientTickTask = this::onAmbientTick;

    private void onAmbientReturn() {
        ambientPlaying = false;
        if (animVisible) {
            anim.setState(PetState.IDLE);
        }
        scheduleAmbient(AMBIENT_IDLE_INTERVAL_MS);
    }

    private void onAmbientTick() {
        if (!animVisible || anim.state() != PetState.IDLE || cache == null) {
            scheduleAmbient(AMBIENT_IDLE_INTERVAL_MS);
            return;
        }
        ambientCycleCount++;
        if (!anim.hasLoadedAnimation()) {
            anim.retryCurrentPose();
        }

        // Occasionally mix in an expressive L1 core pose when cached so idle feels varied.
        if (ambientCycleCount % 4 == 0) {
            PetState candidatePose = AMBIENT_POSES[random.nextInt(AMBIENT_POSES.length)];
            PetManifestStore.AssetDescriptor poseDesc =
                    cache.manifest().resolvePose(anim.roleId(), candidatePose.corePose);
            if (poseDesc != null && cache.peekCached(poseDesc) != null) {
                ambientPlaying = true;
                anim.setState(candidatePose);
                main.removeCallbacks(ambientReturnTask);
                main.postDelayed(ambientReturnTask, AMBIENT_POSE_DURATION_MS);
                return;
            }
        }

        List<String> hot = cache.manifest().hotActionsForRole(anim.roleId());
        if (!hot.isEmpty()) {
            String pickedSlug = null;
            PetManifestStore.AssetDescriptor pickedDesc = null;
            int start = random.nextInt(hot.size());
            // Prefer already-cached L2 work scenes without repeating the previous action back-to-back.
            for (int pass = 0; pass < 2 && pickedSlug == null; pass++) {
                for (int i = 0; i < hot.size(); i++) {
                    String slug = hot.get((start + i) % hot.size());
                    if (pass == 0 && hot.size() > 1 && slug.equals(lastAmbientSlug)) continue;
                    PetManifestStore.AssetDescriptor desc =
                            cache.manifest().resolveScene(anim.roleId(), slug, "", slug);
                    if (desc != null && cache.peekCached(desc) != null) {
                        pickedSlug = slug;
                        pickedDesc = desc;
                        break;
                    }
                }
            }
            // On Wi-Fi, allow on-demand fetch of a hot work scene even if background prefetch is still warming.
            if (pickedSlug == null && cache.isOnWifi()) {
                for (int i = 0; i < hot.size(); i++) {
                    String slug = hot.get((start + i) % hot.size());
                    if (hot.size() > 1 && slug.equals(lastAmbientSlug)) continue;
                    PetManifestStore.AssetDescriptor desc =
                            cache.manifest().resolveScene(anim.roleId(), slug, "", slug);
                    if (desc != null) {
                        pickedSlug = slug;
                        pickedDesc = desc;
                        break;
                    }
                }
            }
            if (pickedSlug != null && pickedDesc != null) {
                lastAmbientSlug = pickedSlug;
                ambientPlaying = true;
                anim.playScene(pickedSlug, pickedDesc.expectedSha256, pickedSlug, false, null);
                main.removeCallbacks(ambientReturnTask);
                main.postDelayed(ambientReturnTask, AMBIENT_SCENE_DURATION_MS);
                return;
            }
        }
        anim.playTapBounce();
        scheduleAmbient(AMBIENT_IDLE_INTERVAL_MS);
    }

    OverlayPetView(Context context, SceneCache cache) {
        super(context);
        this.cache = cache;
        int padPx = dp(context, 8);
        setPadding(padPx, padPx, padPx, padPx);
        setClickable(true);
        setFocusable(false);
        setBackground(null);
        setElevation(0f);
        setOutlineProvider(null);
        setClipChildren(false);
        setClipToPadding(false);

        anim = new PetAnimView(context, cache);
        addView(anim, new LayoutParams(-1, -1));

        badge = text(context, "", 12, 0xFFFFFFFF, true);
        badge.setGravity(Gravity.CENTER);
        badge.setVisibility(GONE);
        int badgeSize = dp(context, 26);
        LayoutParams badgeLp = new LayoutParams(badgeSize, badgeSize, Gravity.TOP | Gravity.END);
        badgeLp.topMargin = dp(context, 14);
        badgeLp.rightMargin = dp(context, 14);
        addView(badge, badgeLp);

        setRole("gpt");
        scheduleAmbient(AMBIENT_INITIAL_DELAY_MS);
    }

    void setStatusListener(StatusListener listener) {
        this.statusListener = listener;
    }

    void setRole(String id) {
        CompanionPicker.Role role = CompanionPicker.Role.find(id);
        if (role == null) role = CompanionPicker.Role.GPT;
        boolean changed = !role.id.equals(anim.roleId());
        anim.setRole(role.id);
        setContentDescription(role.name + "悬浮桌宠，轻点展开控制台，长按切换角色与动作");
        if (changed) {
            lastAmbientSlug = "";
            cancelAmbient();
            anim.setState(PetState.HAPPY);
            main.postDelayed(() -> {
                if (anim.state() == PetState.HAPPY) anim.setState(PetState.IDLE);
            }, 2200L);
            scheduleAmbient(AMBIENT_INITIAL_DELAY_MS);
        }
    }

    String roleId() {
        return anim.roleId();
    }

    void setPetState(PetState next) {
        cancelAmbient();
        anim.setState(next);
        if (next == PetState.IDLE) scheduleAmbient(AMBIENT_INITIAL_DELAY_MS);
    }

    void retryCorePose() {
        anim.retryCurrentPose();
    }

    void playShowcasePose(PetState pose) {
        cancelAmbient();
        PetState target = pose == null ? PetState.IDLE : pose;
        anim.setState(target);
        if (target == PetState.IDLE) {
            scheduleAmbient(AMBIENT_IDLE_INTERVAL_MS);
        } else if (target == PetState.SLEEPING) {
            // Keep sleeping pose until the user taps or triggers another action.
        } else {
            ambientPlaying = true;
            main.removeCallbacks(ambientReturnTask);
            main.postDelayed(ambientReturnTask, AMBIENT_POSE_DURATION_MS);
        }
    }

    void playShowcaseAction(String actionSlug) {
        if (cache == null || actionSlug == null || actionSlug.isEmpty()) {
            playShowcasePose(PetState.HAPPY);
            return;
        }
        lastAmbientSlug = actionSlug;
        playInternal(actionSlug, null);
        ambientPlaying = true;
        main.removeCallbacks(ambientReturnTask);
        main.postDelayed(ambientReturnTask, SHOWCASE_SCENE_DURATION_MS);
    }

    void playRandomShowcaseAction() {
        if (cache == null) {
            anim.playTapBounce();
            return;
        }
        List<String> hot = cache.manifest().hotActionsForRole(anim.roleId());
        if (hot.isEmpty()) {
            playShowcasePose(PetState.HAPPY);
            return;
        }
        String chosen = hot.get(random.nextInt(hot.size()));
        if (hot.size() > 1 && chosen.equals(lastAmbientSlug)) {
            int idx = hot.indexOf(chosen);
            chosen = hot.get((idx + 1) % hot.size());
        }
        playShowcaseAction(chosen);
    }

    void setVoiceLevel(float normalized) {
        anim.setVoiceLevel(normalized);
    }

    void onDragMove(float dxPx) {
        anim.onDragMove(dxPx);
    }

    void onDragEnd() {
        anim.onDragEnd();
    }

    void playTapBounce() {
        anim.playTapBounce();
    }

    void setBadge(int state, int approvalCount) {
        if (state == BADGE_IDLE) {
            badge.setVisibility(GONE);
            return;
        }
        GradientDrawable bg = new GradientDrawable();
        bg.setShape(GradientDrawable.OVAL);
        bg.setStroke(dp(getContext(), 1), 0xFFFFFFFF);
        switch (state) {
            case BADGE_RUNNING:
                bg.setColor(0xFF1B8A5A);
                badge.setText("…");
                break;
            case BADGE_APPROVAL:
                bg.setColor(0xFFD97706);
                badge.setText(approvalCount > 1 ? String.valueOf(Math.min(approvalCount, 9)) : "!");
                break;
            case BADGE_DONE:
                bg.setColor(0xFF204C42);
                badge.setText("✓");
                break;
            case BADGE_ERROR:
                bg.setColor(0xFFC0392B);
                badge.setText("!");
                break;
            case BADGE_LISTENING:
                bg.setColor(0xFF0E7490);
                badge.setText("听");
                break;
            case BADGE_SPEAKING:
                bg.setColor(0xFF204C42);
                badge.setText("说");
                break;
            default:
                badge.setVisibility(GONE);
                return;
        }
        badge.setBackground(bg);
        badge.setVisibility(VISIBLE);
    }

    void playAction(String actionSlug) {
        if (cache == null || actionSlug == null || actionSlug.isEmpty()) {
            setPetState(PetState.THINKING);
            return;
        }
        playInternal(actionSlug, null);
    }

    void playTaskText(String taskText) {
        if (cache == null || taskText == null || taskText.trim().isEmpty()) {
            setPetState(PetState.THINKING);
            return;
        }
        playInternal(null, taskText.trim());
    }

    void stopAnimation() {
        setPetState(PetState.IDLE);
    }

    private void playInternal(String actionSlug, String taskText) {
        cancelAmbient();
        try {
            JSONObject req = new JSONObject().put("role", anim.roleId());
            if (actionSlug != null) req.put("action", actionSlug);
            else req.put("task", taskText.substring(0, Math.min(taskText.length(), 2048)));
            String raw = WorkingPet.queryScene(req);
            if (raw == null) {
                anim.setState(PetState.THINKING);
                return;
            }
            JSONObject resolved = new JSONObject(raw);
            String slug = resolved.optString("id", actionSlug != null ? actionSlug : "");
            String hash = resolved.optString("sha256", "");
            String label = resolved.optString("label", slug);
            if (slug.isEmpty()) {
                anim.setState(PetState.THINKING);
                return;
            }
            anim.playScene(slug, hash, label, true, new PetAnimView.LoadCallback() {
                @Override public void onLoading(String name) {}
                @Override public void onReady(String name, boolean animatedWebp) {}
                @Override public void onFailed(String name, String reason) {
                    if (statusListener != null) {
                        statusListener.onAssetNote("动画「" + name + "」下载失败，已回退本地动态（可在设置配置中继或镜像）");
                    }
                }
            });
        } catch (Exception ignored) {
            anim.setState(PetState.THINKING);
        }
    }

    private void scheduleAmbient(long delayMs) {
        main.removeCallbacks(ambientTickTask);
        if (animVisible) {
            main.postDelayed(ambientTickTask, delayMs);
        }
    }

    private void cancelAmbient() {
        ambientPlaying = false;
        main.removeCallbacks(ambientTickTask);
        main.removeCallbacks(ambientReturnTask);
    }

    void setAnimVisible(boolean visible) {
        animVisible = visible;
        anim.setAnimVisible(visible);
        if (visible) {
            if (!ambientPlaying && anim.state() == PetState.IDLE) scheduleAmbient(AMBIENT_INITIAL_DELAY_MS);
        } else {
            cancelAmbient();
        }
    }

    void destroy() {
        cancelAmbient();
        anim.destroy();
    }
}
