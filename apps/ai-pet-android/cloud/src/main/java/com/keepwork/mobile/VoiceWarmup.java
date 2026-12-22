package com.keepwork.mobile;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.SystemClock;
import java.io.IOException;
import java.net.InetAddress;
import java.net.Socket;
import java.net.URI;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;

/** UI visibility hints only. Never issue a ticket, start a session or access the microphone. */
final class VoiceWarmup {
    private static final VoicePreconnect spare = new VoicePreconnect(SystemClock::elapsedRealtime);
    private static final ScheduledExecutorService scheduler = Executors.newSingleThreadScheduledExecutor(
            job -> new Thread(job, "kw-voice-warmup"));
    private static final VoicePreconnect.Hints hints = new VoicePreconnect.Hints();
    private static BoundNetwork current;
    private VoiceWarmup() {}

    private static final class BoundNetwork extends VoiceTransport.Network {
        final Network network;
        BoundNetwork(Network network) { this.network = network; }

        @Override void expireAfter(VoiceTransport.SlowPair pair, long delayMs) {
            scheduler.schedule(() -> slow.compareAndSet(pair, null), delayMs, TimeUnit.MILLISECONDS);
        }

        @Override InetAddress[] resolve(String host) throws IOException {
            return network.getAllByName(host);
        }
        @Override Socket socket() throws IOException {
            return network.getSocketFactory().createSocket();
        }
    }

    private static synchronized BoundNetwork dialer(Network network) {
        if (network == null || network.getNetworkHandle() == 0) current = null;
        else if (current == null || !current.network.equals(network)) current = new BoundNetwork(network);
        return current;
    }

    // Observe the lead-in without consuming touches. Accessibility, click,
    // cancellation and the measured start time still use the real click handler.
    @android.annotation.SuppressLint("ClickableViewAccessibility")
    static void onPress(android.view.View button) {
        button.setOnTouchListener((view, event) -> {
            if (event.getActionMasked() == android.view.MotionEvent.ACTION_DOWN && view.isEnabled())
                hint(view.getContext());
            return false;
        });
    }

    static void hint(Context context) { hint(context, true); }

    // The call already used the ticket origin. Refill only the anonymous TLS spare.
    static void redial(Context context) { hint(context, false); }

    private static synchronized void hint(Context context, boolean prepareTicket) {
        long now = SystemClock.elapsedRealtime();
        if (VoiceSessionService.isRunning() || !hints.allow(now, prepareTicket)) return;
        Context app = context.getApplicationContext();
        scheduler.execute(() -> {
            try {
                CompanionSession session = CompanionSession.current();
                if (session != null && session.target != null) {
                    DragonVoice.Profile profile = DragonVoice.forRole(app, session.target.role);
                    if (profile != null && profile.personal()) return;
                }
                if (app.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED
                        || !new RelayStore(app).hasSavedLogin() || VoiceSessionService.isRunning()) return;
                Network network = eligibleNetwork(app);
                BoundNetwork bound = dialer(network);
                if (bound == null) return;
                long id = network.getNetworkHandle();
                // The engine and DNS lookup are useful even if the TLS spare
                // already exists. Never submit a speculative ticket request.
                if (prepareTicket && hints.lookup(SystemClock.elapsedRealtime(), id))
                    new Thread(() -> prepareTicketHost(app, network), "kw-voice-ticket-warmup").start();
                VoiceTransport candidate = spare.prepare(id, URI.create(BuildConfig.REALTIME_WS_URL), bound);
                if (candidate != null) scheduleExpiry(candidate, VoiceTransport.PENDING_MS);
            } catch (IOException | RuntimeException ignored) {
                // A missed hint never prevents normal voice admission.
            }
        });
    }

    private static void scheduleExpiry(VoiceTransport candidate, long delay) {
        scheduler.schedule(() -> {
            long left = spare.reap(candidate);
            if (left > 0) scheduleExpiry(candidate, left);
        }, delay, TimeUnit.MILLISECONDS);
    }

    private static void prepareTicketHost(Context app, Network network) {
        try {
            String host = VoiceTicketHttp.warmHost(BuildConfig.REALTIME_TICKET_BASE_URL, BuildConfig.API_BASE_URL);
            if (host == null) return;
            VoiceTicketHttp.prepareEngine(app);
            if (!VoiceSessionService.isRunning() && network.equals(eligibleNetwork(app)))
                network.getAllByName(host);
        } catch (IOException | RuntimeException | LinkageError ignored) {
            // Speculation only. The actual ticket request stays independent.
        }
    }

    static void attach(Context app, DoubaoRealtimeClient client) {
        Network active = eligibleNetwork(app);
        VoiceTransport warm = null;
        try {
            warm = spare.take(active == null ? 0 : active.getNetworkHandle(),
                    URI.create(BuildConfig.REALTIME_WS_URL), client::mark);
        } catch (IllegalArgumentException ignored) { client.mark("warm-failed"); }
        client.preconnect(warm, () -> active != null && active.equals(eligibleNetwork(app)), dialer(active));
    }

    private static Network eligibleNetwork(Context app) {
        try {
            ConnectivityManager manager = app.getSystemService(ConnectivityManager.class);
            Network network = manager == null ? null : manager.getActiveNetwork();
            if (network == null) return null;
            NetworkCapabilities cap = manager.getNetworkCapabilities(network);
            return cap != null && cap.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
                    && cap.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) ? network : null;
        } catch (RuntimeException unavailable) { return null; }
    }
}
