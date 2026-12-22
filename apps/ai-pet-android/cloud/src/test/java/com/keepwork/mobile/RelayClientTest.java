package com.keepwork.mobile;

import java.io.ByteArrayOutputStream;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;
import org.json.JSONObject;

/** Runs with the SDK type stubs only. No Android runtime, device or network required. */
public final class RelayClientTest {
    private static void check(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    private static void uncertain(String session, String request, String legacy, String state) {
        try {
            RelayClient.verifyReceipt("session", "id", session, request, legacy, state);
            throw new AssertionError("an ambiguous receipt was accepted");
        } catch (RelayClient.RelayException expected) {
            check(expected.acceptanceUnknown, "unmatched receipt must be reconciled");
        }
    }

    private static void response(int status, String code, boolean upstream, boolean unknown) {
        RelayClient.RelayException error = RelayClient.responseFailure("POST", status, "", code, upstream);
        check(error.acceptanceUnknown == unknown && error.statusCode == status, "bad HTTP classification " + status + " " + code);
    }

    private static void selection(String[] ids, String active, int damaged, int chosen, Integer... expectedReads) {
        List<Integer> reads = new ArrayList<>();
        RelayStore.HostProfile host = RelayStore.selectHost(ids.length, active, i -> ids[i], i -> {
            reads.add(i);
            if (i == damaged) return null;
            return new RelayStore.HostProfile(ids[i].trim(), "row-" + i, "https://host.invalid", "test-token");
        });
        check(chosen < 0 ? host == null : host != null && host.label.equals("row-" + chosen),
                "wrong selected host for " + Arrays.toString(ids));
        check(reads.equals(Arrays.asList(expectedReads)), "unexpected credential decoding " + reads);
    }

    private static void pairedHosts() {
        // Use the same rows across changes to the selected host and credential validity.
        String[] rows = {"a", "b", " c "};
        selection(rows, "a", -1, 0, 0);
        selection(rows, "c", -1, 2, 2);
        selection(rows, "c", 2, 0, 2, 0);
        selection(rows, "a", 0, 1, 0, 1);
        selection(rows, "missing", -1, 0, 0);
        selection(rows, "", 0, 1, 0, 1);
        selection(new String[]{"a", "b", "b", "c"}, "b", -1, 1, 1);
        selection(new String[]{"a", "b", "b", "c"}, "b", 1, 2, 1, 2);
        selection(new String[]{null, "", "  ", "a"}, null, -1, 3, 3);
        selection(new String[]{"a"}, "a", 0, -1, 0);
        selection(new String[]{}, "missing", -1, -1);
    }

    private static void capabilityAndDowngrade() {
        check(RelayClient.advertised(true), "explicit capability");
        for (Object value : new Object[]{null, false, "true", 1, "future"})
            check(!RelayClient.advertised(value), "unknown capability must not enable mutations");
        check(RelayClient.syncReadFallback(404, "NOT_FOUND"), "old relay missing sync route");
        check(RelayClient.syncReadFallback(405, ""), "unsupported method");
        check(RelayClient.syncReadFallback(501, "UNSUPPORTED_FEATURE"), "unsupported feature");
        check(!RelayClient.syncReadFallback(404, "SESSION_NOT_FOUND"), "missing session");
        for (int code : new int[]{401, 403, 408, 409, 503})
            check(!RelayClient.syncReadFallback(code, "UNSUPPORTED_FEATURE"), "auth and transient errors");
    }

    private static void screenshotRevocation() {
        check(RelayClient.screenshotRevoked(true, false, null), "Rust revocation receipt");
        check(RelayClient.screenshotRevoked(null, false, false), "Node revocation status");
        for (Object value : new Object[]{null, true, "false", 0})
            check(!RelayClient.screenshotRevoked(true, value, null), "explicit false is required");
        check(!RelayClient.screenshotRevoked(null, false, null), "incomplete reply");
        check(!RelayClient.screenshotRevoked(false, false, false), "explicit refusal");
        check(!RelayClient.screenshotRevoked("true", false, null), "malformed receipt");
        check(!RelayClient.screenshotRevoked(null, false, true), "approval still pending");
        for (int status : new int[]{404, 405, 501})
            check(RelayClient.screenshotPermissionUnsupported(
                    RelayClient.responseFailure("POST", status, "", "NOT_FOUND", false)), "missing route");
        for (int status : new int[]{401, 403, 408, 503})
            check(!RelayClient.screenshotPermissionUnsupported(
                    RelayClient.responseFailure("POST", status, "", "UNSUPPORTED_FEATURE", false)), "not a downgrade");
    }

    private static void snapshotReceipts() throws Exception {
        JSONObject session = new JSONObject().put("id", "session");
        check(RelayClient.parseSession(session).lastRequestId.isEmpty(), "no snapshot receipt");
        JSONObject receipt = new JSONObject().put("state", "accepted").put("id", "id");
        session.put("lastSubmission", receipt);
        check(RelayClient.parseSession(session).lastRequestId.isEmpty(), "a snapshot needs requestId");
        receipt = new JSONObject().put("state", "accepted").put("requestId", "id").put("futureKey", "ignored");
        session.put("lastSubmission", receipt);
        check(RelayClient.parseSession(session).lastRequestId.equals("id"), "requestId-only compact receipt");
        receipt.put("id", "id");
        check(RelayClient.parseSession(session).lastRequestId.equals("id"), "matching legacy alias");
        receipt.put("state", "future");
        check(!RelayClient.confirmedSubmission(RelayClient.parseSession(session).receiptState), "unknown state");
        receipt.put("state", "accepted").put("id", "other");
        check(RelayClient.parseSession(session).lastRequestId.isEmpty(), "conflicting snapshot receipt");
    }

    private static void archiveRevocation() throws Exception {
        AtomicBoolean grant = new AtomicBoolean(true);
        byte[] body = {1, 2, 3};
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        // The probe passed, but the user revoked the grant while connecting.
        check(grant.get(), "archive probe allowed");
        grant.set(false);
        try {
            RelayClient.writeBody(out, body, grant::get);
            throw new AssertionError("revoked archive reached the output stream");
        } catch (RelayClient.RelayException expected) {
            check("ARCHIVE_REVOKED".equals(expected.code) && !expected.acceptanceUnknown,
                    "revocation before writing is a definite cancellation");
            check(out.size() == 0, "revoked archive wrote bytes");
        }
        grant.set(true);
        RelayClient.writeBody(out, body, grant::get);
        check(Arrays.equals(out.toByteArray(), body), "approved archive write");
        out.reset();
        RelayClient.writeBody(out, body, null);
        check(Arrays.equals(out.toByteArray(), body), "ordinary relay write");
    }

    public static void main(String[] args) throws Exception {
        archiveRevocation();
        snapshotReceipts();
        screenshotRevocation();
        capabilityAndDowngrade();
        pairedHosts();
        check(RelayClient.sentMutation("POST", true), "partial write cannot fail over");
        check(!RelayClient.sentMutation("POST", false), "route failure before writing can fail over");
        check(!RelayClient.sentMutation("GET", true), "tunneled reads remain safe to retry");
        response(502, "", false, true);
        response(504, "TUNNEL_TIMEOUT", false, true);
        response(503, "UPSTREAM_UNAVAILABLE", false, true);
        response(408, "REQUEST_TIMEOUT", false, true);
        response(400, "TUNNEL_LOCAL_ERROR", false, true);
        response(400, "", false, true);
        response(400, "null", false, true);
        response(409, "SUBMISSION_UNKNOWN", false, true);
        response(409, "TARGET_MISMATCH", false, false);
        response(501, "UNSUPPORTED_FEATURE", false, false);
        response(501, "UNSUPPORTED_FEATURE", true, true);
        response(401, "UNAUTHORIZED", false, false);
        check(!RelayClient.responseFailure("GET", 502, "", "", false).acceptanceUnknown, "GET is a read");
        RelayClient.verifyReceipt("session", "id", "session", "id", "id", "accepted");
        RelayClient.verifyReceipt("session", "id", "session", "", "id", "submitted");
        RelayClient.verifyReceipt("session", "id", "session", "id", "", "completed");
        uncertain("other", "id", "id", "accepted");
        uncertain("session", "", "", "accepted");
        uncertain("session", "other", "id", "accepted");
        uncertain("session", "id", "other", "accepted");
        uncertain("session", "id", "id", "unknown");
        check(RelayClient.handoffText("  继续\n检查🧪 ", 80).equals("继续 检查🧪"), "safe handoff lost");
        for (Object unsafe : new Object[] { null, 2, "secret=123", "system: test", "/Users/name/file",
                "[REDACTED]", "a".repeat(81) })
            check(RelayClient.handoffText(unsafe, 80).isEmpty(), "unsafe handoff");
        System.out.println("Relay active host selection, request, receipt and handoff checks passed");
    }
}
