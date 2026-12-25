package com.keepwork.mobile;

public final class VoiceRecoveryTest {
    static void check(boolean pass, String message) {
        if (!pass) throw new AssertionError(message);
    }

    public static void main(String[] args) {
        VoiceRecovery r = new VoiceRecovery();
        check(!r.afterShare(), "ordinary call gained text fallback before sharing");
        long screenPhrase = r.request(200, () -> true);
        r.sharingEnded();
        r.routeChanged();
        r.reset();
        check(r.afterShare() && !r.claim(screenPhrase, 300), "reconnect lost stop or kept stale audio");
        long chat = r.request(310, () -> true);
        check(r.claim(chat, 330), "fresh ordinary question");
        r.reset();
        check(r.afterShare() && !r.ownsTurn(), "socket reset lost call phase or carried a claim");
        r.clearShareState();
        check(!r.afterShare(), "new projection retained post-share chat");
        r.sharingEnded();
        r.clearShareState();
        check(!r.afterShare(), "new call inherited text fallback");
        long initial = r.request(900, () -> true, 275);
        check(r.claimedTail(initial)==0, "unclaimed tail");
        check(r.claim(initial,950) && r.claimedTail(initial)==275, "use pre-commit tail");
        long later = r.request(975, () -> true, 973);
        check(r.claimedTail(later)==0 && r.claimedTail(initial)==275, "late sound changed original tail");
        check(r.claim(later,980) && r.claimedTail(initial)==0 && r.claimedTail(later)==973, "wrong owner");
        r.routeChanged();
        check(r.claimedTail(later)==0, "prior route tail");
        r.reset();
        boolean[] current = {true};
        long one = r.request(1000, () -> current[0]);
        check(!r.claim(0, 1010) && !r.claim(one + 1, 1200), "foreign id");
        current[0] = false;
        check(!r.claim(one, 1230), "real draft, new page or superseding sound");
        current[0] = true;
        check(!r.claim(one, 1300), "old result revived");
        long two = r.request(1500, () -> true);
        check(r.claim(two, 5732), "late response still inside the relay inference deadline");
        r.reset();
        long late=r.request(0, () -> true);
        check(!r.claim(late, 5500), "expired result");
        long three = r.request(5600, () -> true);
        r.reset();
        check(!r.claim(three, 6000), "mute or detach");
        long four = r.request(6100, () -> true);
        long five = r.request(6900, () -> true);
        check(five > four && four > three && !r.claim(four,7000), "id reused");
        check(r.claim(five,7400) && !r.claim(five,7500), "exactly once");
        check(r.ownsTurn(), "late provider duplicate");
        check(r.ownerId() == five && !r.release(four) && r.ownsTurn(), "stale onset must not release a new owner");
        r.routeChanged();
        check(r.ownsTurn(), "asking for permission must not revive the opening phrase");
        check(r.release(five) && !r.release(five), "confirmed interruption releases only once");
        check(!r.ownsTurn(), "new physical utterance");
        check(!r.release(0), "no lease");
        long next = r.request(7800, () -> true);
        check(r.claim(next,7900) && !r.release(five) && r.ownsTurn(), "queued prior release");
        r.newSpeech();
        check(!r.ownsTurn(), "explicit interruption");
        long six = r.request(8400, () -> true);
        r.routeChanged();
        check(!r.claim(six,9100), "pre-detach request reached chat");
        for (int ms : new int[]{20,40}) {
            VoiceBoundary b = new VoiceBoundary();
            int time = 0;
            for (;time < 5000; time+=ms) {
                boolean tail = b.frame(time >= 3600 || time < 360 || (time >= 1920 && time < 2400)
                        ? .01f : .28f,ms,1,true);
                if (tail) break;
                check(b.recoveryMs()==0, "unsolicited request");
            }
            check(time < 5000 && b.recoveryMs() == time + ms - 360 + 120, "preserve pause and onset");
            for (int i=0; i<12800; i+=ms) b.frame(.31f,ms,1,true);
            for (int i=0; i<700; i+=ms) {
                b.frame(0,ms,1,true);
                check(b.recoveryMs()==0,"partial oversized phrase");
            }
        }
        long active = r.request(10000, () -> true);
        check(r.claim(active,10100), "recovered final");
        check(!r.confirmWords(10120,"这次呢","上句"), "late words without onset");
        r.heardOnset(five,10150);
        check(!r.confirmWords(10200,"新问题","上句"), "old onset crossed a claim");
        r.heardOnset(active,10250);
        check(r.ownsTurn() && !r.confirmWords(10300,"","上句"), "sound alone canceled speech");
        check(!r.confirmWords(10400,"上句。","上句") && r.ownsTurn(), "provider repeated recovered text");
        check(r.confirmWords(10500,"新的问题","上句") && !r.ownsTurn(), "genuine interruption");
        active = r.request(11000, () -> true);
        check(r.claim(active,11100), "next recovered final");
        r.heardOnset(active,11150);
        check(!r.confirmWords(18500,"迟到内容","上句"), "stale onset");
        r.heardOnset(active,18600);
        r.routeChanged();
        check(!r.confirmWords(18700,"旧页面","上句"), "route leaked onset");
        System.out.println("PASS one-shot recovery lease, cancellation, duplicates and exact phrase duration");
    }
}
