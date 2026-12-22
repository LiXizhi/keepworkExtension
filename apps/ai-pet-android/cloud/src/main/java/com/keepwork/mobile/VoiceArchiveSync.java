package com.keepwork.mobile;

import java.util.UUID;
import java.util.Collections;
import java.util.HashSet;
import java.util.Set;
import java.util.concurrent.Executor;
import static com.keepwork.mobile.ConversationTimeline.digest;

/** The archive grant is independent of voice, workspace and desktop task authorization.
 * Main thread owns the schedule. SQLite retains the delivery queue through restarts. */
final class VoiceArchiveSync {
    private final CompanionSession session;
    private final HistoryArchive db;
    private final Executor writer;
    private final Runnable upload = this::start;
    private RelayStore.HostProfile destination;
    private String key = "", grant = "", status = "";
    private volatile long generation;
    private boolean scheduled, running, dirty, probe;
    private int failures;
    private static final String BLOCKED = "archive.pendingClear";
    private final Set<String> blocked;

    VoiceArchiveSync(CompanionSession session, HistoryArchive db, Executor writer) {
        this.session = session;
        this.db = db;
        this.writer = writer;
        blocked = new HashSet<>(session.prefs.getStringSet(BLOCKED, Collections.emptySet()));
    }

    private static String identity(String scope, RelayStore.HostProfile host) {
        if (scope.isEmpty() || host == null || host.deviceId.isEmpty() || host.token.isEmpty()) return "";
        return digest("archive-1", scope, host.id, host.deviceId, host.certSha256, host.token);
    }

    private String currentKey(RelayStore.HostProfile host) {
        return identity(CompanionSession.VoiceLogin.read(session.app).authenticatedScope(), host);
    }

    void refresh(RelayStore.HostProfile host) {
        String next = currentKey(host);
        destination = host;
        if (!next.equals(key)) {
            reset();
            key = next;
            grant = key.isEmpty() ? "" : session.prefs.getString("archive." + key, "");
            status = "";
        }
        if (!grant.isEmpty()) schedule(1000);
    }

    HistoryArchive.Setting setting() {
        String label = destination == null ? "" : destination.label;
        String message = blocked.contains(session.target.key) ? "同步已暂停，请重试清除记录" :
                key.isEmpty() ? "请先登录并配对电脑" :
                grant.isEmpty() ? "未开启" : status.isEmpty() ? "已开启" : status;
        return new HistoryArchive.Setting(key, label, message, !grant.isEmpty());
    }

    boolean enable(String expected, boolean enabled) {
        RelayStore.HostProfile host = session.store.activeHost();
        if (expected.isEmpty() || !expected.equals(key) || !expected.equals(currentKey(host))
                || !session.sameIdentity() || session.switching) return false;
        if (enabled == !grant.isEmpty()) return true;
        reset();
        destination = host;
        String old = grant;
        grant = enabled ? UUID.randomUUID().toString() : "";
        status = "";
        if (!session.prefs.edit().putString("archive." + key, grant).commit()) {
            grant = "";
            session.prefs.edit().remove("archive." + key).apply();
            session.publish();
            return false;
        }
        if (enabled) retry();
        else writer.execute(() -> {
            try { db.retire(old, Long.MAX_VALUE); }
            catch (RuntimeException ignored) { /* Revoked grants cannot authorize later batches. */ }
        });
        session.publish();
        return true;
    }

    // Called at finalization, before crossing the disk queue. An offline device
    // still has the same pairing. A new pairing gets no access to the old queue.
    String ticket(CompanionSession.Target owner) {
        if (grant.isEmpty() || blocked.contains(owner.key) || !identity(owner.scope, destination).equals(key)) return null;
        if (owner.host != null && !identity(owner.scope, owner.host).equals(key)) return null;
        return grant;
    }

    void appended(String ticket) {
        if (ticket != null && ticket.equals(grant)) {
            if (failures == 0) status = "同步中";
            schedule(1250);
        }
    }

    void retry() {
        if (grant.isEmpty()) return;
        failures = 0;
        probe = true;
        session.main.removeCallbacks(upload);
        scheduled = false;
        schedule(0);
    }

    private void reset() {
        generation++;
        session.main.removeCallbacks(upload);
        scheduled = running = dirty = probe = false;
        failures = 0;
    }

    // Persist a stop before deleting either copy on the phone. If the app is
    // killed or SQLite fails, this owner cannot send again until clear succeeds.
    boolean beginClear(String owner) {
        reset();
        blocked.add(owner);
        return session.prefs.edit().putStringSet(BLOCKED, new HashSet<>(blocked)).commit();
    }

    boolean needsClear(String owner) { return blocked.contains(owner); }

    void finishClear(String owner, boolean success) {
        if (success) {
            blocked.remove(owner);
            session.prefs.edit().putStringSet(BLOCKED, new HashSet<>(blocked)).apply();
        }
        status = "";
        schedule(0);
    }

    private void schedule(long delay) {
        if (grant.isEmpty()) return;
        if (running) { dirty = true; return; }
        if (scheduled) return;
        scheduled = true;
        session.main.postDelayed(upload, delay);
    }

    private void start() {
        scheduled = false;
        if (grant.isEmpty() || running) return;
        running = true;
        boolean check = probe;
        probe = false;
        long version = generation;
        String ticket = grant, expected = key;
        Set<String> excluded = new HashSet<>(blocked);
        RelayStore.HostProfile host = destination;
        session.net.execute(() -> {
            String failure = null;
            boolean sent = false;
            try {
                HistoryArchive.Batch batch = db.pending(ticket, excluded);
                if (batch.last > 0 || check) {
                    RelayClient.archiveVoice(host, batch.messages, () -> generation == version
                            && expected.equals(currentKey(session.store.activeHost()))
                            && ticket.equals(session.prefs.getString("archive." + expected, "")));
                    if (batch.last > 0) {
                        db.retire(ticket, batch.last);
                        sent = true;
                    }
                }
            } catch (RelayClient.RelayException e) {
                failure = e.statusCode == 404 || "ARCHIVE_UNAVAILABLE".equals(e.code)
                        ? "请升级电脑中继或核对配对" : "电脑未确认，稍后重试";
            } catch (Exception offline) {
                failure = "未同步，稍后自动重试";
            }
            boolean delivered = sent;
            String error = failure;
            session.main.post(() -> {
                if (version != generation) return;
                running = false;
                boolean again = dirty;
                dirty = false;
                if (error != null) {
                    status = error;
                    if (check) probe = true;
                    schedule(15000L << Math.min(4, failures++));
                } else {
                    failures = 0;
                    if (delivered || again) {
                        status = "同步中";
                        schedule(250);
                    } else if ("同步中".equals(status)) status = "已同步到电脑";
                    else if (check) status = "电脑已连接";
                }
                session.publish();
            });
        });
    }
}
