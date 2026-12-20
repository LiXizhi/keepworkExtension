package com.keepwork.mobile;

public final class ScreenCadenceTest {
    private static void check(boolean ok,String hint) {
        if(!ok) throw new AssertionError(hint);
    }

    public static void main(String[] args) throws Exception {
        VoiceUplink stream = VoiceUplink.forCall(true,true);
        check(stream.readBytes(true)==1280,"startup queue capacity");
        stream.ready();
        byte[] pcm = new byte[1280];
        int count = 0;
        for (int i=0; i<250; i++) {
            check(stream.offer(pcm, pcm.length), "offer");
            if (stream.poll()!=null) ++count;
        }
        check(count==250,"10s after speech carried "+count+" /250 frames, violates real-time cadence");
        check(stream.readBytes(true)==640 && stream.readBytes(false)==1280,"realtime packet size");
        for (int i=0; i<500; i++) {
            check(stream.offer(pcm,640) && stream.poll().length==640,"20ms gap while looking at screen");
        }
        byte[] onset = new byte[640];
        onset[0] = 19;
        check(stream.offer(onset,onset.length) && stream.take()[0]==19,"lost soft onset");
        stream.close();
        System.out.println("PASS screen real-time cadence and next utterance");
    }
}
