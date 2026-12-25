package com.keepwork.mobile;

import java.util.Arrays;

/** Standalone JVM test. No Android runtime, screen capture or network. */
public final class ScreenProofCheck {
    public static void main(String[] args) {
        PhoneScreenService.Proof proof = new PhoneScreenService.Proof();
        String title = VideoCommentary.PREVIEW;
        String prior = "两个角色|坐着|公园|头上红色帽子";
        PhoneScreenService.Proof preview = PhoneScreenService.Proof.forPreview();
        if (!VideoContext.answers(proof.reuseQuestion(title),prior)
                || VideoContext.answers(preview.reuseQuestion(title),prior)
                || VideoContext.answers(proof.reuseQuestion("视频里他们手里拿着什么"),prior))
            throw new AssertionError("Placeholder intent must not authorize a frame shortcut");
        preview.clear();
        if (preview.reuseQuestion(title) != null) throw new AssertionError("Preview changed ownership");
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
