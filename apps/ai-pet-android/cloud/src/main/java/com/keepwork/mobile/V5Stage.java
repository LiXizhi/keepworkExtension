package com.keepwork.mobile;

import android.Manifest;
import android.app.Activity;
import android.media.AudioAttributes;
import android.media.AudioManager;
import android.content.Context;
import android.content.pm.PackageManager;
import android.view.View;
import android.widget.FrameLayout;
import java.util.function.Consumer;
import static com.keepwork.mobile.CompanionSurface.Page;
import static com.keepwork.mobile.V5OverlayLayout.Box;
import static com.keepwork.mobile.CompanionPicker.dp;

/** Activity-only stage. The service and both activities retain a single CompanionSession. */
final class V5Stage extends FrameLayout implements CompanionSurface.Host, CompanionSession.Observer {
    final CompanionSurface surface;
    private final Activity owner;
    private final OverlayPetView avatar;
    private final StageVoiceMeter meter;
    private final Runnable close, console;
    Runnable preview, more;
    Consumer<Boolean> sheetVisibility;
    private boolean attached, previewing;
    private static int visibleStages;
    private Box pet, controls, dock, popup, voice;

    static boolean enabled(Context c) { return true; }
    static boolean visible() { return visibleStages > 0; }

    V5Stage(Activity owner, Runnable close, Runnable console) {
        super(owner);
        this.owner = owner;
        this.close = close;
        this.console = console;
        surface = new CompanionSurface(owner, CompanionSession.get(owner), this);
        SceneCache cache = null;
        try { cache = SceneCache.shared(owner); } catch (Exception ignored) {}
        avatar = new OverlayPetView(owner, cache);
        avatar.setContentDescription("轻点互动，长按打开快捷操作");
        avatar.setOnClickListener(v -> { avatar.playTapBounce(); surface.tapPet(); });
        avatar.setOnLongClickListener(v -> { surface.show(Page.MORE); return true; });
        avatar.setAnimVisible(false);
        meter = new StageVoiceMeter(owner);
        addView(avatar);
        addView(meter);
        addView(surface.tools);
        addView(surface.dock);
        addView(surface.popup);
    }

    void attach() {
        if (attached) return;
        attached = true;
        visibleStages++;
        surface.attach();
        avatar.setAnimVisible(!previewing);
        PetOverlayService.setVoiceSheetOpen(true);
    }
    void detach() {
        if (!attached) return;
        attached = false;
        syncVolumeKeys(false);
        visibleStages--;
        surface.leaveEditor();
        surface.detach();
        meter.sync(surface.s, false);
        avatar.setAnimVisible(false);
        PetOverlayService.setVoiceSheetOpen(false);
    }
    void previewVisible(boolean open) {
        previewing = open;
        if (open) surface.silenceReply();
        avatar.setAnimVisible(attached && !open);
    }
    void destroy() { detach(); avatar.destroy(); }
    boolean back() {
        if (surface.chat()) return false;
        surface.back();
        return true;
    }
    void showAppearance() { surface.show(Page.APPEARANCE); }
    void showSettings() { surface.show(Page.SETTINGS); }
    void showRoles() { surface.show(Page.ROLES); }
    void showHistory() { surface.show(Page.HISTORY); }
    void showTasks() { surface.show(Page.TASKS); }
    void showTaskInput() { surface.show(Page.TASK_INPUT); }
    void showMemory() { surface.show(Page.SAVE_MEMORY); }
    void askVoice() { surface.askVoice(); }
    void playAction() { avatar.playRandomShowcaseAction(); }
    boolean blocksStandby() { return surface.blocksStandby(); }
    @Override public void close() { close.run(); }
    @Override public void console() { console.run(); }
    @Override public void layout(boolean editor) {
        avatar.setDragonQuiet(!surface.chat());
        meter.sync(surface.s, attached && surface.chat());
        surface.tools.setVisibility(surface.chat() || surface.editorBar() || surface.s.calling() ? VISIBLE : GONE);
        if (sheetVisibility != null) sheetVisibility.accept(surface.fullSheet());
        requestLayout();
    }
    @Override public void voice(CompanionSession.VoiceRequest request) {
        if (owner instanceof CompanionActivity) ((CompanionActivity)owner).voice(request);
        else if (owner instanceof MainActivity && owner.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED)
            ((MainActivity)owner).startStageVoice(request.tapAt);
        else CompanionActivity.launch(owner,true,surface.s.target.key,request.tapAt);
    }
    // A hardware-key suggestion for this foreground stage only. Never write volume or route.
    private boolean voiceKeys;
    private void syncVolumeKeys(boolean focused) {
        CompanionSession s = surface.s;
        boolean live = attached && focused && isShown() && !owner.isFinishing() && !owner.isDestroyed()
                && s.calling() && !s.paused && !s.connecting && !s.switching
                && s.voiceKey.equals(VoiceSessionService.currentTarget());
        if (live == voiceKeys) return;
        if (live) {
            if (owner.getVolumeControlStream() != AudioManager.USE_DEFAULT_STREAM_TYPE) return;
            int stream = new AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                    .build().getVolumeControlStream();
            if (stream != AudioManager.STREAM_VOICE_CALL) return;
            owner.setVolumeControlStream(stream);
            voiceKeys = true;
        } else {
            if (owner.getVolumeControlStream() == AudioManager.STREAM_VOICE_CALL)
                owner.setVolumeControlStream(AudioManager.USE_DEFAULT_STREAM_TYPE);
            voiceKeys = false;
        }
    }

    @Override public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (attached && !focused) surface.silenceReply();
        if (attached && focused) surface.changed();
        syncVolumeKeys(focused);
    }

    @Override public void changed() {
        syncVolumeKeys(hasWindowFocus());
        CompanionSession s = surface.s;
        avatar.setRole(s.target.role);
        CompanionPicker.Role role = CompanionPicker.Role.find(s.target.role);
        avatar.setContentDescription((role == null ? "伙伴" : role.name) + "，轻点互动，长按打开快捷操作");
        if (avatar.syncDragon(s)) return;
        avatar.setPetState(s.paused || s.muted ? PetState.IDLE :
                ("listening".equals(s.state) || "buffering".equals(s.state)) ? PetState.LISTENING :
                "speaking".equals(s.state) ? PetState.SPEAKING :
                "thinking".equals(s.state) ? PetState.THINKING : PetState.IDLE);
    }

    @Override protected void onMeasure(int widthSpec,int heightSpec) {
        int w = MeasureSpec.getSize(widthSpec), h = MeasureSpec.getSize(heightSpec);
        setMeasuredDimension(w,h);
        w -= getPaddingLeft() + getPaddingRight();
        h -= getPaddingTop() + getPaddingBottom();
        pet = controls = dock = popup = voice = null;
        if (w > 0 && h > 0) placeStage(w, h);
        measureBox(avatar, pet);
        measureBox(surface.tools, controls);
        measureBox(surface.dock, dock);
        measureBox(surface.popup, popup);
        measureBox(meter, voice);
    }

    // Unlike a floating window, the activity owns the entire resized content area.
    // Reserve the composer or call actions first. A narrow IME must never cover hang-up.
    private void placeStage(int w, int h) {
        boolean typing = surface.editorBar();
        boolean dialog = !typing && !surface.chat();
        boolean call = surface.s.calling();
        int bottom = h;
        if (surface.tools.getVisibility() == VISIBLE) {
            boolean compact = dialog || h < d(280);
            int barHeight = Math.min(h, d(typing ? 56 : compact ? 52 : call ? 92 : 116));
            int inset = Math.min(d(typing ? 12 : 24), Math.max(0, (w - d(232)) / 2));
            int barWidth = Math.min(w - inset * 2, d(typing ? 540 : 360));
            int margin = typing || compact ? d(8) : Math.min(d(44), h / 16);
            bottom = Math.max(0, h - barHeight - margin);
            controls = new Box((w - barWidth) / 2, bottom, barWidth, barHeight);
            bottom = Math.max(0, bottom - d(8));
        }
        if (surface.dock.getVisibility() == VISIBLE && bottom >= d(230)) {
            int width = Math.min(d(320), w);
            bottom -= d(44);
            dock = new Box((w - width) / 2, bottom, width, d(44));
            bottom -= d(6);
        }
        if (dialog) {
            if (surface.picker()) surface.pickerHeight(bottom);
            int width = Math.min(w, d(surface.picker() ? 440 : 680));
            popup = new Box((w - width) / 2, 0, width, bottom);
            return;
        }
        if (meter.getVisibility() == VISIBLE && bottom > d(78)) {
            int height = bottom >= d(290) ? d(68) : d(29);
            bottom -= height;
            voice = new Box(0, bottom, w, height);
            bottom -= d(8);
        }
        int popupWidth = Math.min(w, d(370));
        int message = 0;
        if (surface.popup.getVisibility() == VISIBLE && bottom > 0) {
            int limit = bottom < d(170) ? bottom : Math.max(d(84), bottom / 2);
            surface.popup.measure(MeasureSpec.makeMeasureSpec(popupWidth, MeasureSpec.EXACTLY),
                    MeasureSpec.makeMeasureSpec(limit, MeasureSpec.AT_MOST));
            message = surface.popup.getMeasuredHeight();
        }
        // The saved dp preference is for the draggable overlay only. The full-screen
        // companion follows available width and shrinks when the keyboard opens.
        int preferred = Math.min(d(400), Math.round(w * (typing ? .56f : call ? .79f : .89f)));
        int size = Math.min(Math.min(preferred, w), bottom - message);
        if (size < d(76)) size = 0;
        int top = Math.max(0, (bottom - message - size) / 2);
        if (message > 0) popup = new Box((w - popupWidth) / 2, top, popupWidth, message);
        if (size > 0) pet = new Box((w - size) / 2, top + message, size, size);
    }

    private int d(int value) { return dp(owner, value); }

    private void measureBox(View v, Box b) {
        if (v == avatar) v.setVisibility(b == null ? INVISIBLE : VISIBLE);
        v.measure(MeasureSpec.makeMeasureSpec(b == null ? 0 : b.width, MeasureSpec.EXACTLY),
                MeasureSpec.makeMeasureSpec(b == null ? 0 : b.height, MeasureSpec.EXACTLY));
    }
    @Override protected void onLayout(boolean changed,int l,int t,int r,int b) {
        position(avatar, pet);
        position(surface.tools, controls);
        position(surface.dock, dock);
        position(surface.popup, popup);
        position(meter, voice);
    }
    private void position(View v, Box b) {
        if (b == null) v.layout(0,0,0,0);
        else v.layout(getPaddingLeft() + b.x, getPaddingTop() + b.y, getPaddingLeft() + b.right(), getPaddingTop() + b.bottom());
    }
}
