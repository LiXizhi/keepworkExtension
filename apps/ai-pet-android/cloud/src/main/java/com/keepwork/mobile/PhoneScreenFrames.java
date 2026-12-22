package com.keepwork.mobile;

import java.util.Arrays;
import java.util.concurrent.atomic.AtomicReference;

/** Main-thread, one-frame memory slot. A serial fences late image/encoder callbacks. */
final class PhoneScreenFrames {
    static final long PERIOD_MS = 1_000, LIFETIME_MS = 2_500;
    private long serial, capturedAt;
    private boolean capturing;
    private byte[] latest;

    static void erase(byte[] bytes) {
        if (bytes != null) Arrays.fill(bytes, (byte) 0);
    }

    long begin(long now) {
        if (capturing) return 0;
        erase(latest);
        latest = null;
        capturing = true;
        capturedAt = now;
        return ++serial;
    }

    boolean owns(long id) { return capturing && id == serial; }
    boolean capturing() { return capturing; }
    long expiresAt() { return capturedAt + LIFETIME_MS; }

    // A local result consumes the same single-use capture as an upload.
    // No placeholder JPEG or later frame can authorize that result.
    boolean completeLocal(long id, long now) {
        return complete(id, now, null) && fresh(now);
    }

    /** Takes ownership even when the encoder finished after expiry or revocation. */
    boolean complete(long id, long now, byte[] jpeg) {
        if (!owns(id)) {
            erase(jpeg);
            return false;
        }
        capturing = false;
        if (fresh(now)) latest = jpeg;
        else erase(jpeg);
        return true;
    }

    private boolean fresh(long now) {
        return now >= capturedAt && now - capturedAt < LIFETIME_MS;
    }

    /** A JPEG is consumed at most once. The caller owns and clears a returned array. */
    byte[] take(long now) {
        byte[] jpeg = latest;
        latest = null;
        if (fresh(now)) return jpeg;
        erase(jpeg);
        return null;
    }

    void clear() {
        ++serial;
        capturing = false;
        erase(latest);
        latest = null;
    }

    /** A queued send captures this revocable slot, never the JPEG or a later request's slot. */
    static final class Upload {
        final long deadline;
        private final AtomicReference<byte[]> bytes;

        Upload(byte[] jpeg, long deadline) {
            this.deadline = deadline;
            bytes = new AtomicReference<>(jpeg);
        }

        byte[] claim(long now) {
            byte[] owned = bytes.getAndSet(null);
            if (now < deadline) return owned;
            erase(owned);
            return null;
        }

        boolean discard() {
            byte[] unused = bytes.getAndSet(null);
            erase(unused);
            return unused != null;
        }
    }
}
