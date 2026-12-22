package com.keepwork.mobile;

import android.os.SystemClock;
import java.io.IOException;
import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.HashMap;
import java.util.Map;
import static com.keepwork.mobile.DragonCuePolicy.Source;
import java.util.ArrayList;
import java.util.List;
import java.util.Random;
import static com.keepwork.mobile.DragonMotion.Mode;

/** Maps the displayed conversation to a local performance. Only bundled assets; speech always takes priority. */
final class DragonPlayback {
    private final PetAnimView actor;
    private final MotionPack pack;
    private final DragonMotion motion;
    private final DragonLive live;
    private final Map<String,String> names = new HashMap<>();
    private String owner = "";
    private boolean visible = true;
    private boolean texting, muted;
    private String taskId;
    private String workScene = "";
    private boolean workReady;
    private long taskCursor;
    private DragonMotion.Clip resume;
    private String lastAnswer = "";
    private int revision;
    private final Runnable advance = () -> advanceNext();

    DragonPlayback(PetAnimView actor) {
        this.actor = actor;
        pack = actor.motionPack();
        // No dragon cue directory or media player is opened for visual-only packs.
        live = pack.hasSound ? new DragonLive(actor) : null;
        List<String> ids = new ArrayList<>();
        try {
            String[] entries = actor.getContext().getAssets().list(pack.folder);
            if (entries != null) for (String file : entries) {
                if (file.endsWith(".webp")) ids.add(file.substring(0, file.length() - 5));
            }
        } catch (IOException ignored) { /* PetAnimView keeps the static portrait. */ }
        motion = new DragonMotion(pack, ids, new Random());
        try (BufferedReader in = new BufferedReader(new InputStreamReader(
                actor.getContext().getAssets().open(pack.catalog()), StandardCharsets.UTF_8))) {
            String line;
            while ((line = in.readLine()) != null) {
                String[] parts = line.split("\t");
                if (parts.length == 3 && motion.has(parts[0])) names.put(parts[1], parts[0]);
            }
        } catch (IOException ignored) { /* Semantic and gesture selection still work. */ }
    }

    void sync(CompanionSession s) {
        if (live != null) live.sync(s);
        boolean changed = !owner.equals(s.target.key);
        if (changed) {
            if (live != null) live.reset();
            resume = null;
            owner = s.target.key;
            motion.reset();
            taskId = null;
            workScene = "";
            workReady = false;
            texting = false;
            lastAnswer = "";
        }
        RelayClient.SessionSnapshot task = s.snapshot;
        boolean approval = task != null && !task.pending.isEmpty();
        boolean pending = !s.proposal().isEmpty() || approval;
        boolean busy = task != null && task.isActive();
        boolean typing = s.waitingForReply();
        boolean finished = task != null && task.id.equals(taskId) && task.cursor >= taskCursor
                && !busy && !pending && !s.stale;
        boolean answered = texting && !typing;
        taskId = busy || approval ? task.id : null;
        if (task != null) taskCursor = task.cursor;
        texting = typing;
        muted = s.muted;
        PhoneScreenService screen = PhoneScreenService.active();
        Mode next = DragonMotion.conversation(s.calling(), s.state, s.switching || s.paused,
                muted, screen != null && screen.reviewing());
        String topic = "";
        if (next != null) {
            if (next == Mode.SPEAK) topic = voiceTopic(s);
        } else if (pack == MotionPack.DRAGON && VoiceSessionController.dragonAudible()) next = Mode.SPEAK;
        else if (s.connecting) next = Mode.CONNECT;
        else if (pending) next = Mode.APPROVAL;
        else if (typing) next = Mode.THINK;
        else if (busy || s.inFlightForDisplay()) {
            next = Mode.WORK;
            if (task != null) topic = motion.topicForPack(task.workAction + " " + task.workSummary);
        } else next = focus() ? Mode.FOCUS : Mode.IDLE;

        String scene = next == Mode.WORK && busy && task.workAction != null ? task.workAction : "";
        if (!scene.equals(workScene)) {
            workScene = scene;
            workReady = false;
            if (pack == MotionPack.DRAGON && visible && !scene.isEmpty() && !motion.has(scene)) {
                actor.prepareDragonWork(scene, () -> { if (workScene.equals(scene)) workReady = true; });
            }
        }
        DragonMotion.Clip clip = motion.update(next, topic);
        Source source = null;
        if (live != null && clip != null && next != Mode.IDLE) live.reset();
        if (!visible && clip != null) resume = clip;
        if (typing) lastAnswer = latestAnswerKey(s);
        if (motion.acceptsGesture()) {
            if (finished && ("completed".equals(task.status)
                    || "failed".equals(task.status) || "error".equals(task.status))) {
                boolean success = "completed".equals(task.status);
                clip = motion.reaction(success ? "work_done" : "work_error",
                        success ? PetState.HAPPY : PetState.ERROR);
                if (live != null && (!s.store.voiceSpeakReply() || !DragonVoice.canNarrate(actor.getContext())))
                    source = Source.RESPONSE;
            } else if (answered) {
                List<ConversationTimeline.Line> lines = s.history().lines();
                if (lines.size() >= 2) {
                    ConversationTimeline.Line last = lines.get(lines.size()-1);
                    ConversationTimeline.Line question = lines.get(lines.size()-2);
                    if (question.user && question.complete && !last.user && last.complete
                            && last.key.startsWith("text.") && last.key.endsWith(".a") && !last.key.equals(lastAnswer)
                            && question.key.equals(last.key.substring(0, last.key.length()-2) + ".u")) {
                        String prompt = question.text;
                        String id = DragonCuePolicy.requested(pack, names, prompt);
                        if (!id.isEmpty()) source = Source.TOUCH;
                        else {
                            // Never turn an assistant's suggestion or paraphrased refusal into a request.
                            id = motion.topicForPack(prompt);
                            if (DragonCuePolicy.contextual(id, prompt)) source = Source.RESPONSE;
                        }
                        clip = motion.reaction(id.isEmpty() ? motion.present() : id, PetState.IDLE);
                    }
                }
                lastAnswer = "";
            }
        }
        play(clip, source);
    }

    private static String latestAnswerKey(CompanionSession s) {
        List<ConversationTimeline.Line> lines = s.history().lines();
        for (int i = lines.size() - 1; i >= 0; i--)
            if (!lines.get(i).user) return lines.get(i).key;
        return "";
    }

    private String voiceTopic(CompanionSession s) {
        List<ConversationTimeline.Line> lines = s.history().lines();
        for (int i = lines.size() - 1; i >= 0; i--) {
            ConversationTimeline.Line line = lines.get(i);
            if (!line.key.startsWith(s.voiceKey + ".")) break;
            String choice = motion.topicForPack(line.text);
            if (!choice.isEmpty() || line.user) return choice;
        }
        return "";
    }

    private boolean focus() {
        return V5Placement.prefs(actor.getContext()).getLong("focus-clock", 0) > System.currentTimeMillis();
    }

    private void advanceNext() {
        if (!visible || actor.motionPack() != pack) return;
        if (workReady && !workScene.isEmpty()) {
            workReady = false;
            if (live != null) live.stop();
            revision++;
            actor.playScene(workScene, "", workScene, false, null);
            actor.postDelayed(advance, 6100);
            return;
        }
        DragonMotion.Clip changed = motion.free() ? motion.update(focus() ? Mode.FOCUS : Mode.IDLE, "") : null;
        DragonMotion.Clip next = changed != null ? changed : motion.advance(DragonLive.hour());
        play(next, motion.free() && DragonCuePolicy.ambient(next.id) ? Source.AMBIENT : null);
    }

    private void play(DragonMotion.Clip clip) { play(clip, null); }

    private void play(DragonMotion.Clip clip, Source source) {
        if (clip == null) return;
        if (live != null) live.stop();
        actor.removeCallbacks(advance);
        int ticket = ++revision;
        if (!visible || actor.motionPack() != pack) return;
        actor.playBundled(clip.id, clip.pose, clip.loop, () -> {
            if (live != null && visible && ticket == revision && source != null
                    && actor.motionPack() == pack) live.start(clip.id, source);
        }, () -> {
            if (visible && ticket == revision) actor.post(advance);
        });
    }

    void tap() {
        if (motion.speaking()) {
            // The voice service owns interruption. Stop the mouth immediately, even before its callback.
            play(motion.update(muted ? Mode.MUTED : Mode.LISTEN, ""));
        } else play(motion.tap(SystemClock.uptimeMillis()), Source.TOUCH);
    }
    // A short drag would cut off the lift line and consume the cooldown before landing.
    void drag() { play(motion.drag()); }
    void drop(boolean edge) { play(motion.drop(edge), Source.TOUCH); }
    void peek() { play(motion.peek()); }
    void surprise() { play(motion.surprise(), Source.TOUCH); }
    void showcase(PetState pose) {
        if (pose == PetState.IDLE && motion.free()) { play(motion.advance()); return; }
        play(motion.reaction(DragonMotion.pose(pose), pose), Source.TOUCH);
    }
    boolean localShowcase(String id) {
        if (!motion.acceptsGesture()) return true;
        if (motion.has(id)) {
            play(motion.reaction(id, PetState.IDLE), Source.TOUCH);
            return true;
        }
        // Retain explicit, existing work-gallery requests, then resume local playback.
        if (live != null) live.stop();
        revision++;
        actor.removeCallbacks(advance);
        actor.postDelayed(advance, 6500);
        return false;
    }
    void legacyVoice(boolean listening, boolean speaking) {
        workReady = false;
        workScene = "";
        play(motion.update(speaking ? Mode.SPEAK : listening ? Mode.LISTEN : Mode.IDLE, ""));
    }
    void quiet(boolean value) { if (live != null) live.quiet(value); }
    void silence() { if (live != null) live.reset(); }

    void visible(boolean value) {
        if (visible == value) return;
        visible = value;
        if (live != null) live.reset();
        actor.removeCallbacks(advance);
        revision++;
        if (value) {
            if (resume != null) play(resume);
            else play(motion.resume());
            resume = null;
        }
    }
}
