package com.keepwork.mobile;

import android.content.SharedPreferences;
import java.lang.reflect.Proxy;
import java.util.HashMap;
import java.util.Map;

/** Offline contract for voice selection. The on-device test exercises JSON with the real JNI bridge. */
public final class DragonVoiceTest {
    private static void check(boolean value) {
        if (!value) throw new AssertionError();
    }

    // The platform jar only contains stubs. Emulate the preference operations exercised here.
    private static SharedPreferences settings() {
        Map<String, Object> data = new HashMap<>();
        return (SharedPreferences) Proxy.newProxyInstance(DragonVoiceTest.class.getClassLoader(),
                new Class<?>[]{SharedPreferences.class, SharedPreferences.Editor.class}, (self, method, args) -> {
                    switch (method.getName()) {
                        case "edit": return self;
                        case "putBoolean": case "putString": data.put((String) args[0], args[1]); return self;
                        case "getBoolean": case "getString": return data.getOrDefault(args[0], args[1]);
                        case "remove": data.remove(args[0]); return self;
                        case "apply": return null;
                        default: throw new AssertionError(method.getName());
                    }
                });
    }

    static DragonVoice.Profile fish() {
        SharedPreferences prefs = settings();
        DragonVoice.saveFish(prefs, "owner", "S_test_Fish");
        return DragonVoice.fishProfile(prefs, "owner");
    }

    private static void fishBinding() {
        SharedPreferences prefs = settings();
        String id = "S_test_Fish";
        check(DragonVoice.fishProfile(prefs, "owner") == null);
        check(!PersonalVoice.validRoute("/rt", id) && !PersonalVoice.validRoute("/fish/tts", null));
        check(PersonalVoice.validRoute("/rt", null) && PersonalVoice.validRoute("/tts", null));
        check(!PersonalVoice.validRoute("/fish/rt?x=1", id));
        check(!PersonalVoice.validRoute("/fish/tts", PersonalVoice.SPEAKER));
        check(!PersonalVoice.validRoute("/fish/rt", id + "\r\nExtra: value"));
        check(PersonalVoice.validRoute("/fish/rt", id) == BuildConfig.PERSONAL_VOICE);
        check(PersonalVoice.validRoute("/fish/tts", id) == BuildConfig.PERSONAL_VOICE);
        try {
            DragonVoice.saveFish(prefs, "owner", PersonalVoice.SPEAKER);
            throw new AssertionError("accepted the dragon speaker");
        } catch (IllegalArgumentException expected) { /* wrong role */ }
        if (!BuildConfig.PERSONAL_VOICE) {
            prefs.edit().putString("speaker.owner", id).apply();
            check(DragonVoice.fishProfile(prefs, "owner") == null);
            try {
                DragonVoice.saveFish(prefs, "owner", id);
                throw new AssertionError("regular build accepted a private speaker");
            } catch (IllegalArgumentException expected) { return; }
        }
        DragonVoice.saveFish(prefs, "owner", id);
        DragonVoice.Profile p = DragonVoice.fishProfile(prefs, "owner");
        check(p != null && p.clone3 && p.personal() && id.equals(p.voice) && id.equals(p.fishSpeaker));
        check(!p.matches(new DragonVoice.Profile(id, true)));
        check(p.matches(fish()) && "大肥鱼专属音色".equals(p.label()));
        check(DragonVoice.fishProfile(prefs, "") == null && DragonVoice.fishProfile(prefs, "other") == null);
        prefs.edit().putString("task-read-scope", "owner").apply();
        DragonVoice.saveFish(prefs, "other", "S_another_Fish");
        check(p.matches(DragonVoice.fishProfile(prefs, "owner")) && "owner".equals(prefs.getString("task-read-scope", "")));
        DragonVoice.saveFish(prefs, "owner", "S_rebound");
        check(!p.matches(DragonVoice.fishProfile(prefs, "owner")) && prefs.getString("task-read-scope", "").isEmpty());
        DragonVoice.saveFish(prefs, "owner", null);
        check(DragonVoice.fishProfile(prefs, "owner") == null && DragonVoice.fishProfile(prefs, "other") != null);
    }

    public static void main(String[] args) {
        fishBinding();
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
