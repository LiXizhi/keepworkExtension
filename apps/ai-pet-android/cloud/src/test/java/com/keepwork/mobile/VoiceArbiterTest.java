package com.keepwork.mobile;

/** No Android runtime needed. Exercise competing owners and delayed WebView callbacks. */
public final class VoiceArbiterTest {
    public static void main(String[] args) {
        VoiceArbiter leases = VoiceArbiter.shared();
        int[] stops = {0};
        Runnable stop = () -> stops[0]++;
        check(leases.acquireWebCapture("page1", stop));
        check(!leases.acquireWebCapture("page2", stop));
        check(leases.webCaptureOutstanding());
        check(leases.acquireRealtimeCall("call", stop) == VoiceArbiter.Result.GRANTED_STOPPED_PREVIOUS);
        check(stops[0] == 1 && leases.webCaptureOutstanding());
        leases.release(VoiceArbiter.Mode.WEB_CAPTURE, "page2");
        check(leases.webCaptureOutstanding());
        leases.release(VoiceArbiter.Mode.WEB_CAPTURE, "page1");
        check(!leases.webCaptureOutstanding() && leases.isRealtimeCallActive());
        check(!leases.acquireWebCapture("page1", stop));
        check(leases.acquireDictation("dict", false, stop) == VoiceArbiter.Result.BLOCKED_BY_REALTIME_CALL);
        check(stops[0] == 1 && leases.isRealtimeCallActive());
        leases.release(VoiceArbiter.Mode.REALTIME_CALL, "call");
        check(leases.acquireDictation("dict", false, stop) == VoiceArbiter.Result.GRANTED);
        check(!leases.acquireWebCapture("page1", stop));
        check(leases.acquireRealtimeCall("call2", stop) == VoiceArbiter.Result.GRANTED_STOPPED_PREVIOUS);
        leases.release(VoiceArbiter.Mode.DICTATION, "dict");
        leases.release(VoiceArbiter.Mode.REALTIME_CALL, "call");
        check(stops[0] == 2 && leases.isRealtimeCallActive());
        check(leases.ownsRealtimeCall("call2") && !leases.ownsRealtimeCall("call"));
        leases.release(VoiceArbiter.Mode.REALTIME_CALL, "call2");
        check(!leases.ownsRealtimeCall("call2"));
        check(leases.activeMode() == VoiceArbiter.Mode.NONE);
        check(leases.acquireDictation("panel", false, stop) == VoiceArbiter.Result.GRANTED);
        long first = leases.dictationEpoch("panel");
        check(first >= 0 && leases.dictationEpoch("other") < 0);
        check(!leases.acquireWebCapture("blocked", stop) && leases.acquisitionEpoch() == first);
        leases.release(VoiceArbiter.Mode.DICTATION, "panel");
        check(leases.acquisitionEpoch() == first && leases.dictationEpoch("panel") < 0);
        check(leases.acquireWebCapture("web", stop));
        leases.release(VoiceArbiter.Mode.WEB_CAPTURE, "web");
        check(leases.acquisitionEpoch() != first);
        leases.acquireDictation("panel", false, stop);
        long second = leases.dictationEpoch("panel");
        leases.acquireDictation("screen", false, stop);
        check(leases.dictationEpoch("panel") < 0 && leases.dictationEpoch("screen") > second);
        long screen = leases.acquisitionEpoch();
        leases.acquireRealtimeCall("call3", stop);
        leases.release(VoiceArbiter.Mode.REALTIME_CALL, "call3");
        check(leases.acquisitionEpoch() != screen && leases.activeMode() == VoiceArbiter.Mode.NONE);
        replyInterruptions();
        System.out.println("VoiceArbiterTest passed");
    }

    private static void replyInterruptions() {
        VoiceArbiter leases = new VoiceArbiter();
        int[] stops = {0};
        Runnable stop = () -> {
            stops[0]++;
            leases.release(VoiceArbiter.Mode.REPLY_PLAYBACK, "overlay");
        };
        leases.acquireDictation("other", false, null);
        check(!leases.acquirePlayback("overlay", stop));
        leases.release(VoiceArbiter.Mode.DICTATION, "other");
        leases.acquireDictation("overlay", false, null);
        check(leases.acquirePlayback("overlay", stop));
        check(leases.dictationEpoch("overlay") < 0);
        check(!leases.acquirePlayback("elsewhere", stop));
        check(leases.acquireRealtimeCall("talk", null) == VoiceArbiter.Result.GRANTED_STOPPED_PREVIOUS);
        check(stops[0] == 1 && leases.ownsRealtimeCall("talk"));
        check(!leases.acquirePlayback("overlay", stop));
        leases.release(VoiceArbiter.Mode.REALTIME_CALL, "talk");
        check(leases.acquirePlayback("overlay", stop));
        check(leases.acquireWebCapture("page", null) && stops[0] == 2);
        check(!leases.acquirePlayback("overlay", stop));
        leases.release(VoiceArbiter.Mode.WEB_CAPTURE, "page");
        check(leases.acquirePlayback("overlay", stop));
        check(leases.acquireDictation("sheet", false, null) == VoiceArbiter.Result.GRANTED_STOPPED_PREVIOUS);
        check(stops[0] == 3 && leases.isDictationActive());
        leases.release(VoiceArbiter.Mode.DICTATION, "sheet");
        check(leases.acquirePlayback("overlay", stop));
        leases.stopPlayback();
        leases.stopPlayback();
        check(stops[0] == 4 && leases.activeMode() == VoiceArbiter.Mode.NONE);
    }

    private static void check(boolean condition) {
        if (!condition) throw new AssertionError("unexpected capture ownership");
    }
}
