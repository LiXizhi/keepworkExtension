package com.keepwork.mobile;

import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;

public final class VoiceUplinkTest {
    private static void check(boolean ok, String why) {
        if (!ok) throw new AssertionError(why);
    }

    private static void playbackOrder() {
        VoiceAudio<String, String> devices = new VoiceAudio<>(mic -> {}, track -> {});
        devices.newRecorder().prepare(() -> "mic");
        check(!devices.shouldPreparePlayer(false, false, false), "allocation alone started playback");
        check(devices.shouldPreparePlayer(false, true, false), "recording waited for socket");
        VoiceAudio.Device<String> player = devices.newPlayer();
        check(!devices.shouldPreparePlayer(false, true, true), "socket duplicated pending player");
        player.prepare(() -> "player");
        check(!devices.ready(false, true), "player bypassed session barrier");
        devices.sessionReady = true;
        check(devices.ready(false, true) && !devices.shouldPreparePlayer(false, true, true),
                "session did not reuse prepared player");
        devices.close();

        check(!devices.shouldPreparePlayer(false, false, false), "previous session survived close");
        devices.sessionReady = true;
        check(devices.shouldPreparePlayer(false, false, false), "missed early session greeting");
        devices.newPlayer().prepare(() -> "greeting");
        check(!devices.ready(false, false), "greeting admitted inactive recorder");
        devices.close();

        check(devices.shouldPreparePlayer(true, false, false), "muted call waited for microphone");
        devices.newPlayer().prepare(() -> "muted");
        devices.sessionReady = true;
        check(devices.ready(true, false) && !devices.shouldPreparePlayer(true, false, true),
                "muted call did not reuse its player");
        devices.close();
    }

    private static void screenSilence() {
        byte[] silence = new byte[1280];
        VoiceUplink plain = new VoiceUplink();
        VoiceUplink screen = new VoiceUplink(true);
        plain.ready();
        screen.ready();
        int count = 0;
        for (int n = 0; n < 250; n++) {
            check(plain.offer(silence, silence.length) && plain.poll() != null, "ordinary call changed");
            check(screen.offer(silence, silence.length), "quiet frame rejected");
            boolean sent = screen.poll() != null;
            if (n < 40) check(sent, "speech endpoint clipped");
            if (sent) count++;
        }
        check(count == 82, "ten seconds of silence should retain 1.6 s then one frame per 200 ms");
        for (int value : new int[]{33, -33, 32767, -32768}) {
            byte[] voice = new byte[1280];
            voice[1278] = (byte) value;
            voice[1279] = (byte) (value >> 8);
            check(screen.offer(voice, voice.length) && java.util.Arrays.equals(voice, screen.poll()),
                    "lost or changed the first non-quiet frame");
            for (int n = 0; n < 40; n++)
                check(screen.offer(silence, 1280) && screen.poll() != null, "lost trailing pause");
            check(screen.offer(silence, 1280) && screen.poll() == null, "did not reduce idle traffic");
        }
        check(screen.offer(silence, 1260) && screen.poll().length == 1260, "partial read discarded");
        screen.close();
        check(!screen.offer(silence, 1280), "accepted silence after revocation");
        plain.close();
    }

    private static void congestion() throws InterruptedException {
        VoiceUplink stream = VoiceUplink.forCall(true, true);
        stream.ready();
        byte[] pcm = new byte[640];
        Runnable commit = () -> { throw new AssertionError("queue invoked the commit"); };
        check(stream.offer(pcm, pcm.length), "opening frame");
        byte[] writing = stream.take();
        // A writer held for 5.8 s can still send the whole phrase in order.
        for (int i = 1; i <= 290; i++) {
            pcm[0] = (byte)i;
            check(stream.offer(pcm, pcm.length, i == 240 ? commit : null), "early overflow");
            String marker = stream.takeDiagnostic();
            check(i == 150 ? "uplink-backlog".equals(marker) : marker == null, "noisy warning");
        }
        check(stream.afterSending(writing) == null, "early commit");
        for (int i = 1; i <= 290; i++) {
            byte[] frame = stream.take();
            check(frame[0] == (byte)i, "backlog reordered");
            check(stream.afterSending(frame) == (i == 240 ? commit : null), "lost commit boundary");
            String marker = stream.takeDiagnostic();
            check(i == 260 ? "uplink-drained".equals(marker) : marker == null, "noisy recovery");
        }
        check(stream.poll() == null && !stream.closed(), "duplicated or closed after recovery");
        for (int i = 0; i < 150; i++) check(stream.offer(pcm, pcm.length), "second backlog");
        check("uplink-backlog".equals(stream.takeDiagnostic()), "warning did not rearm");
        stream.close();
        check(!stream.offer(pcm, pcm.length) && stream.takeDiagnostic() == null,
                "revocation misreported as overflow or recovery");
    }

    private static void liveOverflow(boolean inFlight) throws InterruptedException {
        VoiceUplink stream = VoiceUplink.forCall(true, true);
        stream.ready();
        byte[] pcm = new byte[640];
        check(stream.offer(pcm, pcm.length, () -> {}), "first frame");
        byte[] writing = stream.take();
        if (!inFlight) check(stream.afterSending(writing) != null, "finished frame lost its action");
        for (int i = 0; i < 300; i++) check(stream.offer(pcm, pcm.length), "6 s budget");
        check(!stream.offer(pcm, pcm.length) && stream.closed(), "overflow failed open");
        stream.close();
        stream.ready();
        check((inFlight ? "uplink-full-inflight" : "uplink-full-ready").equals(stream.takeDiagnostic()),
                "lost writer position on close");
        check(stream.takeDiagnostic() == null && stream.afterSending(writing) == null
                && stream.take() == null, "late commit, extra event or audio after overflow");
    }

    public static void main(String[] args) throws Exception {
        playbackOrder();
        screenSilence();
        congestion();
        liveOverflow(false);
        liveOverflow(true);
        java.util.concurrent.atomic.AtomicInteger disposed = new java.util.concurrent.atomic.AtomicInteger();
        VoiceAudio<String, String> devices = new VoiceAudio<>(mic -> disposed.incrementAndGet(),
                track -> disposed.incrementAndGet());
        VoiceAudio.Device<String> stopped = devices.newPlayer();
        java.util.concurrent.CountDownLatch entered = new java.util.concurrent.CountDownLatch(1);
        java.util.concurrent.CountDownLatch returning = new java.util.concurrent.CountDownLatch(1);
        FutureTask<Void> building = new FutureTask<>(() -> {
            stopped.prepare(() -> {
                entered.countDown();
                try { returning.await(); }
                catch (InterruptedException e) { throw new AssertionError(e); }
                return "old";
            });
            return null;
        });
        Thread worker = new Thread(building);
        worker.setDaemon(true);
        worker.start();
        check(entered.await(1, TimeUnit.SECONDS), "did not start playback preparation");
        devices.close();
        check(!devices.shouldPreparePlayer(false, false, false), "closed call requested playback");
        check(devices.shouldPreparePlayer(false, false, true), "old player blocked new socket");
        VoiceAudio.Device<String> resumedPlayer = devices.newPlayer();
        resumedPlayer.prepare(() -> "new");
        returning.countDown();
        building.get(1, TimeUnit.SECONDS);
        check(disposed.get() == 1 && stopped.get() == null && "new".equals(resumedPlayer.get()),
                "old playback leaked or replaced resumed player");
        check(!devices.shouldPreparePlayer(false, false, true), "late result reopened player slot");
        stopped.prepare(() -> { throw new AssertionError("started after close"); });
        devices.close();
        devices.close();
        check(disposed.get() == 2 && resumedPlayer.get() == null, "close must release once");

        // Both drivers can initialize while the main thread handles gateway
        // events. Cancelling a recorder must not cancel its sibling player.
        java.util.concurrent.CountDownLatch requested = new java.util.concurrent.CountDownLatch(1);
        java.util.concurrent.CountDownLatch finish = new java.util.concurrent.CountDownLatch(1);
        VoiceAudio.Device<String> oldMic = devices.newRecorder();
        FutureTask<Void> delayed = new FutureTask<>(() -> {
            oldMic.prepare(() -> {
                requested.countDown();
                try { finish.await(); }
                catch (InterruptedException e) { throw new AssertionError(e); }
                return "muted";
            });
            return null;
        });
        Thread driver = new Thread(delayed);
        driver.setDaemon(true);
        driver.start();
        check(requested.await(1, TimeUnit.SECONDS), "recorder did not start preparing");
        check(!devices.shouldPreparePlayer(false, false, false), "contended with recorder setup");
        check(devices.shouldPreparePlayer(false, false, true), "early socket waited for recorder");
        devices.newPlayer().prepare(() -> "playback");
        check(!devices.ready(true, false), "missing session/history barrier");
        devices.sessionReady = true;
        check(!devices.ready(false, false), "admitted unstarted recorder");
        devices.stopRecorder();
        check(devices.ready(true, false), "mute stuck waiting for cancelled microphone");
        VoiceAudio.Device<String> freshMic = devices.newRecorder();
        freshMic.prepare(() -> "unmuted");
        check(!devices.ready(false, false), "allocated microphone treated as recording");
        finish.countDown();
        delayed.get(1, TimeUnit.SECONDS);
        check(devices.recorder() == freshMic && oldMic.get() == null && disposed.get() == 3,
                "late muted recorder replaced the new owner or leaked");
        check(devices.ready(false, true), "lost session event while preparing");
        devices.close();
        check(!devices.sessionReady && !devices.ready(false, true) && disposed.get() == 5,
                "old devices survived interruption");
        devices.newRecorder().prepare(() -> "resumed");
        devices.sessionReady = true;
        check(!devices.ready(false, true), "sent before player ready");
        devices.newPlayer().prepare(() -> "resumed");
        check(devices.ready(false, true), "player finishing last deadlocked startup");
        devices.close();
        check(disposed.get() == 7, "resumed devices not released");

        long click = 42000L;
        check(!VoiceUplink.startupExpired(false, click, click + 11999), "expired early");
        check(VoiceUplink.startupExpired(false, click, click + 12000), "late ready accepted");
        check(VoiceUplink.startupExpired(false, click, click + 34000), "missed delayed callback");
        check(!VoiceUplink.startupExpired(true, click, click + 34000), "unmute expired a live session");
        long resumed = click + 34000;
        check(!VoiceUplink.startupExpired(false, resumed, resumed + 1), "resume has no new budget");
        check(VoiceUplink.startupExpired(false, resumed, resumed + 12000), "resume never expired");

        // Reuse one AudioRecord buffer as on the device. Every 40 ms adds one frame.
        for (int delayMs : new int[]{0, 8400, 10440}) {
            VoiceUplink stream = new VoiceUplink();
            byte[] frame = new byte[1280];
            for (int i = 0; i < delayMs / 40; ++i) {
                frame[0] = (byte)i;
                check(stream.offer(frame, frame.length), "capture blocked by setup");
            }
            check(stream.poll() == null, "uplink opened before session/history ready");
            stream.ready();
            frame[0] = 99;
            check(stream.offer(frame, 124), "lost first live audio");
            for (int i = 0; i < delayMs / 40; ++i)
                check(stream.take()[0] == (byte)i, "lost, overwritten or reordered onset");
            byte[] last = stream.take();
            check(last[0] == 99 && last.length == 124 && stream.poll() == null, "short read or duplicate");
        }
        byte[] pcm = new byte[1280];
        VoiceUplink slow = new VoiceUplink();
        for (int i = 0; i < 300; ++i) check(slow.offer(pcm, 1280), "12s budget");
        check(slow.takeDiagnostic() == null, "startup reported as live congestion");
        check(!slow.offer(pcm, 1280), "unbounded queue");
        slow.ready();
        check("uplink-full-startup".equals(slow.takeDiagnostic())
                && slow.takeDiagnostic() == null, "startup overflow diagnosis");
        check(slow.poll() == null, "do not send a truncated utterance on overflow");

        for (boolean ready : new boolean[]{false, true}) {
            VoiceUplink old = new VoiceUplink();
            if (ready) old.ready();
            else old.offer(pcm, pcm.length);
            FutureTask<byte[]> sender = new FutureTask<>(old::take);
            Thread thread = new Thread(sender);
            thread.setDaemon(true);
            thread.start();
            old.close();
            old.ready(); // late ready callback after mute, pause or hang-up
            check(!old.offer(pcm, pcm.length), "stale capture accepted");
            check(sender.get(1, TimeUnit.SECONDS) == null && old.poll() == null, "stale PCM leaked");
        }
        System.out.println("VoiceUplink startup OK");
    }
}
