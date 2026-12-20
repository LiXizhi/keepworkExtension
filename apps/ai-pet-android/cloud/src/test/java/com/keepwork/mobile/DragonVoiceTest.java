package com.keepwork.mobile;

/** Offline contract for voice selection. The on-device test exercises JSON with the real JNI bridge. */
public final class DragonVoiceTest {
    private static void check(boolean value) {
        if (!value) throw new AssertionError();
    }

    public static void main(String[] args) {
        check(DragonVoice.forRole(null, "claude") == null);
        check(DragonVoice.forRole(null, null) == null);
        DragonVoice.Profile base = new DragonVoice.Profile(DragonVoice.MENGYA, false);
        check("zh_female_mengyatou_uranus_bigtts".equals(base.voice));
        check("萌丫头".equals(base.label()));
        check(base.matches(new DragonVoice.Profile(base.voice, false)));
        check(!base.matches(null));
        check(!base.matches(new DragonVoice.Profile(DragonVoice.PEACH, false)));
        DragonVoice.Profile custom = new DragonVoice.Profile("S_OfflineTest", true);
        check(!custom.matches(new DragonVoice.Profile(custom.voice, false)));
        check("专属音色 3.0".equals(custom.label()));
        check(DragonVoice.validSpeaker(custom.voice));
        for (String bad : new String[] {null, "", "S_", "S_a", base.voice, "sk-offline-test",
                "S_bad\nheader", "https://example.invalid/", "S_abcd?key=x", "not-a-speaker",
                "S_" + new String(new char[255]).replace('\0', 'x')})
            check(!DragonVoice.validSpeaker(bad));
        System.out.println("DragonVoiceTest OK");
    }
}
