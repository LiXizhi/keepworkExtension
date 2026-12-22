package com.keepwork.mobile;

public final class ScreenCadenceTest {
    private static void check(boolean ok,String hint) {
        if(!ok) throw new AssertionError(hint);
    }

    public static void main(String[] args) throws Exception {
        VoiceUplink stream = VoiceUplink.forCall(true,true);
        check(stream.readBytes()==1280,"startup queue capacity");
        stream.ready();
        byte[] pcm = new byte[1280];
        int count = 0;
        for (int i=0; i<250; i++) {
            check(stream.offer(pcm, pcm.length), "offer");
            if (stream.poll()!=null) ++count;
        }
        check(count==250,"10s after speech carried "+count+" /250 frames, violates real-time cadence");
        check(stream.readBytes()==640,"realtime packet size");
        stream.setScreenSharing(false);
        check(stream.readBytes()==640,"stopping projection changed the personal audio clock");
        stream.setScreenSharing(true);
        VoiceUplink starting = VoiceUplink.forCall(false,true);
        check(starting.readBytes()==1280,"startup needs 12 s queue");
        starting.ready();
        check(starting.readBytes()==640,"ordinary personal call must match relay frames");
        starting.close();
        for (int i=0; i<500; i++) {
            check(stream.offer(pcm,640) && stream.poll().length==640,"20ms gap while looking at screen");
        }
        byte[] onset = new byte[640];
        onset[0] = 19;
        check(stream.offer(onset,onset.length) && stream.take()[0]==19,"lost soft onset");
        Runnable end = () -> {};
        stream.offer(onset, 640);
        stream.offer(pcm, 640, end);
        check(stream.afterSending(stream.take())==null,"commit before quiet audio");
        byte[] sent = stream.take();
        check(stream.afterSending(sent)==end && stream.afterSending(sent)==null,"exactly one commit");
        stream.offer(pcm,640,end);
        sent = stream.take();
        stream.close();
        check(stream.afterSending(sent)==null,"delayed commit after close");
        VoiceUplink ordinary = VoiceUplink.forCall(false, false);
        ordinary.ready();
        check(ordinary.readBytes()==1280,"ordinary gateway packet size");
        for (int i = 0; i < 50; i++) {
            check(ordinary.offer(pcm, pcm.length) && ordinary.poll() != null, "plain call filtered");
        }
        ordinary.setScreenSharing(true);
        for (int i = 0; i < 40; i++) {
            check(ordinary.offer(pcm, pcm.length) && ordinary.poll() != null, "quiet tail clipped");
        }
        check(ordinary.offer(pcm, pcm.length) && ordinary.poll() == null, "screen cadence missing");
        ordinary.setScreenSharing(false);
        check(ordinary.offer(pcm, pcm.length) && ordinary.poll() != null, "plain cadence not restored");
        ordinary.close();
        System.out.println("PASS screen real-time cadence and next utterance");
    }
}
