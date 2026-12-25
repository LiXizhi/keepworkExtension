package com.keepwork.mobile;

/** Feed the same 16 kHz speech/quiet sequence through 20 and 40 ms mic reads. */
public final class VoiceBoundaryTest {
    private static void check(boolean ok,String msg) {
        if (!ok) throw new AssertionError(msg);
    }
    private static final class Mic {
        final VoiceBoundary detector = new VoiceBoundary();
        int ms, hints;
        long version=1;
        boolean listening=true;
        Mic(int ms) { this.ms=ms; }
        void send(float rms,int duration) {
            send(rms,duration,false);
        }
        void send(float rms,int duration,boolean completeVisualDraft) {
            for(int i=0;i<duration;i+=ms)
                if(detector.frame(rms,ms,version,listening,completeVisualDraft)) ++hints;
        }
        void screen(float rms,int duration) {
            for(int i=0;i<duration;i+=ms)
                if(detector.frame(rms,ms,version,listening,false,true)) ++hints;
        }
        int sampleAfterLift(float rms) {
            byte[] pcm = new byte[ms*32];
            for(int i=0;i<pcm.length;i+=2) pcm[i]=(byte)200;
            detector.liftSpeech(pcm,pcm.length,rms);
            return (pcm[pcm.length-2]&255) | pcm[pcm.length-1]<<8;
        }
        void phrase() {
            send(.31f,640); send(.012f,360); send(.21f,440);
            send(.002f,440); send(.23f,1160); send(.01f,280); send(.26f,2000);
        }
    }
    private static void weakScreenSpeech(int ms) {
        Mic screen = new Mic(ms), ordinary = new Mic(ms);
        for(int i=0;i<3;i++) {
            screen.screen(.20f,80); screen.screen(.12f,40);
            ordinary.send(.20f,80); ordinary.send(.12f,40);
        }
        screen.screen(.20f,80); ordinary.send(.20f,80);
        int tail = ms==20 ? 620 : 640;
        screen.screen(0,tail); ordinary.send(0,tail);
        check(screen.hints==1 && screen.detector.recoveryMs()==440+tail,
                "weak syllable gaps lost the screen recovery window");
        check(ordinary.hints==1 && ordinary.detector.recoveryMs()==0,
                "screen gain policy reached ordinary chat");

        Mic fan = new Mic(ms);
        fan.screen(.12f,2400);
        check(fan.sampleAfterLift(.12f)==200,"room noise started speech");
        fan.screen(.20f,40); fan.screen(.12f,40);
        check(fan.sampleAfterLift(.12f)==200,"tap raised the noise floor");
        fan.screen(.12f,800); fan.screen(0,tail);
        check(fan.hints==0,"fan plus tap triggered a question");
        fan.screen(.20f,80); fan.screen(.12f,80);
        fan.screen(.20f,80); fan.screen(.12f,1200); fan.screen(0,tail);
        check(fan.hints==0,"long fan tail promoted two short pulses");
        fan.screen(.20f,320); fan.screen(.12f,800); fan.screen(0,tail+160);
        check(fan.hints==1 && fan.detector.recoveryMs()==0,"unconfirmed weak tail counted as speech");

        Mic gain = new Mic(ms);
        for(int i=0;i<200;i+=ms) {
            gain.screen(.16f,ms);
            gain.sampleAfterLift(.16f);
        }
        gain.screen(.12f,80);
        check(gain.sampleAfterLift(.12f)>200,"lost a weak syllable after speech");
        gain.screen(.12f,ms);
        check(gain.sampleAfterLift(.12f)==200,"gain extended into room noise");
        gain.screen(.16f,160); gain.sampleAfterLift(.16f);
        gain.screen(.088f,ms);
        check(gain.sampleAfterLift(.088f)==200,"quiet tail lifted");
        gain.screen(.16f,160); gain.sampleAfterLift(.16f);
        gain.version++;
        gain.screen(.12f,ms);
        check(gain.sampleAfterLift(.12f)==200,"weak continuation crossed routes");
        gain.screen(.16f,160); gain.sampleAfterLift(.16f);
        gain.listening=false;
        gain.screen(.12f,ms);
        check(gain.sampleAfterLift(.12f)==200,"muted input retained gain");
    }
    // Read and drain once per frame, as the microphone loop does. Any
    // earlier or repeated stage in the same interval is a test failure.
    private static void trace(Mic mic, float level, int duration, String last) {
        for (int i=0;i<duration;i+=mic.ms) {
            mic.screen(level,mic.ms);
            String expected = i+mic.ms>=duration ? last : null;
            String actual = mic.detector.takeDiagnostic();
            check(java.util.Objects.equals(actual,expected),"expected " + expected + ", got " + actual);
            check(mic.detector.takeDiagnostic()==null,"repeated tail diagnostic");
        }
    }
    private static void diagnostics(int ms) {
        Mic mic = new Mic(ms);
        int tail = ms==20 ? 620 : 640;
        trace(mic,0,1400,null);
        trace(mic,.12f,240,null);
        trace(mic,0,tail,"voice-tail-weak");
        trace(mic,0,1200,null);
        trace(mic,.24f,80,null);
        trace(mic,.12f,400,null);
        trace(mic,0,tail,"voice-tail-sparse");
        trace(mic,.24f,320,null);
        trace(mic,0,tail,"voice-tail-short");
        for (int i=0;i<3;i++) {
            if (i>0) trace(mic,0,120,null);
            trace(mic,.24f,80,null);
        }
        trace(mic,0,tail,"voice-tail-fragmented");
        check(mic.hints==0,"failed candidates produced a hint");
        trace(mic,.24f,360,null);
        trace(mic,0,tail+160,"voice-tail-commit");
        check(mic.hints==1 && mic.detector.recoveryMs()==0,"commit-only changed");
        trace(mic,.24f,520,null);
        trace(mic,0,tail,"voice-tail-local");
        check(mic.hints==2 && mic.detector.recoveryMs()==520+tail,"eligible window changed");
        trace(mic,.24f,11600,null);
        trace(mic,0,tail,"voice-tail-window");
        check(mic.hints==3 && mic.detector.recoveryMs()==0,"oversized recovery");
        trace(mic,.24f,12000+ms,"voice-tail-no-quiet");
        trace(mic,.24f,800,null);
        trace(mic,0,tail,null);
        check(mic.hints==4 && mic.detector.recoveryMs()==0,"long phrase lost its commit");
        trace(mic,.11f,12000+ms,"voice-tail-no-quiet");
        trace(mic,.11f,800,null);
        trace(mic,0,tail,null);
        trace(mic,.12f,320,null);
        mic.version++;
        trace(mic,0,tail,null);
        trace(mic,.21f,400,null);
        mic.listening=false;
        trace(mic,.21f,400,null);
        mic.listening=true;
        trace(mic,0,tail,null);
        check(mic.hints==4,"stale candidate crossed routes");
        // 120 ms of leading room tone must remain in the recovery window.
        mic.send(.21f,800);
        mic.send(0,320,true);
        check("voice-tail-local".equals(mic.detector.takeDiagnostic())
                && mic.hints==5 && mic.detector.recoveryMs()==120+800+320,"fast tail changed");
    }
    private static void shortScreenPause(int ms) {
        int tail = ms==20 ? 620 : 640;
        Mic onset = new Mic(ms);
        onset.screen(0,1200);
        onset.screen(.04f,160);
        onset.screen(.19f,800);
        onset.screen(0,tail);
        check(onset.hints==1 && onset.detector.recoveryMs()==240+800+tail,
                "quiet initial syllable lost before screen speech");
        onset.screen(0,800);
        onset.version++;
        onset.screen(.2f,800);
        onset.screen(0,tail);
        check(onset.hints==2 && onset.detector.recoveryMs()==800+tail,
                "early screen samples crossed a route change");
        onset.screen(0,800);
        onset.screen(.2f,11240);
        onset.screen(0,tail);
        check(onset.hints==3 && onset.detector.recoveryMs()==12000,
                "extra silence displaced a recoverable phrase");
        onset.screen(0,800);
        onset.screen(.2f,11600);
        onset.screen(0,tail);
        check(onset.hints==4 && onset.detector.recoveryMs()==0,
                "long phrase was truncated for recovery");
        Mic split = new Mic(ms);
        split.screen(.22f,360);
        trace(split,0,640,null);
        check(split.hints==0,"short screen phrase committed before the next syllable");
        for (int i=0;i<3;i++) {
            if (i>0) split.screen(0,120);
            split.screen(.19f,80);
        }
        trace(split,0,tail,"voice-tail-local");
        check(split.hints==1 && split.detector.recoveryMs()==360+640+3*80+2*120+tail,
                "fragmented ending lost original phrase or gap");
        long pending = split.detector.ticket();
        split.screen(.21f,80);
        check(split.detector.ticket()!=pending,"new speech failed to retire old request");

        Mic chat = new Mic(ms);
        chat.send(.22f,360); chat.send(0,tail);
        check(chat.hints==1 && chat.detector.recoveryMs()==0,"ordinary chat waited for a screen pause");
        Mic draft = new Mic(ms);
        draft.screen(.22f,360);
        for(int i=0;i<320;i+=ms)
            if(draft.detector.frame(0,ms,draft.version,true,true,true)) ++draft.hints;
        check(draft.hints==1 && draft.detector.recoveryMs()==0,"complete visual draft was delayed");
        Mic revoked = new Mic(ms);
        revoked.screen(.22f,360); revoked.screen(0,640);
        revoked.version++;
        revoked.screen(.22f,120); revoked.screen(0,tail+160);
        check(revoked.hints==0,"held fragment crossed a route or final");
        revoked.screen(.22f,360); revoked.screen(0,640);
        revoked.listening=false;
        revoked.screen(.22f,ms);
        revoked.listening=true;
        revoked.screen(.22f,120); revoked.screen(0,tail+160);
        check(revoked.hints==0,"held fragment crossed a pause");
    }
    public static void main(String[] args) {
        VoiceBoundary.Recognition recognition = new VoiceBoundary.Recognition();
        check(recognition.missing(100),"initial");
        recognition.update(100,false);
        check(!recognition.missing(1700),"started before permission");
        recognition.update(1800,false);
        check(!recognition.missing(3500),"existing draft");
        recognition.update(3600,true);
        check(!recognition.missing(4100) && recognition.missing(5200),"next turn");
        recognition.sent(5500);
        check(!recognition.ordinary(5540,4700),"late draft duplicates fallback");
        check(recognition.ordinary(6350,6000),"new speech");
        check(!recognition.ordinary(6900,6000),"stale queued hint");
        recognition.update(8000,false);
        check(recognition.missing(14500),"lost draft holds next question");
        recognition.update(15000,false);
        recognition.reset();
        check(recognition.missing(15001),"old screen draft blocked ordinary follow-up");
        recognition.started();
        check(recognition.missing(16200) && recognition.missing(16800),"ASR start alone is not a draft");
        recognition.update(16500,false);
        check(!recognition.missing(16800),"real transcript must take priority");
        // started is a provider notification, not a word. A late start
        // must not consume the only chance to submit the actual tail.
        recognition.reset();
        recognition.started();
        check(recognition.missing(20160),"late started stranded a finished utterance");
        recognition.update(20200,false);
        check(recognition.canCommit(20240),"partial words alone blocked an ordered quiet tail");
        recognition.sent(20240);
        recognition.started();
        recognition.update(20300,false);
        check(!recognition.canCommit(20839) && recognition.canCommit(20840),
                "late draft or onset scheduled a second commit");
        recognition.update(20900,true);
        recognition.started();
        recognition.update(21000,false);
        check(!recognition.canCommit(22299) && recognition.canCommit(22300),
                "late notification erased the provider final");
        recognition.update(22400,true);
        recognition.reset();
        check(recognition.canCommit(22401),"old final held the next route");
        for (int ms:new int[]{20,40}) {
            shortScreenPause(ms);
            diagnostics(ms);
            weakScreenSpeech(ms);
            Mic leading = new Mic(ms);
            leading.send(.12f,240);
            leading.send(.23f,1000);
            leading.send(0,320,true);
            check(leading.hints==1 && leading.detector.recoveryMs()==240+1000+320,
                    "missing low-level initial consonants");
            leading.send(.12f,2000);
            leading.send(0,800);
            check(leading.hints==1,"soft lead alone triggered recovery");
            leading.send(.22f,1000);
            leading.send(0,320,true);
            check(leading.hints==2 && leading.detector.recoveryMs()==120+1000+320,
                    "remote noise extended the window through silence");
            leading.send(.12f,640);
            leading.send(.22f,1000);
            leading.send(0,320,true);
            check(leading.hints==3 && leading.detector.recoveryMs()==360+1000+320,
                    "continuous low-level onset was not bounded");
            leading.send(0,1200);
            leading.version++;
            leading.send(.23f,1000);
            leading.send(0,320,true);
            check(leading.detector.recoveryMs()==1000+320,"old pre-roll crossed routes");
            Mic pulse = new Mic(ms);
            pulse.send(.26f,1200);
            pulse.send(.01f,640);
            check(pulse.hints==1,"expected a recovery request");
            long pending = pulse.detector.ticket();
            long queued = pulse.detector.writeTicket();
            pulse.send(.29f,ms);
            check(pulse.detector.writeTicket()!=queued,"queued commit survived a resumed frame");
            pulse.send(0,1480);
            check(pulse.hints==1 && pulse.detector.ticket()==pending,
                    "a single mic pulse canceled the pending local transcript");
            pulse.send(.29f,80-ms);
            check(pulse.detector.ticket()==pending,"short burst canceled pending recognition");
            pulse.send(.29f,ms);
            check(pulse.detector.ticket()!=pending,"new speech did not cancel pending recognition");
            Mic noise = new Mic(ms);
            noise.send(.28f,1040);
            noise.send(0,640);
            long committed = noise.detector.ticket(), unsent = noise.detector.writeTicket();
            noise.send(.10f,120);
            check(noise.detector.ticket()==committed && noise.detector.writeTicket()!=unsent,
                    "weak room noise revoked an in-flight transcript");
            noise.send(.31f,40); noise.send(.11f,40); noise.send(.31f,40);
            check(noise.detector.ticket()==committed, "weak gaps counted as sustained words");
            noise.send(.31f,40);
            check(noise.detector.ticket()!=committed, "real new voice no longer supersedes");
            Mic draft = new Mic(ms);
            recognition.reset();
            draft.send(0,120);
            for(int t=0;t<1600;t+=ms) {
                if(t%80==0) recognition.update(30000+t,false);
                draft.send(.31f,ms);
            }
            draft.send(0,280,true);
            check(draft.hints==0,"premature commit before relay quiet window");
            recognition.update(31880,false);
            draft.send(0,40,true);
            check(draft.hints==1 && recognition.canCommit(31920)
                    && draft.detector.recoveryMs()==120+1600+320,
                    "draft without final lost its complete recovery window");
            long beforeMute=draft.detector.ticket();
            draft.listening=false;
            draft.send(0,ms);
            check(draft.detector.ticket()!=beforeMute,"muted request still eligible");
            Mic revised = new Mic(ms);
            revised.send(.31f,1600);
            revised.send(0,280,true);
            revised.send(0,320,false);
            check(revised.hints==0,"withdrawn complete draft shortened the pause");
            revised.send(0,40,false);
            check(revised.hints==1,"abandoned draft stranded the question");
            long oldRoute = revised.detector.ticket();
            long oldWrite = revised.detector.writeTicket();
            revised.version++;
            revised.send(0,ms);
            check(revised.detector.ticket()!=oldRoute && revised.detector.writeTicket()!=oldWrite,
                    "a route change retained an old request");
            Mic late = new Mic(ms);
            late.send(.29f,1600);
            late.send(.01f,280);
            check(late.hints==0,"commit during pause");
            recognition.started();
            late.send(.01f,360);
            check(late.hints==1 && recognition.missing(22360),"quiet tail not bounded");
            late.send(.01f,3000);
            check(late.hints==1,"double endpoint");
            // Frequent transcription revisions must cancel old commits without
            // resetting input gain on every syllable of the current speaker.
            Mic soft = new Mic(ms);
            byte[] quietVoice = new byte[ms*32];
            for (int elapsed=0; elapsed<280; elapsed+=ms) {
                if (elapsed%80==0) ++soft.version;
                for (int i=0; i<quietVoice.length; i+=2) {
                    quietVoice[i]=0;
                    quietVoice[i+1]=(byte)(i%4==0?1:-1);
                }
                soft.send(.157f,ms);
                soft.detector.liftSpeech(quietVoice,quietVoice.length,.157f);
            }
            check(quietVoice[quietVoice.length-1]<=-3,"lost quiet follow-up during ASR revisions");
            soft.listening=false;
            soft.send(.16f,ms);
            soft.listening=true;
            soft.send(.16f,ms);
            check(!soft.detector.liftSpeech(quietVoice,quietVoice.length,.16f),"echo retained gain");
            Mic mic=new Mic(ms);
            mic.send(.09f,4000); mic.send(.6f,80); mic.send(.03f,2000);
            check(mic.hints==0,"fan and tap");
            for(int i=0;i<3;i++){mic.send(.55f,80); mic.send(.01f,400);}
            mic.send(0,1200);
            check(mic.hints==0,"three separate taps");
            mic.listening=false; mic.phrase(); mic.listening=true; mic.send(.02f,1000);
            check(mic.hints==0,"playback echo");
            mic.phrase(); mic.send(.01f,600);
            check(mic.hints==0,"must preserve a mid-sentence pause");
            mic.send(.24f,600); mic.send(.01f,960);
            check(mic.hints==1,"speech with no ASR draft needs one boundary");
            long ticket=mic.detector.ticket();
            mic.send(0,16000);
            check(mic.hints==1 && mic.detector.ticket()==ticket,"one hint per phrase");
            mic.phrase(); check(mic.detector.ticket()!=ticket,"new speech invalidates queued hint");
            mic.send(.01f,1000);
            check(mic.hints==2,"next page");
            mic.phrase(); mic.version++; mic.send(.02f,1400);
            check(mic.hints==2,"late transcript takes precedence");
            mic.phrase(); mic.listening=false; mic.send(0,80); mic.listening=true; mic.send(0,1000);
            check(mic.hints==2,"canceled during quiet tail");
            mic.send(.15f,1000); mic.send(.06f,1200);
            check(mic.hints==3,"soft voice with low room noise");
            byte[] input = new byte[ms*32];
            for (int n=0;n<9;n++) {
                java.util.Arrays.fill(input,(byte)0);
                input[1]=2; input[3]=-2;
                mic.send(.20f,ms);
                mic.detector.liftSpeech(input,input.length,.20f);
                if (n==0) check(input[1]==2,"isolated noise");
            }
            check(input[1]==8 && input[3]==-8,"soft speech should reach the 4x ceiling");
            mic.send(.6f,ms);
            java.util.Arrays.fill(input,(byte)0);
            input[1]=16;
            mic.detector.liftSpeech(input,input.length,.6f);
            check(input[1]==16,"already loud speech raised");
            input[1]=127; input[3]=-128;
            mic.detector.liftSpeech(input,input.length,.50f);
            check(input[1]==127 && input[3]==-128,"clipped PCM");
            mic.send(.05f,ms);
            input[1]=1;
            mic.detector.liftSpeech(input,input.length,.05f);
            check(input[1]==1,"quiet tail raised");
        }
        System.out.println("PASS missing ASR, double turn, late draft, echo, interruption and quiet tail");
    }
}
