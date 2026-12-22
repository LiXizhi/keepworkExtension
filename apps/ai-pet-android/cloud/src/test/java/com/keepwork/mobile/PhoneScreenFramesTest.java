package com.keepwork.mobile;

import java.util.Arrays;

/** Logical clock only. Synthetic bytes exercise production frame ownership, never the display. */
public final class PhoneScreenFramesTest {
    private static void check(boolean condition) { if (!condition) throw new AssertionError(); }
    private static boolean erased(byte[] bytes) { return Arrays.equals(bytes, new byte[bytes.length]); }

    public static void main(String[] args) {
        PhoneScreenFrames frames = new PhoneScreenFrames();
        long period = PhoneScreenFrames.PERIOD_MS, ttl = PhoneScreenFrames.LIFETIME_MS;
        check(period == 1000 && ttl == 2500 && frames.take(0) == null);
        byte[] a = {11, 33}, b = {22, 44}, late = {99};
        long first = frames.begin(0);
        check(first != 0 && frames.capturing() && frames.begin(5) == 0);
        check(frames.complete(first, 100, a));
        long second = frames.begin(period);
        check(erased(a));
        check(!frames.complete(first, period, late) && erased(late) && frames.take(period) == null);
        check(frames.complete(second, period + 50, b));
        byte[] taken = frames.take(period + 60);
        check(taken == b && !erased(taken) && frames.take(period + 61) == null);

        // Refreshing a local frame never extends the deadline of an already selected JPEG.
        PhoneScreenFrames.Upload sent = new PhoneScreenFrames.Upload(taken, frames.expiresAt());
        long at = 2 * period;
        byte[] c = {31, 42};
        check(frames.complete(frames.begin(at), at, c));
        check(sent.deadline == period + ttl && sent.claim(sent.deadline - 1) == b);
        check(!sent.discard() && sent.claim(sent.deadline) == null && !erased(b));
        PhoneScreenFrames.erase(b);
        check(erased(b));
        check(frames.take(at + ttl) == null && erased(c));

        byte[] expired = {55};
        check(frames.complete(frames.begin(at), at + ttl, expired) && erased(expired));
        check(frames.take(at + ttl) == null);
        // An old encoder cannot repopulate the slot after rotation, lock, cancellation or a new grant.
        long revoked = frames.begin(at);
        frames.clear();
        long after = frames.begin(at);
        byte[] orphan = {77}, clear = {88};
        check(!frames.complete(revoked, at, orphan) && erased(orphan));
        check(frames.complete(after, at, clear));
        frames.clear();
        check(frames.take(at) == null && erased(clear));
        byte[] previous = {65};
        check(frames.complete(frames.begin(at), at, previous));
        check(frames.complete(frames.begin(at + period), at + period, null));
        check(frames.take(at + period) == null && erased(previous));

        long local = frames.begin(at);
        check(frames.completeLocal(local, at + ttl - 1) && !frames.capturing());
        check(!frames.completeLocal(local, at + ttl - 1) && frames.take(at + ttl - 1) == null);
        check(!frames.completeLocal(frames.begin(at), at + ttl));
        check(!frames.completeLocal(frames.begin(at), at - 1));
        long staleLocal = frames.begin(at);
        frames.clear();
        long newLocal = frames.begin(at + 50);
        check(!frames.completeLocal(staleLocal, at + 60) && frames.owns(newLocal));
        check(frames.completeLocal(newLocal, at + 60));

        // Even if the executor is blocked, a revoked/expired task cannot retain or claim a later frame.
        byte[] queued = {2, 7}, over = {3, 9}, newer = {4, 1};
        PhoneScreenFrames.Upload cancelled = new PhoneScreenFrames.Upload(queued, ttl);
        check(cancelled.discard() && erased(queued) && !cancelled.discard());
        PhoneScreenFrames.Upload stale = new PhoneScreenFrames.Upload(over, ttl);
        check(stale.claim(ttl) == null && erased(over));
        PhoneScreenFrames.Upload fresh = new PhoneScreenFrames.Upload(newer, 2 * ttl);
        check(cancelled.claim(1) == null && fresh.claim(ttl) == newer && !erased(newer));
        System.out.println("Phone screen 1s A/B, wipe, single-use, stale encoder, queue and 2.5s expiry checks passed");
    }
}
