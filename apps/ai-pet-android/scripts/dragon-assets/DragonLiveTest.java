package com.keepwork.mobile;

import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.HashMap;
import java.util.Map;

import static com.keepwork.mobile.DragonCuePolicy.*;
import static com.keepwork.mobile.DragonCuePolicy.Source.*;

/** Host tests with real cue policy, live gates, player and voice arbitration. */
final class DragonLiveTest {
    private static void check(boolean value, String why) {
        if (!value) throw new AssertionError(why);
    }

    private static void cadence(String file) throws Exception {
        Map<String,String> names = new HashMap<>();
        for (String line : Files.readAllLines(Paths.get(file))) {
            String[] fields = line.split("\t");
            names.put(fields[1], fields[0]);
        }
        check(names.size() == 189, "duplicate display names");
        for (Map.Entry<String,String> e : names.entrySet()) {
            check(e.getValue().equals(requested(MotionPack.DRAGON, names, "小龙女，表演一下" + e.getKey() + "！")), e.getKey());
            check(requested(MotionPack.DRAGON, names, "别表演" + e.getKey()).isEmpty(), "negation");
        }
        check(requested(MotionPack.DRAGON, names, "表演../../other").isEmpty(), "untrusted input");
        DragonCuePolicy p = new DragonCuePolicy();
        for (int hour=0; hour<24; hour++) {
            boolean day = hour >= 8 && hour < 22;
            check(p.accepts("read", AMBIENT, OCCASIONAL, hour, 90000, 0) == day, "quiet hours");
            check(p.accepts("birthday_candle", RESPONSE, OCCASIONAL, hour, 90000, 0) == day, "night reply");
            check(!p.accepts("read", AMBIENT, TOUCH_ONLY, hour, 92000, 0), "touch only");
            check(!p.accepts("read", RESPONSE, TOUCH_ONLY, hour, 92000, 0), "touch only reply");
            check(p.accepts("read", TOUCH, TOUCH_ONLY, hour, 0, 0), "direct interaction");
            check(!p.accepts("read", TOUCH, OFF, hour, 999999, 0), "off");
        }
        check(!p.accepts("read", AMBIENT, OCCASIONAL, 9, 89999, 0), "early idle");
        check(!p.accepts("idle_breath", AMBIENT, OCCASIONAL, 9, 999999, 0), "routine breathing");
        check(!p.accepts("click_wave", AMBIENT, OCCASIONAL, 9, 999999, 0), "unsolicited speech");
        for (String line : new String[]{"无线调试怎么连接", "帮我分析一下这个问题", "哪个表格更合适", "怎么搜索这个文件",
                "安静点", "你好像卡住了", "测试数据线", "别跳舞", "不吹口琴", "盖章动作", "你才笨笨", "今天会下雨吗",
                "今天不是我生日", "帮我写一句生日快乐", "翻译一下“你好”", "谢谢，请安静点"}) {
            check(!contextual(DragonMotion.topic(line), line), "unexpected automatic sound: " + line);
        }
        for (String line : new String[]{"小龙女，你好呀！", "今天是我的生日", "新年快乐", "谢谢你", "击掌", "比心",
                "哈哈哈", "晚安", "喝口水吧", "外面下雪了", "好热啊", "跳个机械舞", "跳支舞吧"}) {
            check(contextual(DragonMotion.topic(line), line), "missing reaction: " + line);
        }
        p.played("read", AMBIENT, 90000);
        check(!p.accepts("coffee", AMBIENT, OCCASIONAL, 9, 269999, 0), "ambient cooldown");
        check(p.accepts("coffee", AMBIENT, OCCASIONAL, 9, 270000, 0), "ambient expiry");
        check(!p.accepts("coffee", TOUCH, OCCASIONAL, 9, 101999, 0), "tap burst");
        check(p.accepts("coffee", TOUCH, OCCASIONAL, 9, 102000, 0), "tap expiry");
        p.played("coffee", TOUCH, 102000);
        check(!p.accepts("coffee", TOUCH, OCCASIONAL, 9, 191999, 0), "same clip");
        check(!p.accepts("read", RESPONSE, OCCASIONAL, 9, 149999, 0), "tap shortened cooldown");
        check(p.accepts("snowball", RESPONSE, OCCASIONAL, 9, 150000, 0), "response expiry");
        p.afterVoice(300000);
        check(!p.accepts("read", TOUCH, OCCASIONAL, 9, 302999, 0), "hangup grace");
        check(!p.accepts("read", AMBIENT, OCCASIONAL, 9, 389999, 0), "post-call quiet");
        check(!p.accepts("read", RESPONSE, OCCASIONAL, 9, 329999, 0), "post-call reaction");
        System.out.println("PASS 189 exact requests, 24 hours, opt-out and repetition limits");
    }

    private final CompanionSession state = new CompanionSession();
    private final Activity phone = new Activity();
    private final PetAnimView view = new PetAnimView(phone);
    private final DragonLive home = new DragonLive(view);
    private final DragonLive floating = new DragonLive(new PetAnimView(new Context()));
    private final VoiceArbiter voice = VoiceArbiter.shared();

    private void blocked(DragonLive player, String why) {
        MediaPlayer before = MediaPlayer.latest;
        player.start("first", TOUCH);
        check(MediaPlayer.latest == before, why);
    }

    private void playing(DragonLive player) {
        MediaPlayer old = MediaPlayer.latest;
        player.start("first", TOUCH);
        check(MediaPlayer.latest != old, "did not create a player");
        MediaPlayer.latest.ready();
        check(MediaPlayer.active != null && MediaPlayer.active.volume < 1f, "expected a softer local cue");
    }

    private void cases() {
        home.sync(state);
        floating.sync(state);
        phone.audio.ringer = 1; blocked(home, "vibrate"); phone.audio.ringer = 2;
        phone.audio.media = 0; blocked(home, "zero volume"); phone.audio.media = 7;
        phone.lock.locked = true; blocked(home, "locked"); phone.lock.locked = false;
        phone.power.interactive = false; blocked(home, "screen off"); phone.power.interactive = true;
        phone.notices.dnd = true; blocked(home, "DND"); phone.notices.dnd = false;
        view.shown = false; blocked(home, "hidden"); view.shown = true;
        view.focus = false; blocked(home, "lost focus"); view.focus = true;
        V5Stage.visible = true; blocked(floating, "duplicate overlay"); V5Stage.visible = false;
        home.quiet(true); blocked(home, "settings"); home.quiet(false);
        V5Placement.level = OFF; blocked(home, "preference"); V5Placement.level = OCCASIONAL;
        V5Placement.focus = Long.MAX_VALUE; blocked(home, "focus mode"); V5Placement.focus = 0;
        state.waiting = true; blocked(home, "typing"); state.waiting = false;
        state.calling = true; blocked(floating, "connecting"); state.calling = false;
        state.paused = true; blocked(home, "paused call"); state.paused = false;
        state.muted = true; blocked(home, "muted call"); state.muted = false;
        VoiceSessionController.audible = true; blocked(home, "narration"); VoiceSessionController.audible = false;

        home.start("first", TOUCH);
        MediaPlayer pending = MediaPlayer.latest;
        long epoch = voice.acquisitionEpoch();
        check(voice.acquirePlayback("readout", null), "readout blocked");
        pending.ready();
        check(pending.released && pending.startedAt < 0, "late prepare after takeover");
        blocked(home, "pending readout");
        voice.release(VoiceArbiter.Mode.REPLY_PLAYBACK, "readout");
        playing(home);
        check(voice.acquisitionEpoch() == epoch+1, "cue changed dictation epoch");
        check(voice.acquireRealtimeCall("call", null) == VoiceArbiter.Result.GRANTED, "call blocked");
        check(MediaPlayer.active == null && voice.ownsRealtimeCall("call"), "cue still playing over call");
        home.sync(state);
        voice.release(VoiceArbiter.Mode.REALTIME_CALL, "call");
        home.sync(state);
        Handler.advance(90001);
        playing(floating);
        MediaPlayer current = MediaPlayer.active;
        home.start("next", TOUCH);
        check(MediaPlayer.active == current && MediaPlayer.latest == current, "cross-surface overlap");
        check(voice.acquireDictation("mic", false, null) == VoiceArbiter.Result.GRANTED, "dictation blocked");
        check(MediaPlayer.active == null && voice.isDictationActive(), "dictation overlap");
        voice.release(VoiceArbiter.Mode.DICTATION, "mic");
        Handler.advance(90001);
        playing(home);
        check(voice.acquireWebCapture("web", null) && MediaPlayer.active == null, "web capture overlap");
        voice.release(VoiceArbiter.Mode.WEB_CAPTURE, "web");
        Handler.advance(90001);
        playing(home);
        check(voice.acquirePlayback("readout", null) && MediaPlayer.active == null, "narration overlap");
        voice.release(VoiceArbiter.Mode.REPLY_PLAYBACK, "readout");
        Handler.advance(90001);
        playing(home);
        view.shown = false;
        Handler.advance(150);
        check(MediaPlayer.active == null && Handler.pending.isEmpty(), "hidden player not released");
        System.out.println("PASS shared live player cooldown, late prepare cancellation, call / dictation / narration / web priority, focus and device gates");
    }

    public static void main(String[] args) throws Exception {
        cadence(args[0]);
        new DragonLiveTest().cases();
    }
}

class Activity extends Context {}
class View { static final int VISIBLE = 0; }
class PetAnimView extends Handler {
    final Context context;
    boolean shown = true, focus = true;
    String clip;
    Runnable firstFrame, finish;
    PetAnimView(Context c) { super(null); context = c; }
    MotionPack pack = MotionPack.DRAGON;
    MotionPack motionPack() { return pack; }
    void playBundled(String id, PetState pose, boolean loop, Runnable start, Runnable end) {
        clip = id;
        firstFrame = start;
        finish = end;
    }
    void prepareDragonWork(String id, Runnable callback) {
        if (pack != MotionPack.DRAGON) throw new AssertionError("cross-role gallery request");
    }
    void playScene(String id, String path, String name, boolean loop, Runnable end) {}
    Context getContext() { return context; }
    boolean isAttachedToWindow() { return true; }
    boolean isShown() { return shown; }
    boolean hasWindowFocus() { return focus; }
    int getWindowVisibility() { return 0; }
    int getWidth() { return 200; }
    int getHeight() { return 200; }
}
class V5Stage {
    static boolean visible;
    static boolean visible() { return visible; }
}
class V5Placement {
    static int level = 2;
    static long focus;
    static V5Placement prefs(Context c) { return new V5Placement(); }
    int getInt(String key,int def) { return level; }
    long getLong(String key,long def) { return focus; }
}
class VoiceSessionController {
    static boolean audible;
    static boolean dragonAudible() { return audible; }
}
class CompanionSession {
    final ConversationTimeline timeline = new ConversationTimeline();
    final CompanionSession target = this, store = this;
    String key = "dragon", voiceKey = "voice", state = "";
    RelayClient.SessionSnapshot snapshot;
    boolean stale, readout;
    boolean voiceSpeakReply() { return readout; }
    String proposal() { return ""; }
    boolean inFlightForDisplay() { return false; }
    ConversationTimeline history() { return timeline; }
    boolean calling, connecting, paused, muted, resumeRequested, switching, waiting;
    boolean calling() { return calling; }
    boolean waitingForReply() { return waiting; }
}
class PowerManager {
    boolean interactive = true;
    boolean isInteractive() { return interactive; }
}
class KeyguardManager {
    boolean locked;
    boolean isKeyguardLocked() { return locked; }
}
class NotificationManager {
    static final int INTERRUPTION_FILTER_ALL = 1;
    boolean dnd;
    int getCurrentInterruptionFilter() { return dnd ? 2 : INTERRUPTION_FILTER_ALL; }
}
