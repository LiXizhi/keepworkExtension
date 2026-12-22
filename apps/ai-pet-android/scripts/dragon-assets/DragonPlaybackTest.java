package com.keepwork.mobile;

import java.io.IOException;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.Calendar;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.SimpleTimeZone;
import java.util.TimeZone;

/** Exercise the two live surfaces' real selection and audio path, without a network or microphone. */
final class DragonPlaybackTest {
    private final CompanionSession state = new CompanionSession();
    private final PetAnimView actor;
    private final DragonPlayback playback;
    private String audio;
    private int seq;

    private static void check(boolean ok, String msg) {
        if (!ok) throw new AssertionError(msg);
    }

    private DragonPlaybackTest(Path root) { this(root, MotionPack.DRAGON); }

    private DragonPlaybackTest(Path root, MotionPack pack) {
        AssetManager assets = new AssetManager() {
            @Override String[] list(String path) {
                check(pack.folder.equals(path) || pack.hasSound && path.equals("dragon-sound"), "wrong asset pack " + path);
                return root.resolve(path).toFile().list();
            }
            @Override InputStream open(String path) throws IOException {
                check(pack.catalog().equals(path), "wrong catalog " + path);
                return Files.newInputStream(root.resolve(path));
            }
            @Override AssetFileDescriptor openFd(String path) {
                check(Files.isRegularFile(root.resolve(path)), "missing " + path);
                audio = path;
                return new AssetFileDescriptor();
            }
        };
        actor = new PetAnimView(new Activity() {
            @Override AssetManager getAssets() { return assets; }
        });
        actor.pack = pack;
        playback = new DragonPlayback(actor);
        playback.sync(state);
        frame("click_wave", false);
    }

    private void frame(String expected, boolean audible) {
        check(expected.equals(actor.clip), "expected " + expected + " but saw " + actor.clip);
        audio = null;
        MediaPlayer before = MediaPlayer.latest;
        actor.firstFrame.run();
        if (audible) {
            check(("dragon-sound/" + expected + ".mp3").equals(audio), "wrong audio " + audio + " for " + expected);
            check(MediaPlayer.latest != before, "missing player");
            MediaPlayer.latest.ready();
            check(MediaPlayer.active == MediaPlayer.latest, "silent " + expected);
            MediaPlayer.active.complete();
        } else check(audio == null && MediaPlayer.latest == before, "unexpected audio " + audio);
    }

    private void ask(String prompt, String reply, boolean paired) {
        Handler.advance(91000);
        state.waiting = true;
        playback.sync(state);
        frame("think", false);
        String key = "text." + ++seq;
        state.history().put(key+".u", true, prompt, true);
        state.history().put((paired ? key : "text.other")+".a", false, reply, true);
        state.waiting = false;
        playback.sync(state);
    }

    private void idle(Path pack, int hour) throws IOException {
        int utc = Calendar.getInstance(TimeZone.getTimeZone("UTC")).get(Calendar.HOUR_OF_DAY);
        TimeZone.setDefault(new SimpleTimeZone((hour - utc) * 3600000, "TestZone"));
        Map<String,Integer> durations = new HashMap<>();
        for (String row : Files.readAllLines(pack)) {
            String[] fields = row.split("\t");
            if (!"id".equals(fields[0])) durations.put(fields[0], Integer.parseInt(fields[6]));
        }
        long start = SystemClock.now, last = -1;
        int count = 0;
        while (SystemClock.now - start < 1800000) {
            Handler.advance(durations.get(actor.clip));
            actor.finish.run();
            Handler.advance(1);
            audio = null;
            actor.firstFrame.run();
            if (audio != null) {
                check(hour == 12 && SystemClock.now - start >= 90000, "early or night sound");
                check(last < 0 || SystemClock.now - last >= 180000, "idle spacing");
                check(DragonCuePolicy.ambient(actor.clip) && !"idle_breath".equals(actor.clip), actor.clip);
                MediaPlayer.latest.ready();
                check(MediaPlayer.active != null && MediaPlayer.active.volume <= .5f, "ambient volume");
                MediaPlayer.active.complete();
                count++;
                last = SystemClock.now;
            }
        }
        check(hour == 12 ? count > 0 && count <= 10 : count == 0, "ambient count " + count);
        System.out.println("PASS simulated 30 minutes at hour " + hour + ", ambient cues " + count);
    }

    private void cases(Path root) throws IOException {
        V5Placement.level = DragonCuePolicy.TOUCH_ONLY;
        for (String row : Files.readAllLines(root.resolve("dragon-catalog.tsv"))) {
            String[] fields = row.split("\t");
            ask("表演" + fields[1], "好呀", true);
            frame(fields[0], true);
            Runnable last = actor.firstFrame;
            playback.sync(state);
            check(actor.firstFrame == last, "replayed chat on refresh");
        }
        check(seq == 189, "catalog size");
        ask("今天是我的生日", "生日快乐", true);
        frame("birthday_candle", false);
        V5Placement.level = DragonCuePolicy.OCCASIONAL;
        ask("别跳舞", "那我们听音乐吧", true);
        frame("present_palms", false);
        ask("表演机械舞", "旧的答复", false);
        frame("idle_breath", false);
        ask("无线调试怎么连接", "检查设置", true);
        frame("inspect_chip", false);
        ask("今天是我的生日", "生日快乐", true);
        frame("birthday_candle", true);

        Handler.advance(91000);
        playback.drag();
        frame("drag_lift", false);
        playback.drop(true);
        frame("sneak_peek", true);
        ask("表演机械舞", "好", true);
        Runnable late = actor.firstFrame;
        state.calling = true;
        state.state = "listening";
        playback.sync(state);
        MediaPlayer before = MediaPlayer.latest;
        late.run();
        check(before == MediaPlayer.latest, "stale frame started speech in call");
        frame("listen", false);
        state.state = "speaking";
        playback.sync(state);
        frame("talk_small", false);
        state.calling = false;
        state.state = "";
        playback.sync(state);
        Handler.advance(91000);
        state.snapshot = new RelayClient.SessionSnapshot();
        playback.sync(state);
        frame("work_wait", false);
        state.snapshot.pending = Collections.emptyList();
        state.snapshot.status = "completed";
        playback.sync(state);
        frame("work_done", true);
        Handler.advance(91000);
        state.readout = true;
        state.snapshot = new RelayClient.SessionSnapshot();
        playback.sync(state);
        state.snapshot.pending = Collections.emptyList();
        state.snapshot.status = "completed";
        playback.sync(state);
        frame("work_done", false);
        check(MediaPlayer.active == null && Handler.pending.isEmpty(), "leaked playback");
        System.out.println("PASS live timeline to first frame and matching tracks for 189 actions, refusals, mismatched answers, work, drag, calls and task narration");
    }

    private void fishCases(Path root) throws IOException {
        V5Placement.level = DragonCuePolicy.OCCASIONAL;
        for (String row : Files.readAllLines(root.resolve("fish-catalog.tsv"))) {
            String[] fields = row.split("\t");
            ask("大肥鱼，请表演一下" + fields[1] + "！", "好呀", true);
            frame(fields[0], false);
        }
        check(seq == 75, "fish catalog size");
        ask("可以吹泡泡吗", "当然", true);
        frame("whale_bubbles", false);
        ask("不要吹泡泡，敲敲玻璃吧", "好", true);
        frame("tap_glass", false);
        playback.drag();
        frame("drag_lift", false);
        playback.drop(true);
        frame("whisper_peek", false);
        state.snapshot = new RelayClient.SessionSnapshot();
        state.snapshot.pending = Collections.emptyList();
        state.snapshot.workAction = "coding";
        playback.sync(state);
        frame("coding_desk", false);
        state.snapshot.status = "completed";
        playback.sync(state);
        frame("work_done", false);
        state.calling = true;
        state.state = "listening";
        playback.sync(state);
        frame("listen", false);
        state.history().put("voice.1", true, "我们吃火锅吧", true);
        state.state = "speaking";
        playback.sync(state);
        frame("talk_small", false);
        actor.finish.run();
        Handler.advance(1);
        frame("eat_hotpot", false);
        playback.tap();
        frame("listen", false);
        Runnable stale = actor.finish;
        playback.visible(false);
        actor.pack = MotionPack.DRAGON;
        stale.run();
        Handler.advance(1);
        check(Handler.pending.isEmpty() && MediaPlayer.active == null, "stale fish callback");
        System.out.println("PASS fish: 75 named reactions, dialogue, drag, task, voice interruption and audio isolation");
    }

    public static void main(String[] args) throws Exception {
        // Only the test JVM's time zone changes.
        Path root = Paths.get(args[0]), pack = Paths.get(args[1]);
        new DragonPlaybackTest(root).idle(pack, 1);
        DragonPlaybackTest test = new DragonPlaybackTest(root);
        test.idle(pack, 12);
        test.cases(root);
        new DragonPlaybackTest(root, MotionPack.FISH).fishCases(root);
    }
}

class RelayClient {
    static class SessionSnapshot {
        String status = "awaiting", id = "test", workAction = "", workSummary = "";
        long cursor;
        List<String> pending = Collections.singletonList("approval");
        boolean isActive() { return "awaiting".equals(status); }
    }
}
class DragonVoice {
    static boolean canNarrate(Context context) { return true; }
}
