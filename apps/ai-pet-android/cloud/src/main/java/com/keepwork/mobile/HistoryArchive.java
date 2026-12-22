package com.keepwork.mobile;

import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;
import android.database.sqlite.SQLiteOpenHelper;
import org.json.JSONArray;
import org.json.JSONObject;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.function.BooleanSupplier;

import static com.keepwork.mobile.ConversationTimeline.Line;
import static com.keepwork.mobile.ConversationTimeline.digest;

/** Complete, app-private history. Text is encrypted even in the SQLite journal.
 * One ordered writer, separate readers. No plaintext full-text index. */
final class HistoryArchive extends SQLiteOpenHelper {
    static final int PAGE_SIZE = 40;
    static final class Page {
        final List<Line> lines;
        final long older;
        final boolean failed;
        Page(List<Line> lines, long older, boolean failed) {
            this.lines = lines;
            this.older = older;
            this.failed = failed;
        }
    }

    static final class Setting {
        final String key, label, status;
        final boolean enabled;
        Setting(String key, String label, String status, boolean enabled) {
            this.key = key;
            this.label = label;
            this.status = status;
            this.enabled = enabled;
        }
    }

    HistoryArchive(Context context) {
        super(context, "companion-history.db", null, 1);
        setWriteAheadLoggingEnabled(true);
    }

    @Override public void onCreate(SQLiteDatabase db) {
        db.execSQL("CREATE TABLE messages (seq INTEGER PRIMARY KEY AUTOINCREMENT, " +
                "owner TEXT NOT NULL, item TEXT NOT NULL, body TEXT NOT NULL, " +
                "speaker INTEGER NOT NULL, stamp INTEGER NOT NULL, role TEXT NOT NULL, " +
                "conversation TEXT NOT NULL, call_id TEXT NOT NULL, pending TEXT, UNIQUE(owner,item))");
        db.execSQL("CREATE INDEX history_page ON messages(owner,seq)");
        db.execSQL("CREATE INDEX history_outbox ON messages(pending,seq) WHERE pending IS NOT NULL");
    }

    @Override public void onUpgrade(SQLiteDatabase db, int oldVersion, int newVersion) {
        throw new IllegalStateException("Unknown history schema");
    }

    // Import the encrypted preview from earlier releases locally only, never as a new call.
    void importPreview(CompanionSession.Target owner, List<Line> preview) {
        if (preview.isEmpty()) return;
        SQLiteDatabase db = getWritableDatabase();
        db.beginTransactionNonExclusive();
        try {
            for (Line line : preview) {
                if (!line.complete) continue;
                try (Cursor rows = db.rawQuery("SELECT 1 FROM messages WHERE owner=? AND item=?",
                        new String[]{owner.key, digest(line.key)})) {
                    if (rows.moveToFirst()) continue;
                }
                append(owner, line.key, line.user, line.text, "", 0, null);
            }
            db.setTransactionSuccessful();
        } finally { db.endTransaction(); }
    }

    void append(CompanionSession.Target owner, String key, boolean user, String text,
                String call, long timestamp, String pending) {
        String sealed = RelayStore.TokenCipher.encrypt("history:" + text);
        if (!sealed.startsWith("enc:v1:")) throw new IllegalStateException("History encryption unavailable");
        ContentValues values = new ContentValues();
        values.put("owner", owner.key);
        values.put("item", digest(key));
        values.put("speaker", user ? 1 : 0);
        values.put("stamp", timestamp);
        values.put("role", owner.role);
        // The first desktop dispatch changes owner. Keep the original wire
        // conversation for every subsequent row, including the rest of this call.
        SQLiteDatabase db = getWritableDatabase();
        try (Cursor first = db.rawQuery("SELECT conversation FROM messages WHERE owner=? ORDER BY seq LIMIT 1",
                new String[]{owner.key})) {
            values.put("conversation", first.moveToFirst() ? first.getString(0) : digest("conversation", owner.key));
        }
        values.put("call_id", call.isEmpty() ? "" : digest("voice", call));
        values.put("body", sealed);
        if (!call.isEmpty() && pending != null) values.put("pending", pending);
        // A replay of a final subtitle must neither change its sequence nor requeue it.
        db.insertWithOnConflict("messages", null, values, SQLiteDatabase.CONFLICT_IGNORE);
    }

    private static String open(String sealed) {
        String value = RelayStore.TokenCipher.decrypt(sealed);
        if (!value.startsWith("history:")) throw new IllegalStateException("History decryption unavailable");
        return value.substring("history:".length());
    }

    void clear(String owner) {
        getWritableDatabase().delete("messages", "owner=?", new String[]{owner});
    }

    void bind(String from, String to) {
        // Keep original call IDs and wire data stable across the first desktop dispatch.
        getWritableDatabase().execSQL("UPDATE messages SET owner=? WHERE owner=?", new String[]{to, from});
    }

    Page page(String owner, String query, long before, BooleanSupplier current) {
        List<Line> lines = new ArrayList<>(PAGE_SIZE);
        String needle = query.trim().toLowerCase(Locale.ROOT);
        long cursor = before > 0 ? before : Long.MAX_VALUE;
        long oldest = 0;
        boolean more = false;
        // Bound each cursor lifetime during a deep search. A newer query can cancel it.
        while (current.getAsBoolean()) {
            int seen = 0;
            try (Cursor rows = getReadableDatabase().rawQuery(
                    "SELECT seq,item,speaker,body FROM messages WHERE owner=? AND seq<? ORDER BY seq DESC LIMIT 128",
                    new String[]{owner, Long.toString(cursor)})) {
                while (rows.moveToNext() && current.getAsBoolean()) {
                    seen++;
                    cursor = rows.getLong(0);
                    String text = open(rows.getString(3));
                    if (!needle.isEmpty() && !text.toLowerCase(Locale.ROOT).contains(needle)) continue;
                    if (lines.size() == PAGE_SIZE) { more = true; break; }
                    oldest = cursor;
                    lines.add(new Line(rows.getString(1), rows.getInt(2) != 0, text, true));
                }
            }
            if (more || seen < 128) break;
        }
        Collections.reverse(lines);
        return new Page(lines, more ? oldest : 0, false);
    }

    static final class Batch {
        final JSONArray messages = new JSONArray();
        long last;
    }

    Batch pending(String grant, Set<String> blocked) throws Exception {
        Batch batch = new Batch();
        int bytes = 0;
        List<String> args = new ArrayList<>();
        args.add(grant);
        StringBuilder where = new StringBuilder("WHERE pending=?");
        for (String owner : blocked) {
            where.append(" AND owner<>?");
            args.add(owner);
        }
        try (Cursor rows = getReadableDatabase().rawQuery(
                "SELECT seq,conversation,call_id,stamp,role,speaker,body FROM messages " +
                        where + " ORDER BY seq LIMIT 32", args.toArray(new String[0]))) {
            while (rows.moveToNext()) {
                long seq = rows.getLong(0);
                String conversation = rows.getString(1), call = rows.getString(2);
                String identity = conversation + ":" + call + ":" + seq;
                JSONObject message = new JSONObject()
                        .put("id", RelayClient.sha256Hex(identity.getBytes(StandardCharsets.UTF_8)))
                        .put("conversationId", conversation).put("callId", call)
                        .put("seq", seq).put("timeMs", rows.getLong(3)).put("role", rows.getString(4))
                        .put("speaker", rows.getInt(5) == 1 ? "user" : "assistant")
                        .put("text", open(rows.getString(6)));
                bytes += message.toString().getBytes(StandardCharsets.UTF_8).length + 1;
                if (bytes > 500 * 1024 && batch.last != 0) break;
                batch.messages.put(message);
                batch.last = seq;
            }
        }
        return batch;
    }

    void retire(String grant, long through) {
        getWritableDatabase().execSQL("UPDATE messages SET pending=NULL WHERE pending=? AND seq<=?",
                new Object[]{grant, through});
    }
}
