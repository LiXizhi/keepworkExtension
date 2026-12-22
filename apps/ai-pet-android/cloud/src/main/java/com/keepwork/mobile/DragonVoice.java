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
        // Null on both the ordinary gateway and the original paired dragon route.
        final String fishSpeaker;

        Profile(String voice, boolean clone3) {
            this(voice, clone3, null);
        }

        private Profile(String voice, boolean clone3, String fishSpeaker) {
            this.voice = voice;
            this.fishSpeaker = fishSpeaker;
            this.clone3 = clone3 || personal();
        }

        boolean personal() { return fishSpeaker != null || PersonalVoice.isPersonal(voice); }

        boolean matches(Profile other) {
            return other != null && voice.equals(other.voice) && clone3 == other.clone3
                    && personal() == other.personal();
        }

        String label() {
            if (fishSpeaker != null) return "大肥鱼专属音色";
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

    // An unbound fish keeps the existing default call and system read-aloud paths.
    static Profile fishProfile(SharedPreferences settings, String scope) {
        if (!BuildConfig.PERSONAL_VOICE || scope.isEmpty()) return null;
        String id = settings.getString("speaker." + scope, "");
        return PersonalVoice.validFishSpeaker(id) ? new Profile(id, true, id) : null;
    }

    private static SharedPreferences fishPrefs(Context c) {
        return c.getSharedPreferences("fish-voice", Context.MODE_PRIVATE);
    }

    static void saveFish(SharedPreferences settings, String scope, String id) {
        if (!BuildConfig.PERSONAL_VOICE || scope.isEmpty() || (id != null && !PersonalVoice.validFishSpeaker(id)))
            throw new IllegalArgumentException("Invalid fish voice");
        SharedPreferences.Editor edit = settings.edit();
        if (scope.equals(settings.getString(READ_SCOPE, ""))) edit.remove(READ_SCOPE);
        if (id == null) edit.remove("speaker." + scope);
        else edit.putString("speaker." + scope, id);
        edit.apply();
    }

    // Pairing is shared. A replacement device must not inherit permission to read either role's tasks.
    static void revokePersonalNarration(Context c) {
        VoiceSessionController.stopDragonNarration();
        prefs(c).edit().remove("personal-task-scope").apply();
        fishPrefs(c).edit().remove(READ_SCOPE).apply();
    }

    static void bindFish(Context c, String scope, String id) {
        VoiceSessionController.stopDragonNarration();
        saveFish(fishPrefs(c), scope, id);
    }

    static Profile forRole(Context c, String role) {
        if (!"gpt".equals(role) && !"deepseek".equals(role)) return null;
        CompanionSession s = CompanionSession.current();
        String scope = s == null || s.target == null ? "" : s.target.scope;
        if ("deepseek".equals(role)) {
            if (!BuildConfig.PERSONAL_VOICE || s == null || s.target == null || !role.equals(s.target.role))
                return null;
            return fishProfile(fishPrefs(c), scope);
        }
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
        if (p.fishSpeaker != null) throw new IllegalArgumentException("Expected dragon voice");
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
        if (s == null || s.target == null || s.target.scope.isEmpty()) return false;
        Profile profile = forRole(c, s.target.role);
        if (profile == null) return false;
        if (profile.fishSpeaker != null) return PersonalVoice.paired(c, s.target.scope)
                && s.target.scope.equals(fishPrefs(c).getString(READ_SCOPE, ""));
        boolean personal = profile.personal();
        return (!personal || PersonalVoice.paired(c, s.target.scope)) && s.target.scope.equals(
                prefs(c).getString(personal ? "personal-task-scope" : READ_SCOPE, ""));
    }

    static void allowNarration(Context c, String role, String scope, boolean allowed) {
        Profile profile = forRole(c, role);
        if (profile == null) return;
        if (!allowed) VoiceSessionController.stopDragonNarration();
        if (profile.fishSpeaker != null) {
            fishPrefs(c).edit().putString(READ_SCOPE, allowed ? scope : "").apply();
            return;
        }
        String key = profile.personal() ? "personal-task-scope" : READ_SCOPE;
        prefs(c).edit().putString(key, allowed ? scope : "").apply();
    }
}
