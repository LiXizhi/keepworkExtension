package com.keepwork.mobile;

import android.app.Activity;
import android.database.DatabaseUtils;
import android.database.sqlite.SQLiteDatabase;
import android.os.Bundle;
import android.util.Log;
import java.io.File;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.security.KeyStore;
import java.security.cert.CertificateFactory;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.UUID;
import java.util.concurrent.Callable;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;

/** Synthetic final captions only. Never starts a voice service, microphone or projection. */
public final class ArchiveLab extends Activity {
    private static final String TAG = "BaifanArchive";
    private static final String DEVICE = "00000000-0000-4000-8000-000000001360";
    private static final String TOKEN = "SyntheticOfflineOnlyArchivePair";
    private CompanionSession s;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        if (!Lab.isolated(this) || state != null) { finish(); return; }
        String stage = getIntent().getStringExtra("stage");
        new Thread(() -> {
            try {
                if ("seed".equals(stage)) {
                    new RelayStore(this).saveKeepworkToken(Lab.DEMO);
                    getSharedPreferences("working-pet", 0).edit().putBoolean("v5-enabled", true)
                            .putString("role", "gpt").commit();
                }
                s = ui(() -> CompanionSession.get(this));
                runStage(stage);
                check(s.prefs.edit().commit()); // Flush the encrypted preview before force-stop.
                Log.i(TAG, "PASS " + stage);
            } catch (Throwable e) {
                while (e.getCause() != null) e = e.getCause();
                // The line and class identify the assertion without leaking message or pairing data.
                StackTraceElement[] trace = e.getStackTrace();
                int line = trace.length > 1 && trace[0].getMethodName().equals("check") ? 1 : 0;
                Log.e(TAG, "FAIL " + e.getClass().getSimpleName() + " at "
                        + (trace.length == 0 ? stage : trace[line]));
            } finally {
                runOnUiThread(this::finish);
            }
        }).start();
    }

    private static void check(boolean ok) { if (!ok) throw new AssertionError(); }
    private <T> T ui(Callable<T> action) throws Exception {
        FutureTask<T> task = new FutureTask<>(action);
        runOnUiThread(task);
        return task.get(15, TimeUnit.SECONDS);
    }
    private HistoryArchive.Page page(String query, long before) throws Exception {
        CompletableFuture<HistoryArchive.Page> done = new CompletableFuture<>();
        ui(() -> { s.historyPage(query, before, done::complete); return null; });
        HistoryArchive.Page result = done.get(20, TimeUnit.SECONDS);
        check(!result.failed);
        return result;
    }

    private static String line(String prefix, int i) {
        return String.format(Locale.ROOT, "%s%03d 档案测试", prefix, i);
    }

    private void captions(String prefix, int count) throws Exception {
        String key = ui(() -> {
            check(s.signedIn() && !s.calling() && !s.switching);
            s.voiceKey = s.target.key + "." + UUID.randomUUID();
            return s.voiceKey;
        });
        for (int i = "riceqa".equals(prefix) ? 1 : 0; i < count; i++) {
            int index = i;
            ui(() -> {
                String id = "item" + index;
                boolean user = index % 2 == 0;
                if (index == count / 2) {
                    s.onSubtitle(key, "temp", true, false, "riceqaPartial");
                    s.discardInterruptedTurn(key);
                    s.onSubtitle(key, "blank", true, true, "  ");
                    s.onSubtitle("stale", "late", false, true, "riceqaStale");
                }
                s.onSubtitle(key, id, user, false, "riceqaDraft");
                s.onSubtitle(key, id, user, true, line(prefix, index));
                s.onSubtitle(key, id, user, true, "riceqaDuplicate");
                return null;
            });
        }
        ui(() -> { s.onCallEnded(key, ""); check(!s.calling()); return null; });
    }

    private void verifyRows(String prefix, int count) throws Exception {
        List<ConversationTimeline.Line> rows = new ArrayList<>();
        HashSet<Long> cursors = new HashSet<>();
        long cursor = 0;
        do {
            check(cursors.add(cursor) && cursors.size() <= count + 1);
            HistoryArchive.Page part = page("", cursor);
            rows.addAll(0, part.lines);
            cursor = part.older;
        } while (cursor != 0);
        check(rows.size() == count);
        if (count > 100) check(cursors.size() > 1);
        HashSet<String> keys = new HashSet<>();
        for (int i = 0; i < rows.size(); i++) {
            ConversationTimeline.Line row = rows.get(i);
            check(keys.add(row.key) && row.complete && row.user == (i % 2 == 0));
            check(row.text.equals(line(prefix, i)));
        }
        HistoryArchive.Page first = page(prefix + "000", 0);
        check(first.older == 0 && first.lines.size() == Math.min(1, count));
        if (count > 0) check(first.lines.get(0).text.equals(line(prefix, 0)));
        Log.i(TAG, "ROWS " + count + " pages=" + cursors.size());
    }

    private long count(String condition) {
        try (SQLiteDatabase db = SQLiteDatabase.openDatabase(getDatabasePath("companion-history.db")
                .getPath(), null, SQLiteDatabase.OPEN_READONLY)) {
            return DatabaseUtils.longForQuery(db, "SELECT COUNT(*) FROM messages WHERE " + condition, null);
        }
    }

    private boolean clearCurrent() throws Exception {
        CompletableFuture<Boolean> cleared = new CompletableFuture<>();
        check(ui(() -> s.clearHistory(s.selectionEpoch(), s.target.key, s.history(), cleared::complete)));
        return cleared.get(10, TimeUnit.SECONDS);
    }

    private void verifyFirstDispatch() throws Exception {
        CompanionSession.Target draft = new CompanionSession.Target(null, "lab", "gpt", "codex",
                "default", "test", "", "draft", "");
        CompanionSession.Target bound = new CompanionSession.Target(null, "lab", "gpt", "codex",
                "default", "test", "session", "bound", "");
        try (HistoryArchive db = new HistoryArchive(this)) {
            db.append(draft, "a", true, "riceqaFirst", "call", 10, "lab");
            String id = db.pending("lab", java.util.Collections.emptySet()).messages.getJSONObject(0).getString("id");
            db.bind(draft.key, bound.key);
            db.append(bound, "b", false, "riceqaSecond", "call", 20, "lab");
            org.json.JSONArray rows = db.pending("lab", java.util.Collections.emptySet()).messages;
            check(rows.length() == 2 && rows.getJSONObject(0).getString("id").equals(id));
            for (String k : new String[]{"callId", "conversationId"})
                check(rows.getJSONObject(0).getString(k).equals(rows.getJSONObject(1).getString(k)));
            check(db.pending("lab", java.util.Collections.singleton(bound.key)).messages.length() == 0);
            db.clear(bound.key);
        }
        Log.i(TAG, "PASS stable archive identity across first dispatch");
    }

    private void inspect(File dir) throws Exception {
        File[] files = dir.listFiles();
        check(files != null);
        for (File file : files) {
            if (file.isDirectory()) continue;
            byte[] bytes = Files.readAllBytes(file.toPath());
            String raw = new String(bytes, StandardCharsets.ISO_8859_1);
            check(!raw.contains("riceqa") && !new String(bytes, StandardCharsets.UTF_16LE).contains("riceqa"));
        }
    }

    private void runStage(String stage) throws Exception {
        switch (stage) {
            case "seed":
                // A real encrypted legacy row must survive the 100-message preview rolling over.
                String legacy = new org.json.JSONArray().put(new org.json.JSONArray()
                        .put("legacy").put(true).put(line("riceqa", 0))).toString();
                check(s.prefs.edit().putString("history." + s.target.key,
                        RelayStore.TokenCipher.encrypt("v3:" + legacy)).commit());
                ui(() -> { s.refresh(); check(s.store.activeHost() == null); return null; });
                captions("riceqa", 132);
                verifyRows("riceqa", 132);
                verifyFirstDispatch();
                KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
                keys.load(null);
                check(keys.containsAlias("baifan_relay_token_aes_v1"));
                check(count("body LIKE 'enc:v1:%'") == 132);
                inspect(getDatabasePath("companion-history.db").getParentFile());
                inspect(new File(getApplicationInfo().dataDir, "shared_prefs"));
                Log.i(TAG, "SQLite and Keystore present, no plaintext marker in DB, WAL or preferences");
                break;
            case "clear":
                ui(() -> { s.refresh(); return null; });
                verifyRows("riceqa", 132);
                ui(() -> { s.setRole("claude"); return null; });
                verifyRows("riceqa", 0);
                captions("riceqaOther", 2);
                verifyRows("riceqaOther", 2);
                ui(() -> { s.setRole("gpt"); return null; });
                verifyRows("riceqa", 132);
                try (HistoryArchive db = new HistoryArchive(this)) {
                    db.getWritableDatabase().execSQL("CREATE TRIGGER block_delete BEFORE DELETE ON messages " +
                            "BEGIN SELECT RAISE(ABORT,'simulated disk error'); END");
                    check(!clearCurrent());
                    db.getWritableDatabase().execSQL("DROP TRIGGER block_delete");
                }
                check(ui(() -> s.archiveSetting().status.contains("暂停")));
                verifyRows("riceqa", 132);
                break;
            case "clearAgain":
                ui(() -> { s.refresh(); return null; });
                check(ui(() -> s.archiveSetting().status.contains("暂停")));
                check(clearCurrent());
                check(ui(() -> !s.archiveSetting().status.contains("暂停")));
                verifyRows("riceqa", 0);
                break;
            case "restart":
                ui(() -> { s.refresh(); return null; });
                verifyRows("riceqa", 0);
                ui(() -> { s.setRole("claude"); return null; });
                verifyRows("riceqaOther", 2);
                ui(() -> { s.setRole("gpt"); return null; });
                break;
            case "pair":
                String pin;
                try (InputStream in = getResources().openRawResource(BuildConfig.PERSONAL_CERT)) {
                    pin = RelayClient.sha256Hex(CertificateFactory.getInstance("X.509")
                            .generateCertificate(in).getEncoded());
                }
                check(s.store.activeHost() == null);
                s.store.saveHostWithPin("", "Archive Lab", "https://127.0.0.1:19762", TOKEN, pin, DEVICE, "");
                check(getSharedPreferences("mobile-relay", 0).edit().commit());
                break;
            case "before":
                // Keep the active chat local. A paired Mac need not have a desktop session open.
                check(ui(() -> s.target.host == null));
                check(ui(() -> !s.archiveSetting().key.isEmpty() && !s.archiveSetting().enabled));
                captions("riceqaBefore", 2);
                verifyRows("riceqaBefore", 2);
                check(count("pending IS NOT NULL") == 0);
                break;
            case "enable":
            case "disable":
                boolean enable = stage.equals("enable");
                if (!enable) {
                    // Confirm delivery retired the queue before revocation can clear it.
                    for (int i = 0; i < 40 && count("pending IS NOT NULL") > 0; i++) Thread.sleep(100);
                    check(count("pending IS NOT NULL") == 0);
                    for (int i = 0; i < 40 && !ui(() -> s.archiveSetting().status.equals("已同步到电脑")); i++)
                        Thread.sleep(100);
                    check(ui(() -> s.archiveSetting().status.equals("已同步到电脑")));
                }
                ui(() -> {
                    HistoryArchive.Setting previous = s.archiveSetting();
                    check(!previous.key.isEmpty() && previous.enabled != enable);
                    check(s.setArchiveEnabled(previous.key, enable));
                    return null;
                });
                check(ui(() -> s.archiveSetting().enabled) == enable);
                captions(enable ? "riceqaSend" : "riceqaAfter", enable ? 136 : 2);
                check(!page(enable ? "riceqaSend135" : "riceqaAfter001", 0).lines.isEmpty());
                if (!enable) check(count("pending IS NOT NULL") == 0);
                break;
            case "retry":
                ui(() -> { check(s.archiveSetting().enabled); s.retryArchive(); return null; });
                break;
            default: throw new IllegalArgumentException();
        }
    }
}
