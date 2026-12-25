package com.keepwork.mobile;

public final class VideoLeadTest {
    static void check(boolean ok) { if (!ok) throw new AssertionError(); }

    static int feed(VideoLead.Onset v, int count, float level, boolean enabled) {
        int n = 0;
        for (int i=0;i<count;i++) if (v.offer(level,20,enabled)) n++;
        return n;
    }

    public static void main(String[] args) {
        VideoLead.Onset mic = new VideoLead.Onset();
        check(feed(mic,50,.4f,false)==0 && feed(mic,5,.4f,true)==0);
        check(feed(mic,40,0,true)==0);
        check(feed(mic,60,.12f,true)==0);
        check(feed(mic,30,0,true)==0);
        check(feed(mic,90,.32f,true)==1);
        check(feed(mic,10,0,true)==0 && feed(mic,30,.3f,true)==0);
        check(feed(mic,45,0,true)==0 && feed(mic,40,.31f,true)==1);
        check(feed(mic,40,.45f,false)==0);
        // Missed cloud final on A. B crosses the 620 ms quiet-tail gate
        // before the previous 760 ms rearm interval. The old frame must die.
        for (int gap : new int[]{320,620,660,740,760,900}) {
            VideoLead.Onset missed = new VideoLead.Onset();
            check(feed(missed,20,.4f,true)==1);
            long first=missed.sequence();
            check(feed(missed,gap/20,0,true)==0);
            check(missed.sequence()==first);
            check(feed(missed,2,.4f,true)==0 && missed.sequence()==first);
            check(feed(missed,2,.4f,true)==0 && missed.sequence()!=first);
            check(feed(missed,16,.4f,true)==1);
        }
        Object a = new Object(), b = new Object();
        VideoLead turn = new VideoLead(a,10,15,22,100);
        check(turn.matches(a,10,15,22,1100));
        check(!turn.matches(b,10,15,22,1100));
        check(!turn.matches(a,11,15,22,1100));
        check(!turn.matches(a,10,16,22,1100));
        check(!turn.matches(a,10,15,23,1100));
        check(!turn.matches(a,10,15,22,99));
        check(!turn.matches(a,10,15,22,5100));
        check(turn.take(a,10,15,23,2500));
        check(!turn.take(a,10,15,23,2501));
        check(!turn.matches(a,10,15,22,2600));
        System.out.println("PASS video speech onset, generation, visibility, deadline and one-shot claim");
    }
}
