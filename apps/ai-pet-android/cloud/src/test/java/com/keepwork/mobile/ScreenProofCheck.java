package com.keepwork.mobile;

import java.util.Arrays;

/** Standalone JVM test. No Android runtime, screen capture or network. */
public final class ScreenProofCheck {
    public static void main(String[] args) {
        PhoneScreenService.Proof proof = new PhoneScreenService.Proof();
        byte[] initial = {1, 2, 3, 4};
        byte[] same = initial.clone();
        byte[] other = {1, 2, 3, 5};
        if (proof.check(initial, true)) throw new AssertionError("Missing first image was accepted");
        if (!proof.check(initial, false)) throw new AssertionError("Could not remember initial frame");
        Arrays.fill(initial, (byte) 0);
        if (!proof.check(same, true)) throw new AssertionError("Matching bytes were rejected");
        if (proof.check(other, true)) throw new AssertionError("Changed bytes were accepted");
        proof.checkButton = proof.foundButton = true;
        proof.clear();
        if (proof.checkButton || proof.foundButton) throw new AssertionError("Stale button result");
        if (proof.check(same, true)) throw new AssertionError("Previous digest reused after clear");
        System.out.println("PASS local frame proof rejects missing, changed and cleared frames, accepts identical bytes");
    }
}
