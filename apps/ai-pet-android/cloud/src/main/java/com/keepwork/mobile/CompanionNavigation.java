package com.keepwork.mobile;

/** Route IDs 0–2 are persisted by earlier builds. Never persist a voice start or login continuation. */
final class CompanionNavigation {
    static final int WORK = 0, CHAT_TAB = 1, GALLERY = 2, HOME = 3, HISTORY = 4, PROFILE = 5;
    static final int BASE = 6, CITY = 7;
    // Both former modes and every device share these routes. IDs 0–2 are child pages.
    static int route(int saved) {
        return saved >= WORK && saved <= CITY ? saved : HOME;
    }

    static boolean showTabs(int page, boolean keyboard) {
        // At home the house in the upper corner already provides the destinations.
        return !keyboard && (page == BASE || page == CITY);
    }

    static int parentPage(int saved) {
        return saved == HISTORY || saved == PROFILE || saved == WORK ? saved : HOME;
    }

    // An async document read must still be on the same navigation, even after a reload of the same URL.
    static final class Login {
        private long generation;
        private boolean requested, overlay;
        private String target = "";
        void begin(String key, boolean fromOverlay) {
            generation++;
            requested = true;
            overlay = fromOverlay;
            target = key;
        }
        void cancel() { requested = false; target = ""; generation++; }
        long navigate() { return ++generation; }
        boolean pending() { return requested; }
        long capture() { return generation; }
        boolean valid(long captured) { return captured == generation; }
        enum Return { NONE, HOME, OVERLAY }
        Return consume(long captured, boolean signedIn, boolean visible, boolean overlayLive, String current) {
            if (!requested || !valid(captured) || !visible || !signedIn) return Return.NONE;
            boolean restore = overlay && overlayLive && !target.isEmpty() && target.equals(current);
            cancel();
            return restore ? Return.OVERLAY : Return.HOME;
        }
    }

    /** The sole stored value is a deadline, negative remaining duration when paused, or zero. */
    static final class Focus {
        static long remaining(long value, long now) {
            return value < 0 ? -value : Math.max(0, value - now);
        }
        static long toggle(long value, long now) {
            long left = remaining(value, now);
            if (left == 0) return 0;
            return value < 0 ? now + left : -left;
        }
    }
}
