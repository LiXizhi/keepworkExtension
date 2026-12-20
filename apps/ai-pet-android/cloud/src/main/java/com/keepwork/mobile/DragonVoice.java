package com.keepwork.mobile;

import android.content.Context;
import android.content.SharedPreferences;
import org.json.JSONException;
import org.json.JSONObject;

/** One immutable voice per call. Resolve locally before requesting a ticket. */
final class DragonVoice {
    static final String MENGYA = "zh_female_mengyatou_uranus_bigtts";
    static final String PEACH = "zh_female_tianmeitaozi_uranus_bigtts";
    static final String MODEL_3 = "doubao-seed-tts-3.0";
    private static final String READ_SCOPE = "task-read-scope";
    private static final String CUSTOM_SCOPE = "custom-scope";

    private DragonVoice() {}

    static final class Profile {
        final String voice;
        final boolean clone3;

        Profile(String voice, boolean clone3) {
            this.voice = voice;
            this.clone3 = clone3 || PersonalVoice.isPersonal(voice);
        }

        boolean matches(Profile other) {
            return other != null && voice.equals(other.voice) && clone3 == other.clone3;
        }

        String label() {
            if (PersonalVoice.isPersonal(voice)) return PersonalVoice.LABEL;
            if (MENGYA.equals(voice)) return "萌丫头";
            if (PEACH.equals(voice)) return "甜美桃子";
            if (BuildConfig.REALTIME_DEFAULT_VOICE.equals(voice)) return "通话默认音色";
            return "专属音色 " + (clone3 ? "3.0" : "2.0");
        }

        // Merge rather than replace extension: Rust may have seeded dialog_context.
        void apply(JSONObject create) throws JSONException {
            if (!"session.create".equals(create.optString("type"))) return;
            create.getJSONObject("session").getJSONObject("audio").getJSONObject("output").put("voice", voice);
            if (clone3) child(child(child(create, "extension"), "tts"), "extra").put("model_id", MODEL_3);
        }

        private static JSONObject child(JSONObject parent, String key) throws JSONException {
            if (!parent.has(key)) parent.put(key, new JSONObject());
            return parent.getJSONObject(key);
        }

        // Some gateway versions do not echo the voice. An explicit mismatch must not play.
        boolean rejects(JSONObject event) {
            if (!"session.created".equals(event.optString("type")) &&
                    !"session.updated".equals(event.optString("type"))) return false;
            JSONObject session = event.optJSONObject("session");
            JSONObject audio = session == null ? null : session.optJSONObject("audio");
            JSONObject output = audio == null ? null : audio.optJSONObject("output");
            String echoed = output == null ? "" : output.optString("voice", "");
            return !echoed.isEmpty() && !voice.equals(echoed);
        }
    }

    private static SharedPreferences prefs(Context c) {
        return c.getSharedPreferences("dragon-voice", Context.MODE_PRIVATE);
    }

    static boolean validSpeaker(String id) {
        // The voice design API uses prepaid S_ speaker IDs. Never store arbitrary credentials.
        return id != null && id.startsWith("S_") && id.matches("S_[a-zA-Z0-9_-]{4,254}");
    }

    static Profile forRole(Context c, String role) {
        if (!"gpt".equals(role)) return null;
        CompanionSession s = CompanionSession.current();
        String scope = s == null || s.target == null ? "" : s.target.scope;
        SharedPreferences p = prefs(c);
        if (BuildConfig.PERSONAL_VOICE && p.getBoolean("personal91", true)) return new Profile(PersonalVoice.SPEAKER, true);
        String custom = p.getString("custom", "");
        if (!scope.isEmpty() && scope.equals(p.getString(CUSTOM_SCOPE, "")) && validSpeaker(custom))
            return new Profile(custom, p.getBoolean("clone3", false));
        String selected = p.getString("preset", MENGYA);
        return new Profile(PEACH.equals(selected) || BuildConfig.REALTIME_DEFAULT_VOICE.equals(selected)
                ? selected : MENGYA, false);
    }

    static void choose(Context c, Profile p, String scope) {
        VoiceSessionController.stopDragonNarration();
        boolean personal = PersonalVoice.isPersonal(p.voice);
        SharedPreferences.Editor edit = prefs(c).edit().putBoolean("personal91", personal);
        if (BuildConfig.PERSONAL_VOICE && personal != prefs(c).getBoolean("personal91", true))
            edit.remove(READ_SCOPE).remove("personal-task-scope");
        if (personal) { edit.apply(); return; }
        if (MENGYA.equals(p.voice) || PEACH.equals(p.voice) || BuildConfig.REALTIME_DEFAULT_VOICE.equals(p.voice))
            edit.putString("preset", p.voice).remove(CUSTOM_SCOPE).remove("custom").remove("clone3");
        else if (!scope.isEmpty() && validSpeaker(p.voice))
            edit.putString(CUSTOM_SCOPE, scope).putString("custom", p.voice).putBoolean("clone3", p.clone3);
        else throw new IllegalArgumentException("Invalid speaker");
        edit.apply();
    }

    // Workspace read-aloud is a separate, explicit opt-in. A login change invalidates it.
    static boolean canNarrate(Context c) {
        CompanionSession s = CompanionSession.current();
        if (s == null || s.target == null || !"gpt".equals(s.target.role)
                || s.target.scope.isEmpty()) return false;
        boolean personal = PersonalVoice.isPersonal(forRole(c, "gpt").voice);
        return (!personal || PersonalVoice.paired(c, s.target.scope)) && s.target.scope.equals(
                prefs(c).getString(personal ? "personal-task-scope" : READ_SCOPE, ""));
    }

    static void allowNarration(Context c, String scope, boolean allowed) {
        if (!allowed) VoiceSessionController.stopDragonNarration();
        String key = PersonalVoice.isPersonal(forRole(c, "gpt").voice) ? "personal-task-scope" : READ_SCOPE;
        prefs(c).edit().putString(key, allowed ? scope : "").apply();
    }
}
