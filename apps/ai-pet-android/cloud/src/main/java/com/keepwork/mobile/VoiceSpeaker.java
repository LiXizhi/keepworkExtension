package com.keepwork.mobile;

import android.media.AudioDeviceCallback;
import android.media.AudioDeviceInfo;
import android.media.AudioManager;
import android.media.AudioTrack;
import android.os.Handler;

/** A per-player preference, never a system-wide speakerphone or stream volume change. */
final class VoiceSpeaker {
    static final String PREF = "v5-speaker-boost";
    private final SpeakerBoost gain = new SpeakerBoost();
    private volatile AudioTrack preferred;
    private AudioDeviceCallback devices;
    private AudioManager manager;

    // Only the serial player worker calls attach and write. A device may close on any thread.
    synchronized void attach(AudioTrack track, AudioManager audio, Handler handler) {
        gain.reset();
        if (audio == null || devices != null) return;
        AudioDeviceCallback listener = new AudioDeviceCallback() {
            @Override public void onAudioDevicesAdded(AudioDeviceInfo[] added) {
                // Also called with the initial inventory. Never switch back automatically
                // when a private route disconnects. The next call will re-evaluate.
                for (AudioDeviceInfo device : added) {
                    if (device.isSink() && !builtIn(device)) { detach(track); return; }
                }
            }
        };
        try {
            audio.registerAudioDeviceCallback(listener, handler);
            devices = listener;
            manager = audio;
            preferred = track;
            AudioDeviceInfo speaker = null;
            for (AudioDeviceInfo device : audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)) {
                if (!builtIn(device)) { detach(track); return; }
                if (device.getType() == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER) speaker = device;
            }
            if (speaker == null || !track.setPreferredDevice(speaker)) detach(track);
        } catch (RuntimeException unavailable) {
            detach(track);
        }
    }

    private static boolean builtIn(AudioDeviceInfo d) {
        return d.getType() == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER
                || d.getType() == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE
                || d.getType() == AudioDeviceInfo.TYPE_TELEPHONY
                || (android.os.Build.VERSION.SDK_INT >= 30
                    && d.getType() == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER_SAFE);
    }

    synchronized void detach(AudioTrack track) {
        if (track != preferred) return;
        preferred = null;
        try { track.setPreferredDevice(null); } catch (RuntimeException ignored) {}
        try { manager.unregisterAudioDeviceCallback(devices); } catch (RuntimeException ignored) {}
        devices = null;
        manager = null;
    }

    boolean onSpeaker(AudioTrack track) {
        if (track == null || track != preferred) return false;
        try {
            AudioDeviceInfo route = track.getRoutedDevice();
            return route != null && route.getType() == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER;
        } catch (RuntimeException unavailable) {
            return false;
        }
    }

    int prime(AudioTrack track, byte[] pcm) {
        // The enhanced path needs the actual route, available only after play().
        if (preferred == track) return 0;
        // One non-blocking call before play(). Give the track up to a full
        // relay chunk without waiting for new PCM or enabling speaker boost.
        // The worker continues at the accepted offset even on a short write.
        int bytes = Math.min(pcm.length, 24 * 2 * 250);
        try {
            return Math.max(0, track.write(pcm, 0, bytes, AudioTrack.WRITE_NON_BLOCKING));
        } catch (RuntimeException unsupported) { return 0; }
    }

    int write(AudioTrack track, byte[] pcm, int offset, int bytes) {
        if (!onSpeaker(track)) {
            gain.reset();
            return track.write(pcm, offset, bytes);
        }
        byte[] output = gain.prepare(pcm, offset, bytes);
        if (preferred != track) {
            gain.reset();
            return track.write(pcm, offset, bytes);
        }
        int written = track.write(output, 0, bytes);
        if (written > 0 && (written & 1) == 0) gain.accepted(written);
        return written;
    }
}
