package com.keepwork.mobile;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import com.keepwork.mobile.CompanionSession.*;

public final class V5PolicyCheck {
    static void check(boolean ok, String name) {
        if (!ok) throw new AssertionError(name);
    }
    static Target target(String[] row, String session, String local) {
        RelayStore.HostProfile host = new RelayStore.HostProfile(row[2], "same", "https://example.invalid", "fixture");
        return new Target(host, ConversationTimeline.digest("provider", row[1]),
                row[3], row[4], row[5], row[6], session, local, "同名");
    }
    static VoiceRequest gesture(Target owner, String identity) {
        return new VoiceRequest(owner, 1, "provider", identity);
    }
    public static void main(String[] args) throws Exception {
        Path root = Path.of(args[0]);
        List<String> targets = Files.readAllLines(root.resolve("targets.tsv"));
        String[] first = targets.get(1).split("\t");
        Target a = target(first, "s1", "local1");
        for (String line : targets.subList(1, targets.size())) {
            String[] r = line.split("\t");
            Target other = target(r, "s1", "local1");
            check(a.grant.equals(other.grant) == Boolean.parseBoolean(r[7]), r[0]+" grant");
            check(a.route.equals(other.route) == Boolean.parseBoolean(r[8]), r[0]+" route");
            VoiceRequest tap = gesture(a, "user1");
            check(tap.claim(other, other.role) == Boolean.parseBoolean(r[8]), r[0]+" tap");
            check(!tap.claim(a, a.role), r[0]+" re-used tap after success or rejection");
        }
        check(!gesture(a, "").signedIn() && !gesture(a, null).claim(a, a.role), "login missing");
        check(!gesture(a, "rotated").claim(a, a.role), "identity changed");
        check(!gesture(a, "user1").claim(target(first, "s2", "local1"), a.role), "session changed");
        check(!target(first, "", "local1").key.equals(target(first, "", "local2").key), "local draft");
        Selection choice = new Selection();
        check(choice.replace(true, true), "B");
        long b = choice.epoch;
        choice.retry = () -> {throw new AssertionError("old retry");};
        check(choice.replace(true, true) && choice.epoch != b && choice.retry == null, "C supersedes B");
        long c = choice.epoch;
        check(!choice.replace(false, false) && choice.epoch != c, "invalid supersedes C");
        List<String> receipts = Files.readAllLines(root.resolve("receipts.tsv"));
        for (String line : receipts.subList(1, receipts.size())) {
            String[] r = line.split("\t");
            Track track = new Track(a, "r1", null, true);
            track.draftDigest = ConversationTimeline.digest("d1");
            boolean clear = track.reconcile(r[1], r[2], r[3]);
            check(clear == Boolean.parseBoolean(r[6]) && track.unknown == Boolean.parseBoolean(r[5]), r[0]);
            if (!track.unknown) check(!track.reconcile("r1", "accepted", "d1"), r[0]+" duplicate");
        }
        System.out.printf("PASS JVM %d scope + %d receipt rows, VoiceRequest and Selection epochs%n",
                targets.size()-1, receipts.size()-1);
    }
}
