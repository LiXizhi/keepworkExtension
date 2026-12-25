package com.keepwork.mobile;

import java.util.function.BooleanSupplier;

/** One missing-words request. Only the paired socket gets the numeric handle.
 * The pending check references the current mic, call, visibility and turn.
 * No audio or transcript is retained here. */
final class VoiceRecovery {
    // The paired recognizer is bounded to 5 seconds. Allow one final
    // socket/UI dispatch; new speech or a route change still wins immediately.
    static final int TIMEOUT_MS = 5400;
    private long sequence, expires;
    private long pendingTail, ownerTail;
    private BooleanSupplier pending;
    private volatile long owner;
    private long onsetUntil;
    // This bit belongs to the call, not the connection. It can only
    // enable the ordinary text fallback, never a screen read or mic start.
    private volatile boolean afterShare;

    boolean afterShare() { return afterShare; }
    void sharingEnded() { afterShare = true; }
    void clearShareState() { afterShare = false; }
    private static final java.util.regex.Pattern SEPARATORS =
            java.util.regex.Pattern.compile("[\\p{P}\\p{Z}\\s]+");

    long request(long now, BooleanSupplier valid) {
        return request(now, valid, 0);
    }

    // Diagnostic time only. A sound after the commit is not the tail
    // of the question that the paired recognizer is still processing.
    synchronized long request(long now, BooleanSupplier valid, long tail) {
        pending = valid;
        pendingTail = tail > 0 && tail <= now ? tail : 0;
        expires = now + TIMEOUT_MS;
        return ++sequence;
    }

    synchronized long claimedTail(long id) {
        return id != 0 && owner == id ? ownerTail : 0;
    }

    synchronized boolean claim(long id, long now) {
        if (pending == null || id != sequence) return false;
        BooleanSupplier valid = pending;
        pending = null;
        if (now >= expires || !valid.getAsBoolean()) return false;
        onsetUntil = 0;
        ownerTail = pendingTail;
        owner = id;
        return true;
    }

    synchronized void expire(long id) {
        if (id == sequence) pending = null;
    }

    // Moving between consent states invalidates a request but does not
    // transform a late copy of the previous phrase into new microphone input.
    synchronized void routeChanged() { pending = null; onsetUntil = ownerTail = pendingTail = 0; }

    // During preparation, energy only arms a possible interruption. A
    // distinct provider final must confirm it before first audio. Do not
    // retain a transcript or let a previous route's sound authorize words.
    synchronized void heardOnset(long expected, long now) {
        if (expected != 0 && owner == expected) onsetUntil = now + TIMEOUT_MS;
    }

    synchronized boolean confirmWords(long now, String words, String previous) {
        if (owner == 0 || now >= onsetUntil) return false;
        String current = SEPARATORS.matcher(words).replaceAll("");
        if (current.isEmpty() || current.equals(SEPARATORS.matcher(previous).replaceAll(""))) return false;
        return release(owner);
    }

    synchronized void reset() {
        pending = null;
        owner = 0;
        pendingTail = ownerTail = onsetUntil = 0;
    }

    boolean ownsTurn() { return owner != 0; }
    long ownerId() { return owner; }

    // An onset queued by the capture thread cannot release a later claim.
    synchronized boolean release(long expected) {
        if (expected == 0 || expected != owner) return false;
        owner = 0;
        return true;
    }
    synchronized void newSpeech() { owner = 0; }
}
