package com.keepwork.mobile;

public final class V5VoiceAdmissionTest {
    private static void check(boolean ok) {
        if (!ok) throw new AssertionError();
    }

    public static void main(String[] args) {
        V5VoiceAdmission bridge = new V5VoiceAdmission();
        long id = bridge.begin(100,"A",100);
        check(id != 0 && bridge.begin(110,"A",110) == 0);
        check(bridge.consume(id,"A",120));
        check(!bridge.consume(id,"A",130));
        id = bridge.begin(140,"A",140);
        check(!bridge.consume(id,"B",145));
        check(!bridge.consume(id,"A",150));
        long canceled = bridge.begin(160,"A",160);
        bridge.cancel(canceled);
        check(!bridge.consume(canceled,"A",170));
        long old = bridge.begin(180,"A",180);
        long current = bridge.begin(12180,"B",12180);
        check(current != 0 && !bridge.consume(old,"A",12190));
        bridge.cancel(old);
        check(bridge.consume(current,"B",12200));
        check(!bridge.consume(bridge.begin(13000,"A",13000),"A",25000));
        check(!new V5VoiceAdmission().consume(current,"B",12200));
        long revoked = bridge.begin(26000, "A", 26000);
        bridge.cancelTarget("A");
        long next = bridge.begin(26001, "A", 26001);
        check(next != 0 && next != revoked);
        bridge.cancel(revoked);
        bridge.cancelTarget("B");
        check(!bridge.consume(revoked, "A", 26002));
        check(bridge.consume(next, "A", 26003));
        long fresh = bridge.begin(26004, "", 26004);
        bridge.cancelTarget("A");
        check(bridge.consume(fresh, "B", 26005));

        // A workspace can launch without a known target. A consent change retires
        // this pending click, while the old Activity must leave a fresh click alone.
        long beforeConsent = bridge.begin(26006, "", 26006);
        bridge.cancelContext("A");
        long afterConsent = bridge.begin(26007, "A", 26007);
        check(beforeConsent != 0 && afterConsent != 0 && afterConsent != beforeConsent);
        check(!bridge.consume(beforeConsent, "A", 26008));
        bridge.cancel(beforeConsent);
        check(bridge.consume(afterConsent, "A", 26009));
        long other = bridge.begin(26010, "B", 26010);
        bridge.cancelContext("A");
        check(bridge.consume(other, "B", 26011));
        long invalidated = bridge.begin(26012, "A", 26012);
        bridge.cancelContext("A");
        check(invalidated != 0 && !bridge.consume(invalidated, "A", 26013));
        bridge.cancelContext("A");
        check(bridge.consume(bridge.begin(26014, "", 26014), "A", 26015));
        System.out.println("V5 foreground admission, replay, cancellation and stale target checks passed");
    }
}
