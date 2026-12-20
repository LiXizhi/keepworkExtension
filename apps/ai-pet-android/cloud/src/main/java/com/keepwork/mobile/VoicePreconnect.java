package com.keepwork.mobile;

import java.io.IOException;
import java.net.URI;
import java.util.function.BooleanSupplier;
import java.util.function.Consumer;
import java.util.function.LongSupplier;

/** A single anonymous TLS connection. This holder never sees a ticket, a token or audio. */
final class VoicePreconnect {
    // A TLS-only hint after hangup must not suppress the next foreground
    // hint for the ticket host. Neither path slides the spare's deadlines.
    static final class Hints {
        private long lastHint = -500, lastFullHint = -500;
        private long lastLookup = -30000, lookupNetwork;

        boolean allow(long now, boolean full) {
            if (now - (full ? lastFullHint : lastHint) < 500) return false;
            lastHint = now;
            if (full) lastFullHint = now;
            return true;
        }

        boolean lookup(long now, long id) {
            if (id == 0 || (lookupNetwork == id && now - lastLookup < 30000)) return false;
            lookupNetwork = id;
            lastLookup = now;
            return true;
        }
    }

    // Main-thread observer of a single dock. Consume even an ineligible end
    // so later redraws or a return to the app cannot replay the hint.
    static final class Redial {
        private String callTarget;

        boolean shouldHint(String target, boolean calling, BooleanSupplier available) {
            String previous = callTarget;
            callTarget = calling ? target : null;
            return !calling && previous != null && previous.equals(target) && available.getAsBoolean();
        }

        void clear() { callTarget = null; }
    }

    private final LongSupplier clock;
    private VoiceTransport spare;
    private long networkId;
    private String lastMiss = "warm-empty";

    VoicePreconnect(LongSupplier clock) { this.clock = clock; }

    private String miss(long id, URI origin) {
        if (id == 0) return "warm-ineligible";
        if (spare == null) return lastMiss;
        if (networkId != id) return "warm-network";
        if (spare.remainingMs(true) <= 0) return spare.expiryReason();
        return spare.reusable(origin) || spare.rejected(origin) ? null : "warm-failed";
    }

    synchronized VoiceTransport prepare(long id, URI origin, VoiceTransport.Network network) throws IOException {
        if (id == 0 || miss(id, origin) == null) return null;
        if (spare != null) expire(spare);
        spare = new VoiceTransport(origin, (k,t) -> {}, network, clock);
        networkId = id;
        lastMiss = "warm-empty";
        spare.preconnect();
        return spare;
    }

    synchronized VoiceTransport take(long id, URI origin) {
        return take(id, origin, ignored -> {});
    }

    synchronized VoiceTransport take(long id, URI origin, Consumer<String> report) {
        String reason = miss(id, origin);
        lastMiss = "warm-empty";
        if (reason != null) {
            expire(spare);
            report.accept(reason);
            return null;
        }
        VoiceTransport taken = spare;
        spare = null;
        // Pass certificate failures through to transportFor so the client
        // fails closed instead of silently retrying the rejected origin.
        report.accept(taken.rejected(origin) ? "warm-rejected"
                : taken.handshakeComplete() ? "warm-ready" : "warm-pending");
        return taken;
    }

    // Only the timer for the current spare may close or reschedule it.
    synchronized long reap(VoiceTransport candidate) {
        if (spare == null || spare != candidate) return 0;
        long left = candidate.remainingMs(true);
        if (left > 0) return left;
        lastMiss = candidate.expiryReason();
        expire(candidate);
        return 0;
    }

    synchronized void expire(VoiceTransport candidate) {
        if (spare == null || spare != candidate) return;
        spare = null;
        candidate.close();
    }
}
