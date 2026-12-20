package com.keepwork.mobile;

import java.util.LinkedHashSet;
import java.util.List;
import com.keepwork.mobile.RelayClient.ChatMessage;
import com.keepwork.mobile.RelayClient.SessionSnapshot;

/** One observer per visible surface. All calls, including the final send check, run on main. */
final class TaskReplySpeech {
    // The floating panel and the activity may observe the same completion.
    private static final LinkedHashSet<String> announced = new LinkedHashSet<>();
    private String owner, lastId, playingId;
    private long epoch;
    private boolean automatic;

    void reset(VoiceSessionController voice) {
        owner = lastId = playingId = null;
        if (voice != null) voice.stopSpeaking();
    }

    /** Mounts and changes of workspace establish a baseline. Never read the backlog. */
    void update(CompanionSession session, VoiceSessionController voice, boolean allowAuto) {
        if (owner != null && (!owner.equals(session.target.key) || epoch != session.selectionEpoch()))
            reset(voice);
        // A completion seen while a call owns audio must not be replayed on hangup.
        SessionSnapshot snapshot = bound(session);
        ChatMessage message = completed(snapshot);
        String next = snapshot == null ? null : message == null ? "" : message.id;
        boolean changed = moved(session.target.key, session.selectionEpoch(), next);
        if (playingId != null && (!available(session) || !playingId.equals(next) || (automatic && !allowAuto)
                || voice == null || voice.state() != VoiceSessionController.State.SPEAKING)) {
            playingId = null;
            if (voice != null) voice.stopSpeaking();
        }
        if (changed && message != null && available(session) && allowAuto && voice != null && !voice.isListening())
            play(session, voice, message, true);
    }

    boolean moved(String key, long selection, String nextId) {
        // null means not loaded yet. "" means a verified empty or active snapshot,
        // including the one published before the first turn of a new session.
        boolean same = key.equals(owner) && epoch == selection;
        boolean changed = same && lastId != null && nextId != null
                && !nextId.isEmpty() && !nextId.equals(lastId);
        owner = key;
        epoch = selection;
        if (!same || lastId == null || nextId == null || !nextId.isEmpty()) lastId = nextId;
        return changed;
    }

    static boolean hasReply(CompanionSession session) {
        return reply(session) != null;
    }

    void replay(CompanionSession session, VoiceSessionController voice) {
        if (voice == null) return;
        ChatMessage message = reply(session);
        if (message == null) {
            voice.replyNotice("当前会话没有可播报的完整任务回复");
            return;
        }
        moved(session.target.key, session.selectionEpoch(), message.id);
        play(session, voice, message, false);
    }

    private void play(CompanionSession session, VoiceSessionController voice, ChatMessage message, boolean auto) {
        String key = owner;
        long selection = epoch;
        if (!claim(key, message.id, auto)) return;
        automatic = auto;
        playingId = message.id;
        voice.speakReply(message.text, session.target.role, () -> {
            ChatMessage current = reply(session);
            return current != null && message.id.equals(current.id) && message.text.equals(current.text)
                    && session.currentSelection(selection, key);
        });
    }

    static boolean claim(String key, String id, boolean auto) {
        boolean first = announced.add(ConversationTimeline.digest(key, id));
        if (announced.size() > 100) announced.remove(announced.iterator().next());
        return first || !auto;
    }

    private static ChatMessage reply(CompanionSession session) {
        return available(session) ? completed(bound(session)) : null;
    }

    private static boolean available(CompanionSession session) {
        return !session.switching && !session.stale && !session.connecting && !session.calling();
    }

    private static SessionSnapshot bound(CompanionSession session) {
        SessionSnapshot snap = session.snapshot;
        CompanionSession.Target target = session.target;
        if (!session.hasRemote() || session.switching || session.stale || !target.matches(snap)
                || !target.session.equals(snap.id) || !target.role.equals(snap.roleId)) return null;
        return snap;
    }

    private static ChatMessage completed(SessionSnapshot snap) {
        if (snap == null || snap.unavailable || !snap.pending.isEmpty()
                || !(snap.syncState.isEmpty() || "normal".equals(snap.syncState))
                || !("completed".equals(snap.status) || "idle".equals(snap.status))) return null;
        return lastFinal(snap.messages);
    }

    // A newer tool, question, or partial invalidates previous narration.
    static ChatMessage lastFinal(List<ChatMessage> messages) {
        if (messages.isEmpty()) return null;
        ChatMessage m = messages.get(messages.size() - 1);
        return "assistant".equals(m.role) && (m.type.isEmpty() || "agentMessage".equals(m.type))
                && !m.id.isEmpty() && m.complete && !m.truncated && !m.text.trim().isEmpty() ? m : null;
    }

    // Review only the bounded spoken excerpt. Never send markdown destinations, code or credentials.
    static String forCloud(String raw) {
        String excerpt = raw.substring(0, Math.min(2048, raw.length()));
        if (!ConversationTimeline.safe(excerpt)) return "";
        String clean = excerpt.replaceAll("(?s)```.*?(?:```|$)|~~~.*?(?:~~~|$)|`[^`]*(?:`|$)", " ")
                .replaceAll("!?\\[([^\\]]{0,180})\\]\\([^)]*(?:\\)|$)", "$1")
                .replaceAll("(?i)(?:https?://|file:|www\\.)\\S+", " ")
                .replaceAll("(?m)^\\s*(?:[#>*]+|[-+])\\s+", "")
                .replaceAll("[*_]+", "")
                .replaceAll("\\s+", " ").trim();
        if (clean.contains("/") || clean.contains("\\") || !ConversationTimeline.safe(clean)) return "";
        if (ConversationTimeline.characters(clean) > 180)
            return clean.substring(0, clean.offsetByCodePoints(0, 179)) + "…";
        return clean;
    }
}
