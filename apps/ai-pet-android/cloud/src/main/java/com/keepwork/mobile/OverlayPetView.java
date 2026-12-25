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
 * Transparent floating companion. Bundled roles share local gesture and conversation
 * playback. Other roles retain their existing remote rotation pools:
 * - No outer ring, no white disk, no elevation shadow — pure transparent Animated WebP overlay.
 * - dsh-pet-inspired contextual rotation engine across ~200 AINiangAssets WebP animations:
 *   * Idle: weighted category roll (小动作 / 日常 / 情绪互动 / 才艺工作 + idle pool) every 7-13s.
 *   * Active task (workStatus): continuously rotates matched clips (thinking / working / result / waiting)
 *     plus keyword-matched actions from user dialogue & tool commands every ~6.5s without back-to-back repeats.
 *   * Dialogue / Voice: rotates listening / whisper / sentiment-matched clips.
 *   * Touch: tap picks from clicks pool; drag start picks from drag pool.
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

    private static final long AMBIENT_INITIAL_DELAY_MS = 4_500L;
    private static final long AMBIENT_MIN_INTERVAL_MS = 7_500L;
    private static final long AMBIENT_MAX_INTERVAL_MS = 13_500L;
    private static final long ACTIVE_ROTATE_INTERVAL_MS = 6_500L;
    private static final long SHOWCASE_DURATION_MS = 10_500L;
    private static final long TERMINAL_DURATION_MS = 5_500L;

    private final SceneCache cache;
    private final PetAnimView anim;
    private DragonPlayback playback;
    private boolean dragonQuiet;
    private final TextView badge;
    private boolean sharing;
    private CompanionMark mark, shareMark;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Random random = new Random();
    private StatusListener statusListener;

    private boolean animVisible = true;
    private boolean draggingActive = false;
    private String lastActionSlug = "";
    private String activeWorkSlot = "";       // "", "thinking", "working", "result", "waiting", "listening", "speaking"
    private String activeContextText = "";    // Latest user prompt / tool summary / assistant dialogue

    private final Runnable rotationTickTask = this::onRotationTick;
    private final Runnable returnToIdleTask = this::onReturnToIdle;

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
        if (playback == null) scheduleNextRotation(AMBIENT_INITIAL_DELAY_MS);
    }

    void setStatusListener(StatusListener listener) {
        this.statusListener = listener;
    }

    void setRole(String id) {
        CompanionPicker.Role role = CompanionPicker.Role.find(id);
        if (role == null) role = CompanionPicker.Role.GPT;
        boolean changed = !role.id.equals(anim.roleId());
        // Both packs contain IDs like "listen". Retire callbacks, audio and shuffle
        // state before the new role can request any of those IDs.
        if (changed && playback != null) {
            playback.visible(false);
            playback = null;
        }
        anim.setRole(role.id);
        if (mark == null) setContentDescription(role.name + "悬浮桌宠，轻点展开控制台，长按切换角色与动作");
        if (anim.motionPack() != null) {
            if (playback == null) {
                cancelTimers();
                activeWorkSlot = activeContextText = lastActionSlug = "";
                playback = new DragonPlayback(anim);
                playback.visible(animVisible);
                playback.quiet(dragonQuiet);
            }
            return;
        }
        if (changed) {
            lastActionSlug = "";
            cancelTimers();
            if (cache != null) cache.prefetchRole(role.id);
            playPoolReaction("greet", "你好", PetState.HAPPY, 3600L);
        }
    }

    String roleId() {
        return anim.roleId();
    }

    boolean syncDragon(CompanionSession session) {
        if (playback == null) return false;
        playback.sync(session);
        return true;
    }

    void setDragonQuiet(boolean quiet) {
        dragonQuiet = quiet;
        if (playback != null) playback.quiet(quiet);
    }

    @Override protected void onDetachedFromWindow() {
        if (playback != null) playback.silence();
        super.onDetachedFromWindow();
    }

    @Override protected void onVisibilityChanged(android.view.View changed, int visibility) {
        super.onVisibilityChanged(changed, visibility);
        if (visibility != VISIBLE && playback != null) playback.silence();
    }

    @Override public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (!focused && playback != null && getContext() instanceof android.app.Activity) playback.silence();
    }

    void peekDragon() { if (playback != null) playback.peek(); }

    void legacyVoice(boolean listening, boolean speaking) {
        if (playback != null) playback.legacyVoice(listening, speaking);
    }

    void retryCorePose() {
        anim.retryCurrentPose();
    }

    /** Called by PetOverlayService when remote task state / tool / dialogue changes (dsh-pet workStatus loop). */
    void setWorkContext(String workSlot, String contextText, boolean terminal) {
        if (playback != null) return; // syncDragon consumes the consolidated snapshot once.
        String nextSlot = workSlot == null ? "" : workSlot.trim();
        String nextText = contextText == null ? "" : contextText.trim();
        boolean slotChanged = !nextSlot.equals(activeWorkSlot);
        boolean textChanged = !nextText.isEmpty() && !nextText.equals(activeContextText);

        if (nextSlot.isEmpty()) {
            activeWorkSlot = "";
            activeContextText = "";
            cancelTimers();
            playNextAmbientClip();
            return;
        }

        activeWorkSlot = terminal ? "" : nextSlot;
        activeContextText = nextText;

        if (slotChanged || textChanged || terminal) {
            cancelTimers();
            String picked = pickContextualSlug(nextSlot, nextText);
            PetState fallback = fallbackPoseForSlot(nextSlot);
            if (!picked.isEmpty()) {
                playDirectWebpAction(picked, !terminal);
            } else {
                anim.setState(fallback);
            }
            if (terminal) {
                main.postDelayed(returnToIdleTask, TERMINAL_DURATION_MS);
            } else {
                scheduleNextRotation(ACTIVE_ROTATE_INTERVAL_MS);
            }
        }
    }

    /** Called when user speaks or assistant replies so pet reacts with dialogue-matched WebP clip. */
    void onDialogueContext(String dialogueText, boolean isListening) {
        if (playback != null) return;
        activeWorkSlot = isListening ? "listening" : "speaking";
        activeContextText = dialogueText == null ? "" : dialogueText.trim();
        cancelTimers();
        if (cache != null) {
            PetManifestStore.DshRotationPool pool = cache.manifest().dshPoolForRole(anim.roleId());
            String picked = pool.pickDialogue(activeContextText, isListening, random, lastActionSlug);
            if (!picked.isEmpty()) {
                playDirectWebpAction(picked, true);
                scheduleNextRotation(ACTIVE_ROTATE_INTERVAL_MS);
                return;
            }
        }
        anim.setState(isListening ? PetState.LISTENING : PetState.SPEAKING);
    }

    void setPetState(PetState next) {
        if (playback != null) return;
        PetState target = next == null ? PetState.IDLE : next;
        switch (target) {
            case IDLE:
                setWorkContext("", "", false);
                break;
            case THINKING:
                setWorkContext("thinking", activeContextText, false);
                break;
            case WAITING_APPROVAL:
                setWorkContext("waiting", activeContextText, false);
                break;
            case LISTENING:
                onDialogueContext(activeContextText, true);
                break;
            case SPEAKING:
                onDialogueContext(activeContextText, false);
                break;
            case HAPPY:
                setWorkContext("success", activeContextText, true);
                break;
            case ERROR:
                setWorkContext("error", activeContextText, true);
                break;
            case SLEEPING:
                activeWorkSlot = "";
                cancelTimers();
                anim.setState(PetState.SLEEPING);
                break;
        }
    }

    void playShowcasePose(PetState pose) {
        if (playback != null) { playback.showcase(pose); return; }
        cancelTimers();
        PetState target = pose == null ? PetState.IDLE : pose;
        anim.setState(target);
        if (target == PetState.IDLE) {
            scheduleNextRotation(nextAmbientDelay());
        } else if (target != PetState.SLEEPING) {
            main.postDelayed(returnToIdleTask, TERMINAL_DURATION_MS);
        }
    }

    void playShowcaseAction(String actionSlug) {
        if (playback != null) {
            if (!playback.localShowcase(actionSlug)) anim.playScene(actionSlug, "", actionSlug, false, null);
            return;
        }
        if (cache == null || actionSlug == null || actionSlug.isEmpty()) {
            playShowcasePose(PetState.HAPPY);
            return;
        }
        cancelTimers();
        playDirectWebpAction(actionSlug, true);
        main.postDelayed(returnToIdleTask, SHOWCASE_DURATION_MS);
    }

    void playRandomShowcaseAction() {
        if (playback != null) { playback.surprise(); return; }
        if (cache == null) {
            anim.playTapBounce();
            return;
        }
        PetManifestStore.DshRotationPool pool = cache.manifest().dshPoolForRole(anim.roleId());
        String chosen = pool.pickAmbient(random, lastActionSlug);
        if (chosen.isEmpty()) {
            playShowcasePose(PetState.HAPPY);
            return;
        }
        playShowcaseAction(chosen);
    }

    void setVoiceLevel(float normalized) {
        anim.setVoiceLevel(normalized);
    }

    void onDragMove(float dxPx) {
        if (!draggingActive) {
            draggingActive = true;
            if (playback != null) playback.drag();
            else if (cache != null) {
                PetManifestStore.DshRotationPool pool = cache.manifest().dshPoolForRole(anim.roleId());
                String dragClip = pool.pickDrag(random, lastActionSlug);
                if (!dragClip.isEmpty()) {
                    playDirectWebpAction(dragClip, true);
                }
            }
        }
        anim.onDragMove(dxPx);
    }

    void onDragEnd() {
        onDragEnd(false);
    }

    void onDragEnd(boolean edge) {
        if (!draggingActive) return;
        draggingActive = false;
        anim.onDragEnd();
        if (playback != null) { playback.drop(edge); return; }
        if (activeWorkSlot.isEmpty()) {
            scheduleNextRotation(2400L);
        } else {
            scheduleNextRotation(1800L);
        }
    }

    void playTapBounce() {
        if (playback != null) { playback.tap(); return; }
        anim.playTapBounce();
        if (cache != null) {
            PetManifestStore.DshRotationPool pool = cache.manifest().dshPoolForRole(anim.roleId());
            String clickClip = pool.pickClick(random, lastActionSlug);
            if (!clickClip.isEmpty()) {
                playDirectWebpAction(clickClip, false);
            }
        }
    }

    /** Both indicators are children of the draggable window. No extra overlay or touch region. */
    CompanionMark installMarks() {
        badge.setVisibility(GONE);
        mark = new CompanionMark(getContext(), .74f);
        addView(mark, new LayoutParams(0, 0, Gravity.TOP | Gravity.LEFT));
        shareMark = new CompanionMark(getContext());
        shareMark.setSignal(CompanionSignal.SHARE);
        shareMark.setVisibility(GONE);
        shareMark.setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        addView(shareMark, new LayoutParams(0, 0, Gravity.BOTTOM | Gravity.RIGHT));
        return mark;
    }

    @Override protected void onMeasure(int widthSpec, int heightSpec) {
        if (mark != null) {
            int edge = Math.min(MeasureSpec.getSize(widthSpec), MeasureSpec.getSize(heightSpec));
            LayoutParams lp = (LayoutParams) mark.getLayoutParams();
            // A normal avatar can take a full 48dp hit. With a shared screen the
            // entire window may be only ~56dp, so keep its center clear for dragging.
            lp.width = lp.height = Math.min(dp(getContext(), 48), Math.round(edge * (sharing ? .32f : .4f)));
            lp.topMargin = -getPaddingTop();
            lp.leftMargin = -getPaddingLeft();
            lp.rightMargin = -getPaddingRight();
            LayoutParams tag = (LayoutParams) shareMark.getLayoutParams();
            tag.width = tag.height = Math.round(edge * .23f);
        }
        super.onMeasure(widthSpec, heightSpec);
    }

    void setSharingMode(boolean active, boolean controls, boolean left) {
        if (mark == null) return;
        if (active != sharing) {
            sharing = active;
            // Fill the fixed physical-pixel window at every density while sharing.
            int pad = active ? 0 : dp(getContext(), 8);
            setPadding(pad, pad, pad, pad);
            shareMark.setVisibility(active ? VISIBLE : GONE);
        }
        // Keep the invitation on the side away from the system's back gesture.
        LayoutParams lp = (LayoutParams) mark.getLayoutParams();
        int gravity = Gravity.TOP | (left ? Gravity.RIGHT : Gravity.LEFT);
        if (lp.gravity != gravity) {
            lp.gravity = gravity;
            mark.requestLayout();
        }
        CompanionPicker.Role role = CompanionPicker.Role.find(roleId());
        String name = role == null ? "伙伴" : role.name;
        String description = name + (active ? "正在看屏" : "悬浮桌宠") +
                (controls ? "，轻点收起控制" : active ? "，轻点展开停止共享等控制" : "，轻点展开控制") +
                "，长按打开更多";
        if (!description.equals(getContentDescription())) setContentDescription(description);
    }

    void setBadge(int state, int approvalCount) {
        if (mark != null || state == BADGE_IDLE) {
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
            setWorkContext("working", activeContextText, false);
            return;
        }
        setWorkContext("working", actionSlug + " " + activeContextText, false);
    }

    void playTaskText(String taskText) {
        if (cache == null || taskText == null || taskText.trim().isEmpty()) {
            setWorkContext("thinking", "", false);
            return;
        }
        setWorkContext("thinking", taskText.trim(), false);
    }

    void stopAnimation() {
        setWorkContext("", "", false);
    }

    private void onReturnToIdle() {
        if (!animVisible) return;
        if (!activeWorkSlot.isEmpty()) {
            onRotationTick();
            return;
        }
        playNextAmbientClip();
    }

    private void onRotationTick() {
        if (!animVisible || cache == null || draggingActive) {
            scheduleNextRotation(nextAmbientDelay());
            return;
        }
        if (!activeWorkSlot.isEmpty()) {
            String nextSlug;
            if ("listening".equals(activeWorkSlot) || "speaking".equals(activeWorkSlot)) {
                PetManifestStore.DshRotationPool pool = cache.manifest().dshPoolForRole(anim.roleId());
                nextSlug = pool.pickDialogue(activeContextText, "listening".equals(activeWorkSlot), random, lastActionSlug);
            } else {
                nextSlug = pickContextualSlug(activeWorkSlot, activeContextText);
            }
            if (!nextSlug.isEmpty()) {
                playDirectWebpAction(nextSlug, true);
            }
            scheduleNextRotation(ACTIVE_ROTATE_INTERVAL_MS);
            return;
        }
        playNextAmbientClip();
    }

    private void playNextAmbientClip() {
        if (!animVisible || cache == null) {
            scheduleNextRotation(nextAmbientDelay());
            return;
        }
        PetManifestStore.DshRotationPool pool = cache.manifest().dshPoolForRole(anim.roleId());
        String picked = "";
        // Prefer already-cached clips on cellular; allow full ~200 AINiangAssets rotation on Wi-Fi.
        if (cache.isOnWifi() || !cache.manifest().isWifiOnlyPrefetch()) {
            picked = pool.pickAmbient(random, lastActionSlug);
        } else {
            for (int attempt = 0; attempt < 16; attempt++) {
                String candidate = pool.pickAmbient(random, lastActionSlug);
                if (candidate.isEmpty()) break;
                PetManifestStore.AssetDescriptor desc = cache.manifest().resolveScene(anim.roleId(), candidate, "", candidate);
                if (desc != null && cache.peekCached(desc) != null) {
                    picked = candidate;
                    break;
                }
            }
        }

        if (!picked.isEmpty()) {
            playDirectWebpAction(picked, true);
        } else {
            anim.setState(PetState.IDLE);
        }
        scheduleNextRotation(nextAmbientDelay());
    }

    private void playPoolReaction(String slot, String textHint, PetState fallback, long durationMs) {
        if (cache != null) {
            String picked = pickContextualSlug(slot, textHint);
            if (!picked.isEmpty()) {
                playDirectWebpAction(picked, true);
                main.postDelayed(returnToIdleTask, durationMs);
                return;
            }
        }
        anim.setState(fallback);
        main.postDelayed(returnToIdleTask, durationMs);
    }

    private String pickContextualSlug(String slot, String contextText) {
        if (cache == null) return "";
        PetManifestStore.DshRotationPool pool = cache.manifest().dshPoolForRole(anim.roleId());
        String chosen = pool.pickWorkStatus(slot, contextText, random, lastActionSlug);
        if (!chosen.isEmpty()) return chosen;
        // Fallback to native keyword classifier when relay manifest has not refreshed yet.
        if (contextText != null && !contextText.isEmpty()) {
            try {
                JSONObject req = new JSONObject()
                        .put("role", anim.roleId())
                        .put("task", contextText.substring(0, Math.min(contextText.length(), 1024)));
                String raw = WorkingPet.queryScene(req);
                if (raw != null) {
                    String slug = new JSONObject(raw).optString("id", "");
                    if (!slug.isEmpty()) return slug;
                }
            } catch (Exception ignored) {
            }
        }
        return "";
    }

    private void playDirectWebpAction(String actionSlug, boolean loop) {
        if (cache == null || actionSlug == null || actionSlug.isEmpty()) return;
        PetManifestStore.DshRotationPool pool = cache.manifest().dshPoolForRole(anim.roleId());
        String label = pool.labelFor(actionSlug);
        PetManifestStore.AssetDescriptor desc = cache.manifest().resolveScene(anim.roleId(), actionSlug, "", label);
        String expectedHash = desc != null ? desc.expectedSha256 : "";
        lastActionSlug = actionSlug;
        anim.playScene(actionSlug, expectedHash, label, loop, new PetAnimView.LoadCallback() {
            @Override public void onLoading(String name) {}
            @Override public void onReady(String name, boolean animatedWebp) {
                prewarmNextCandidate();
            }
            @Override public void onFailed(String name, String reason) {
                if (statusListener != null) {
                    statusListener.onAssetNote("动画「" + name + "」加载中，已平滑回退待机态");
                }
            }
        });
    }

    private void prewarmNextCandidate() {
        if (cache == null || (!cache.isOnWifi() && cache.manifest().isWifiOnlyPrefetch())) return;
        final String currentRole = anim.roleId();
        PetManifestStore.DshRotationPool pool = cache.manifest().dshPoolForRole(currentRole);
        final String upcoming = activeWorkSlot.isEmpty()
                ? pool.pickAmbient(random, lastActionSlug)
                : pool.pickWorkStatus(activeWorkSlot, activeContextText, random, lastActionSlug);
        if (upcoming == null || upcoming.isEmpty()) return;
        PetManifestStore.AssetDescriptor desc = cache.manifest().resolveScene(currentRole, upcoming, "", upcoming);
        if (desc != null && cache.peekCached(desc) == null) {
            cache.prefetchSceneAsync(currentRole, upcoming, desc.expectedSha256, upcoming);
        }
    }

    private static PetState fallbackPoseForSlot(String slot) {
        switch (slot) {
            case "listening": return PetState.LISTENING;
            case "speaking": return PetState.SPEAKING;
            case "waiting": return PetState.WAITING_APPROVAL;
            case "success": return PetState.HAPPY;
            case "error": return PetState.ERROR;
            case "thinking":
            case "working":
            case "result":
                return PetState.THINKING;
            default:
                return PetState.IDLE;
        }
    }

    private long nextAmbientDelay() {
        long span = AMBIENT_MAX_INTERVAL_MS - AMBIENT_MIN_INTERVAL_MS;
        return AMBIENT_MIN_INTERVAL_MS + random.nextInt((int) span);
    }

    private void scheduleNextRotation(long delayMs) {
        main.removeCallbacks(rotationTickTask);
        if (animVisible) {
            main.postDelayed(rotationTickTask, delayMs);
        }
    }

    private void cancelTimers() {
        main.removeCallbacks(rotationTickTask);
        main.removeCallbacks(returnToIdleTask);
    }

    void setAnimVisible(boolean visible) {
        animVisible = visible;
        anim.setAnimVisible(visible);
        if (playback != null) { playback.visible(visible); return; }
        if (visible) {
            scheduleNextRotation(activeWorkSlot.isEmpty() ? AMBIENT_INITIAL_DELAY_MS : ACTIVE_ROTATE_INTERVAL_MS);
        } else {
            cancelTimers();
        }
    }

    void destroy() {
        cancelTimers();
        if (playback != null) playback.visible(false);
        anim.destroy();
    }
}
