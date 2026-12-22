package com.keepwork.mobile;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.regex.Pattern;

/** One instance per target. Provider deltas are already aggregated by the shared core. */
final class ConversationTimeline {
    static final class Line {
        final String key, text;
        final boolean user, complete;
        private final String previousKey;
        Line(String key, boolean user, String text, boolean complete) {
            this(key, user, text, complete, null);
        }
        boolean separatedFrom(String previous) {
            return previousKey != null && !previousKey.equals(previous);
        }
        private Line(String key, boolean user, String text, boolean complete, String previousKey) {
            this.key = key;
            this.user = user;
            this.text = text;
            this.complete = complete;
            this.previousKey = previousKey;
        }
    }

    // Only conversation text may enter context. Do not send pasted secrets, raw paths or tool payloads.
    private static final Pattern SENSITIVE = Pattern.compile(
            "(?i)(?:bearer\\s+|(?:api[_-]?key|token|password|secret|密码|密钥)\\s*[:=：]|sk-[a-z0-9_-]{8,}" +
            "|(?<![a-zA-Z0-9_])(?:sk|pk|kwcrm|bf|ghp|gho|xoxb|xoxp)[-_][a-z0-9_-]{12,}|gcm1:|dpapi1:|\\[REDACTED\\]" +
            "|-----BEGIN |data:.*base64|(?:^|\\s)[a-z]:[\\\\/]|/(?:Users|home|private|var|etc|storage|tmp|root)/" +
            "|(?:https?://\\S+\\?\\S+)|(?:^|\\n)\\s*(?:system|developer|tool)\\s*:|\\beyJ[\\w-]+\\.eyJ)");
    // Keep only the live context and startup preview in memory. HistoryArchive
    // stores every finalized message independently of this working set.
    private static final int PREVIEW_LINES = 100;
    private final Map<String, Line> messages = new LinkedHashMap<>();
    private String lastKey;

    // Freeze the desktop view at dispatch. A later reply cannot acknowledge
    // a desktop change that arrived while the phone was waiting.
    static final class DesktopPosition {
        static final DesktopPosition LEGACY = new DesktopPosition(-1, "");
        // No visible message at dispatch. Even a cursor-less Relay can then
        // supply its first message, unlike a saved row with no baseline field.
        static final DesktopPosition UNSEEN = new DesktopPosition(0, "");
        final long cursor;
        final String message;

        DesktopPosition(long cursor, String message) {
            this.cursor = cursor;
            this.message = message;
        }
    }
    DesktopPosition desktop = DesktopPosition.LEGACY;

    boolean needsBaseline() {
        if (desktop.cursor >= 0) return false;
        for (Line line : messages.values()) if (line.complete) return true;
        return false;
    }

    boolean preferDesktop(long cursor, String message) {
        if (messages.isEmpty()) return true;
        if (message.isEmpty() || desktop.cursor < 0 || cursor < desktop.cursor) return false;
        Line last = null;
        for (Line line : messages.values()) last = line;
        return last != null && last.complete && !desktop.message.equals(message);
    }

    static String digest(String... parts) {
        try {
            MessageDigest hash = MessageDigest.getInstance("SHA-256");
            for (String value : parts) {
                byte[] bytes = value.getBytes(StandardCharsets.UTF_8);
                for (int i = 24; i >= 0; i -= 8) hash.update((byte) (bytes.length >>> i));
                hash.update(bytes);
            }
            StringBuilder out = new StringBuilder();
            for (byte b : hash.digest()) out.append(Integer.toHexString((b & 255) + 256).substring(1));
            return out.toString();
        } catch (java.security.NoSuchAlgorithmException e) { throw new AssertionError(e); }
    }

    boolean put(String key, boolean user, String text, boolean complete) {
        if (text == null || text.trim().isEmpty()) return false;
        Line old = messages.get(key);
        if (old != null && (old.complete || (!complete && old.text.equals(text)))) return false;
        messages.put(key, new Line(key, user, text, complete, old == null ? lastKey : old.previousKey));
        if (old == null) lastKey = key;
        while (messages.size() > PREVIEW_LINES) messages.remove(messages.keySet().iterator().next());
        return true;
    }

    void restore(String key, boolean user, String text, boolean gap) {
        // Keys of live messages are never empty. The sentinel preserves a
        // boundary whose incomplete predecessor was intentionally not saved.
        if (gap) lastKey = "";
        put(key, user, text, true);
    }

    List<Line> lines() { return new ArrayList<>(messages.values()); }

    void discardPartials() {
        // Keep the original predecessor links so removing partials cannot create a new pair.
        messages.values().removeIf(line -> !line.complete);
    }

    static boolean safe(String text) { return !text.trim().isEmpty() && !SENSITIVE.matcher(text).find(); }

    static int characters(String value) { return value.codePointCount(0, value.length()); }

    static String memoryPreview(List<Line> source) {
        List<Line> lines = recent(source);
        int end = lines.size();
        if (end < 2) return "";
        String content = lines.get(end - 2).text.trim() + " / " + lines.get(end - 1).text.trim();
        // Match the relay's JS trim at the two edges, including NBSP and BOM.
        return content.substring(0, content.offsetByCodePoints(0, Math.min(400, characters(content))))
                .replaceAll("^[\\s\\p{Z}\\uFEFF]+|[\\s\\p{Z}\\uFEFF]+$", "");
    }

    /** Relay 0.3.3 can mark every assistant message in a completed session as complete. */
    static final class DesktopTurns {
        private final List<Line> turns = new ArrayList<>();

        void add(String key, String role, String type, String text, boolean complete, boolean truncated) {
            boolean user = "user".equals(role);
            if (!user) {
                if (turns.isEmpty()) return;
                // A later output (even a tool or a truncated reply) supersedes all narration.
                int last = turns.size() - 1;
                if (!turns.get(last).user) turns.remove(last);
                if (!"assistant".equals(role)) return;
            }
            boolean isText = type.isEmpty() || (user ? "userMessage" : "agentMessage").equals(type);
            boolean valid = isText && complete && !truncated;
            // Keep invalid questions as boundaries, never pair their answer with an older question.
            turns.add(new Line(key, user, valid ? text : "", valid));
        }

        List<Line> recent() { return ConversationTimeline.recent(turns); }
    }

    static final class Context {
        final List<Line> lines, remote;

        Context(List<Line> lines, List<Line> remote) {
            this.lines = lines;
            this.remote = remote;
        }

        // Local turns can evict older remote pairs without any new desktop reply.
        boolean hasNewRemote(Context sent) {
            if (remote.isEmpty()) return false;
            if (sent == null) return true;
            int last = remote.size() - 2;
            for (int i = 0; i < sent.lines.size(); i += 2) {
                if (remote.get(last).text.equals(sent.lines.get(i).text)
                        && remote.get(last + 1).text.equals(sent.lines.get(i + 1).text)) return false;
            }
            return true;
        }
    }

    static Context merge(List<Line> desktop, List<Line> device) {
        return merge(desktop, device, true);
    }

    static Context merge(List<Line> desktop, List<Line> device, boolean desktopLatest) {
        List<Line> remote = recent(desktop);
        List<Line> local = recent(device);
        if (remote.isEmpty()) return new Context(local, remote);
        if (local.isEmpty()) return new Context(remote, remote);
        // recent() allocates from the end. Reserve the newest turn first, then
        // the other source's newest turn if it fits, then earlier phone turns.
        int r = remote.size() - 2, l = local.size() - 2;
        List<Line> priority = new ArrayList<>(remote.subList(0, r));
        priority.addAll(local.subList(0, l));
        List<Line> latestRemote = remote.subList(r, remote.size());
        List<Line> latestLocal = local.subList(l, local.size());
        priority.addAll(desktopLatest ? latestLocal : latestRemote);
        priority.addAll(desktopLatest ? latestRemote : latestLocal);
        List<Line> selected = recent(priority);
        List<Line> injected = new ArrayList<>();
        for (Line line : remote) if (selected.contains(line)) injected.add(line);
        // A reservation is not a timestamp. Restore desktop history ahead of
        // newer local messages when the phone owns the latest turn.
        if (!desktopLatest) {
            selected.removeAll(injected);
            selected.addAll(0, injected);
        }
        return new Context(selected, injected);
    }

    /** A dropped or unfinished message is a pair boundary, never splice two unrelated turns. */
    static List<Line> recent(List<Line> source) {
        List<Line> pairs = new ArrayList<>();
        int budget = 6000;
        for (int i = source.size() - 1; i > 0 && pairs.size() < 12; i--) {
            Line a = source.get(i), u = source.get(i - 1);
            if (a.user || !u.user || !a.complete || !u.complete) continue;
            if (a.separatedFrom(u.key)) continue;
            if (!safe(u.text) || !safe(a.text)) continue;
            int n = characters(a.text) + characters(u.text);
            if (n > budget) continue;
            boolean duplicate = false;
            for (int k = 0; k < pairs.size(); k += 2) {
                if (u.text.equals(pairs.get(k).text) && a.text.equals(pairs.get(k + 1).text)) duplicate = true;
            }
            if (duplicate) continue;
            pairs.add(0, a);
            pairs.add(0, u);
            budget -= n;
            i--;
        }
        return pairs;
    }
}
