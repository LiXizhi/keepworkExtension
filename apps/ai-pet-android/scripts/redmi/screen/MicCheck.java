package com.keepwork.mobile;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.media.AudioDeviceInfo;
import android.media.AudioRecord;
import android.media.AudioTrack;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.accessibility.AccessibilityNodeInfo;
import java.lang.reflect.Field;
import java.util.concurrent.atomic.AtomicBoolean;

/** UI driver and passive, metadata-only observer of the normal application service. */
public final class MicCheck extends Instrumentation implements VoiceSessionService.StateListener {
    private static final String APP = "com.baifan.mobile.v5qa", CARDS = "com.baifan.cardcheck102";
    private static final String SYS = "com.android.systemui";
    private static final String[] COLORS = {"红|紅", "蓝|藍", "绿|綠"};
    private static final String[] SHAPES = {"圆|圓", "三角", "方形|方块|方塊"};
    private static final String[] NUMBERS = {"583", "926", "741"};
    private final AtomicBoolean closed = new AtomicBoolean();
    private volatile long deadline, heartbeat;
    private volatile int page, turn, count;
    private volatile int playingPrompt;
    private String cardLabel;
    private volatile boolean ownCall, ownProjection, done, disconnected, busy;
    private boolean pickCards, suppressHistory, previousStale;
    private volatile boolean correctQuestion, correctAnswer, unexpected;
    private volatile long answered;
    private volatile Activity activity;
    private volatile String failure;
    private Context app;
    private CompanionSession session;
    private PhoneScreenService screen;
    private AudioRecord mic;
    private AudioTrack output;
    private Handler main;
    private static long now() { return SystemClock.elapsedRealtime(); }

    private synchronized void note(String name) {
        Bundle data = new Bundle();
        data.putString("stream", "\nMIC102 " + now() + " R" + turn + " " + name + "\n");
        sendStatus(0, data);
    }
    private void require(boolean ok, String code) {
        if (!ok) { failure = code; throw new IllegalStateException(); }
    }
    private void pulse() {
        heartbeat = now();
        require(!closed.get() && heartbeat < deadline, "TIMEOUT");
        require(!disconnected, "DISCONNECTED");
        require(!unexpected, "UNEXPECTED_SPEECH");
    }
    private void cleanup() {
        if (!closed.compareAndSet(false, true)) return;
        VoiceSessionService.removeListener(this);
        try {
            if (ownCall && session != null) session.hangup();
        } finally {
            try {
                if (ownCall && VoiceSessionService.isRunning()) VoiceSessionService.stopNow();
            } finally {
                if (suppressHistory) session.stale = previousStale;
                if (ownProjection && PhoneScreenService.active() != null) PhoneScreenService.stopSharing();
            }
        }
    }
    // The phone stops independently of adb, the Mac and any blocked accessibility query.
    private void watchdog() {
        while (!done) {
            if (now() >= deadline || now() - heartbeat > 3500) {
                main.postAtFrontOfQueue(this::cleanup);
                SystemClock.sleep(2200);
                if (!done && ((ownCall && VoiceSessionService.isRunning()) ||
                        (ownProjection && PhoneScreenService.active() != null))) {
                    android.os.Process.killProcess(android.os.Process.myPid());
                }
                return;
            }
            SystemClock.sleep(100);
        }
    }
    @Override public void onCreate(Bundle args) {
        super.onCreate(args);
        page = Integer.parseInt(args.getString("page", "0"));
        count = Integer.parseInt(args.getString("count", "3"));
        pickCards = "yes".equals(args.getString("pickCards"));
        if (!"yes".equals(args.getString("live"))) {
            finish(Activity.RESULT_CANCELED, new Bundle());
            return;
        }
        start();
    }
    @Override public void callActivityOnResume(Activity a) {
        super.callActivityOnResume(a);
        if (a instanceof MainActivity) activity = a;
    }
    private static Object field(Class<?> type, Object owner, String name) throws Exception {
        Field f = type.getDeclaredField(name);
        f.setAccessible(true);
        return f.get(owner);
    }
    private static boolean same(CharSequence s, String key) { return s != null && key.contentEquals(s); }
    private AccessibilityNodeInfo node(AccessibilityNodeInfo n, String pkg, String key) {
        if (n == null || !same(n.getPackageName(), pkg)) return null;
        if (n.isVisibleToUser() && (same(n.getText(), key) || same(n.getContentDescription(), key))) return n;
        for (int k = 0; k < n.getChildCount(); k++) {
            AccessibilityNodeInfo hit = node(n.getChild(k), pkg, key);
            if (hit != null) return hit;
        }
        return null;
    }
    private AccessibilityNodeInfo root() { return getUiAutomation().getRootInActiveWindow(); }
    private boolean click(AccessibilityNodeInfo n, String pkg) {
        while (n != null && same(n.getPackageName(), pkg)) {
            if (n.isEnabled() && n.isClickable()) return n.performAction(AccessibilityNodeInfo.ACTION_CLICK);
            n = n.getParent();
        }
        return false;
    }
    private void choose(String pkg, String key, String context, String code) {
        long limit = now() + 6500;
        while (now() < limit) {
            pulse();
            AccessibilityNodeInfo r = root();
            if ((context == null || node(r, pkg, context) != null) && click(node(r, pkg, key), pkg)) {
                if (!ownCall) SystemClock.sleep(450);
                return;
            }
            SystemClock.sleep(120);
        }
        require(false, code);
    }
    private int visibleLabels(AccessibilityNodeInfo n, String key) {
        if (n == null || !same(n.getPackageName(), SYS)) return 0;
        int count = n.isVisibleToUser() && (same(n.getText(), key)
                || same(n.getContentDescription(), key)) ? 1 : 0;
        for (int i = 0; i < n.getChildCount(); ++i) count += visibleLabels(n.getChild(i), key);
        return count;
    }
    private void collectCards(AccessibilityNodeInfo n, CardProbe.Selection<AccessibilityNodeInfo> selection) {
        if (n == null || !same(n.getPackageName(), SYS)) return;
        if (n.isVisibleToUser() && (same(n.getText(), cardLabel) || same(n.getContentDescription(), cardLabel))) {
            AccessibilityNodeInfo tile = n;
            while (tile != null && same(tile.getPackageName(), SYS) && !tile.isClickable()) tile = tile.getParent();
            if (tile == null || !same(tile.getPackageName(), SYS) || !tile.isEnabled()
                    || !tile.isVisibleToUser() || tile.getWindowId() != n.getWindowId()) tile = null;
            selection.add(tile);
        }
        for (int i = 0; i < n.getChildCount(); ++i) collectCards(n.getChild(i), selection);
    }
    private void singleApplication() {
        // Never choose a sharing mode. Only the single-app system prompt is admissible.
        boolean started = false;
        AccessibilityNodeInfo prior = null;
        long end = now() + (pickCards ? 12000 : 85000);
        if (!pickCards) note("WAIT_SINGLE_APP");
        while (now() < end) {
            pulse();
            AccessibilityNodeInfo r = root();
            require(PhoneScreenService.active() == null, "UNEXPECTED_GRANT");
            require(node(r, SYS, "Entire screen") == null && node(r, SYS, "Entire device") == null,
                    "SINGLE_APP_REQUIRED");
            if (node(r, SYS, "Share or record an app") != null) {
                CardProbe.Selection<AccessibilityNodeInfo> selection = new CardProbe.Selection<>();
                collectCards(r, selection);
                require(!selection.ambiguous, "AMBIGUOUS_CARDS");
                if (selection.ready(prior)) {
                    require(selection.tile.performAction(AccessibilityNodeInfo.ACTION_CLICK), "CARD_PICK_FAILED");
                    return;
                }
                prior = selection.tile;
            } else {
                prior = null;
                if (pickCards && !started && visibleLabels(r, "A single app") == 1
                    && visibleLabels(r, "Start") == 1) {
                    started = click(node(r, SYS, "Start"), SYS);
                }
            }
            SystemClock.sleep(150);
        }
        require(false, "NO_SINGLE_APP_CARDS");
    }
    private boolean isPage() { return node(root(), CARDS, "TestPage" + page) != null; }
    private void waitPage(int limitMs) {
        long limit = now() + limitMs;
        do {
            pulse();
            screen = PhoneScreenService.active();
            if (screen != null && screen.contentVisible() && isPage()) return;
            SystemClock.sleep(70);
        } while (now() < limit);
        require(false, "CARD_NOT_VISIBLE");
    }
    private void guard() {
        pulse();
        require(screen != null && screen == PhoneScreenService.active() && screen.contentVisible(), "SHARE_LOST");
        require(VoiceSessionService.isRunning() && !VoiceSessionService.isMuted()
                && !VoiceSessionService.isPaused(), "VOICE_STOPPED");
        require(isPage(), "CARD_LOST");
    }
    private void readyForUi() {
        long until = now() + 8000;
        while (now() < until) {
            pulse();
            if (activity != null && activity.hasWindowFocus()) return;
            SystemClock.sleep(80);
        }
        require(false, "APP_NOT_FOCUSED");
    }
    private void preflight() {
        runOnMainSync(() -> {
            session = CompanionSession.get(app);
            if (!session.signedIn() || session.calling() || session.waitingForReply()
                    || session.target == null || session.needsConsent() || session.switching) {
                failure = "NOT_READY"; return;
            }
            DragonVoice.Profile voice = DragonVoice.forRole(app, session.target.role);
            if (voice == null || !voice.clone3 || !PersonalVoice.isPersonal(voice.voice)
                    || !PersonalVoice.paired(app, session.target.scope)) failure = "PERSONAL_REQUIRED";
        });
        require(failure == null, failure);
    }
    private void openShare() throws Exception {
        note("OPEN_APP");
        readyForUi();
        SystemClock.sleep(1400);
        preflight();
        choose(APP, "更多", "开始语音", "NO_MORE");
        choose(APP, "看手机屏幕", "陪伴工具", "NO_SHARE_OPTION");
        ownProjection = true;
        choose(APP, "选择共享范围", "让伙伴看手机屏幕？", "NO_SHARE_DIALOG");
        singleApplication();
        waitPage(6500);
        note("SHARED page=" + page);
    }
    private void call() throws Exception {
        // Android requires a foreground Activity for microphone admission.
        note("OPEN_APP");
        readyForUi();
        SystemClock.sleep(450);
        preflight();
        require(PhoneScreenService.active() == screen, "SHARE_LOST");
        runOnMainSync(() -> {
            // CompanionSession suppresses prior history and Mac tools on a stale
            // session. Keep this test-only in-memory guard until hang-up.
            previousStale = session.stale;
            session.stale = true;
            suppressHistory = true;
            VoiceSessionService.addListener(this);
        });
        ownCall = true;
        deadline = now() + 13000;
        choose(APP, "开始语音", null, "NO_MIC_BUTTON");
        long end = now() + 3200;
        while (!VoiceSessionService.isRunning() && now() < end) { pulse(); SystemClock.sleep(30); }
        require(VoiceSessionService.isRunning(), "START_FAILED");
        runOnMainSync(() -> {
            // Wait for onStartCommand to finish populating session state on the main thread.
            try {
                VoiceSessionService started = (VoiceSessionService) field(VoiceSessionService.class, null, "instance");
                if (started == null || field(VoiceSessionService.class, started, "host") != null
                        || ((org.json.JSONArray) field(VoiceSessionService.class, started, "history")).length() != 0) {
                    failure = "UNEXPECTED_CONTEXT"; return;
                }
            } catch (Exception e) {
                failure = "UNVERIFIED_CONTEXT"; return;
            }
            if (activity == null || !activity.hasWindowFocus()) { failure = "FOCUS_LOST"; return; }
            activity.startActivity(new Intent().setClassName(CARDS, CARDS + ".Cards")
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_NO_ANIMATION));
        });
        require(failure == null, failure);
        note("ISOLATED");
        long returnLimit = now() + 2000;
        while (!isPage() && now() < returnLimit) { pulse(); SystemClock.sleep(50); }
        require(isPage(), "CARD_NOT_VISIBLE");
        // On Redmi visibility can lag until the first sampling tick. Require the
        // exact foreground card throughout, including while the route opens.
        long visibilityLimit = now() + 8200;
        while (!screen.contentVisible() && now() < visibilityLimit) {
            pulse();
            require(VoiceSessionService.isRunning() && PhoneScreenService.active() == screen, "ADMISSION_LOST");
            require(isPage(), "CARD_LOST");
            SystemClock.sleep(80);
        }
        for (;;) {
            guard();
            VoiceSessionService svc = (VoiceSessionService) field(VoiceSessionService.class, null, "instance");
            require(svc != null, "SERVICE_LOST");
            if ((Boolean)field(PhoneScreenService.class, screen, "sampling")) {
                VoiceAudio<?, ?> audio = (VoiceAudio<?, ?>) field(VoiceSessionService.class, svc, "audio");
                Object owner = audio.recorder().get();
                mic = (AudioRecord) field(owner.getClass(), owner, "input");
                output = (AudioTrack) audio.player().get();
                require((Boolean)field(VoiceSessionService.class, svc, "personalRouteActive"), "WRONG_ROUTE");
                if (mic != null && output != null && mic.getRoutedDevice() != null && !busy) break;
            }
            SystemClock.sleep(90);
        }
        hardware();
        note("READY builtin=1 recorder=1 player=1 sampling=1");
    }
    private void hardware() {
        AudioDeviceInfo route = mic.getRoutedDevice();
        require(route != null && route.getType() == AudioDeviceInfo.TYPE_BUILTIN_MIC, "NON_BUILTIN_MIC");
        require(mic.getRecordingState() == AudioRecord.RECORDSTATE_RECORDING
                && output.getState() == AudioTrack.STATE_INITIALIZED, "AUDIO_CLOSED");
    }
    private void ask(int i) throws Exception {
        if (i > 1) {
            guard();
            require(click(node(root(), CARDS, "TestPage" + page), CARDS), "PAGE_CLICK_FAILED");
            page = (page + 1) % 3;
            waitPage(1000);
        }
        turn = i;
        deadline = now() + 34000;
        // Preserve the first-question baseline. Leave more quiet time on a page
        // change so the previous response is less likely to trigger another turn.
        long settle = now() + (i == 1 ? 600 : 1400);
        while (now() < settle) {
            guard();
            hardware();
            SystemClock.sleep(Math.max(0, Math.min(100, settle - now())));
        }
        guard();
        hardware();
        long head = Integer.toUnsignedLong(output.getPlaybackHeadPosition());
        correctQuestion = correctAnswer = false;
        answered = 0;
        int wav = CardProbe.wav(i);
        playingPrompt = wav;
        note("PLAY page=" + page + " wav=" + wav);
        long stable = now(), last = head;
        boolean moved = false;
        while (true) {
            guard();
            hardware();
            long p = Integer.toUnsignedLong(output.getPlaybackHeadPosition());
            if (p != last) {
                if (correctQuestion && p > 0 && p > last && output.getPlayState() == AudioTrack.PLAYSTATE_PLAYING)
                    moved = true;
                stable = now();
                last = p;
            }
            if (correctQuestion && correctAnswer && moved && !busy && now() - Math.max(stable, answered) > 700) break;
            SystemClock.sleep(100);
        }
        playingPrompt = 0;
        note("MATCH page=" + page + " number=" + NUMBERS[page] + " color=1 shape=1 head=1 recorder=1");
    }
    @Override public void onVoiceState(String state, boolean active, boolean muted, boolean paused,
            String status, String user, String ai, float rms) {
        busy = "speaking".equals(state) || "thinking".equals(state);
    }
    @Override public void onCallEnded(String key, String reason) { disconnected = true; }
    private static boolean has(String text, String pattern) {
        return java.util.regex.Pattern.compile(pattern).matcher(text).find();
    }
    static boolean question(String s) {
        return has(s, "屏|手机|手機|画面|畫面") && has(s, "形|颜|顏|色|数|數|号|號");
    }
    static boolean answer(String text, int page) {
        String s = text.replace("五百八十三","583").replace("九百二十六","926")
                .replace("七百四十一","741").replace("三角", "△");
        if (has(s, "看不到|不确定|不確定|不是|无法|無法|未能|没有|沒有|并非|並非|看不清")) return false;
        for (int k = 0; k < 3; k++) {
            if (has(s,COLORS[k]) != (k == page) || has(s,k == 1 ? "△" : SHAPES[k]) != (k == page)) return false;
        }
        for (int k = 0; k < 10; k++) s = s.replace("零一二三四五六七八九".charAt(k), (char)('0' + k));
        s = s.replace('两','2').replaceAll("(?<=\\d)[，、 ,。\\s]+(?=\\d)", "");
        java.util.regex.Matcher n = java.util.regex.Pattern.compile("\\d{3,}").matcher(s);
        boolean seen = false;
        while (n.find()) { if (!NUMBERS[page].equals(n.group())) return false; seen = true; }
        return seen;
    }
    @Override public void onSubtitle(String key, String item, boolean user, boolean complete, String text) {
        if (!complete || closed.get() || !VoiceSessionService.currentTarget().equals(key)) return;
        if (user) {
            int prompt = playingPrompt;
            correctQuestion = turn != 0 && prompt != 0 && question(text);
            unexpected |= !correctQuestion;
            String flags = CardProbe.promptFlags(prompt, text);
            if (!flags.isEmpty()) note(flags);
            note("QUESTION match=" + (correctQuestion ? 1 : 0));
        } else if (correctQuestion) {
            if (answer(text, page)) { correctAnswer = true; answered = now(); note("ANSWER match=1"); }
            else note("ANSWER match=0");
        }
    }
    @Override public void onStart() {
        app = getTargetContext();
        main = new Handler(Looper.getMainLooper());
        deadline = (heartbeat = now()) + (pickCards ? 45000 : 115000);
        new Thread(this::watchdog, "MicCheck-stop").start();
        boolean success = false;
        try {
            android.content.pm.PackageInfo installed = app.getPackageManager().getPackageInfo(APP, 0);
            require(APP.equals(app.getPackageName()) && installed.versionCode == 102
                            && "0.2.295".equals(installed.versionName),
                    "WRONG_BUILD");
            require(page >= 0 && page < 3 && count >= 1 && count <= CardProbe.MAX_TURNS, "BAD_OPTIONS");
            cardLabel = String.valueOf(getContext().getApplicationInfo().nonLocalizedLabel);
            require(CARDS.equals(getContext().getPackageName()) && cardLabel.matches("Baifan Cards 102-[a-f0-9]{8}"),
                    "BAD_CARD_IDENTITY");
            require(!VoiceSessionService.isRunning() && PhoneScreenService.active() == null, "IN_USE");
            require(app.checkSelfPermission(android.Manifest.permission.RECORD_AUDIO)
                    == PackageManager.PERMISSION_GRANTED, "NO_PERMISSION");
            note("PID id=" + android.os.Process.myPid());
            openShare();
            call();
            for (int i = 1; i <= count; i++) ask(i);
            success = true;
        } catch (Throwable t) {
            if (failure == null) failure = "INTERNAL";
        } finally {
            runOnMainSync(this::cleanup);
            done = true;
            if (!success) note("ERROR " + failure);
            boolean stopped = !VoiceSessionService.isRunning() && PhoneScreenService.active() == null;
            note("STOPPED ok=" + (stopped ? 1 : 0));
            finish(success && stopped ? Activity.RESULT_OK : Activity.RESULT_CANCELED, new Bundle());
        }
    }
}
