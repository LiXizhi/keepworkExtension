package com.keepwork.mobile;

import android.content.Context;
import android.widget.Toast;

/** Per-surface owner for the settings audition and visible workspace speech. Never starts capture. */
final class DragonSpeech implements VoiceSessionController.Listener {
    private final Context context;
    private final CompanionSession session;
    private final Runnable redraw;
    private final TaskReplySpeech tasks = new TaskReplySpeech();
    private VoiceSessionController controller;
    private DragonSound sample;
    private boolean preview;

    DragonSpeech(Context c, CompanionSession session, Runnable redraw) {
        context = c;
        this.session = session;
        this.redraw = redraw;
    }

    private VoiceSessionController player() {
        if (controller == null) controller = new VoiceSessionController(context, this);
        return controller;
    }

    boolean playing() {
        return (sample != null && sample.demoPlaying()) || controller != null && controller.state() == VoiceSessionController.State.SPEAKING;
    }

    private boolean enabled() {
        return "gpt".equals(session.target.role) || ("deepseek".equals(session.target.role)
                && DragonVoice.forRole(context, session.target.role) != null);
    }

    void update(boolean visible, boolean audition) {
        if (!visible || session.switching || session.calling() || !enabled()) {
            if (controller != null || sample != null) detach();
            tasks.update(session, null, false);
            return;
        }
        if (!audition && preview) stop();
        boolean auto = !audition && session.hasRemote() && session.store.voiceSpeakReply()
                && DragonVoice.canNarrate(context);
        tasks.update(session, auto ? player() : controller, auto);
    }

    void replay() {
        if (playing()) { stop(); return; }
        if (!enabled()) return;
        tasks.replay(session, player());
    }

    void yuanqi() {
        if (playing()) { stop(); return; }
        stop();
        preview = true;
        if (sample == null) sample = new DragonSound(context);
        sample.demo(redraw);
        redraw.run();
    }

    void original() {
        stop();
        if (VoiceArbiter.shared().activeMode() != VoiceArbiter.Mode.NONE) return;
        preview = true;
        if (sample == null) sample = new DragonSound(context);
        sample.play("click_wave");
    }

    void audition() {
        if (playing()) { stop(); return; }
        stop();
        preview = true;
        player().previewCompanion();
    }

    void stop() {
        preview = false;
        if (sample != null) sample.stop();
        if (controller != null) controller.stopSpeaking();
    }

    void detach() {
        preview = false;
        if (sample != null) sample.stop();
        sample = null;
        if (controller != null) controller.destroy();
        controller = null;
        tasks.reset(null);
    }

    @Override public void onStateChanged(VoiceSessionController.State state, String message) {
        if (controller == null) return;
        if (state != VoiceSessionController.State.SPEAKING && !message.isEmpty()
                && !"播报完成".equals(message) && !"已停止播报".equals(message))
            Toast.makeText(context, message, Toast.LENGTH_SHORT).show();
        redraw.run();
    }
    @Override public void onPartialTranscript(String ignored) {}
    @Override public void onFinalUtterance(String ignored) {}
    @Override public void onLevelChanged(float ignored) {}
}
