use super::{Recognition, RecordingPhase};

impl Recognition {
    // Report recording only after actual decoded PCM arrives. A stream-start
    // notification by itself is possible even when a waking mic sends no audio.
    pub(super) fn enqueue(&mut self, pcm: Vec<i16>) -> bool {
        if pcm.is_empty() || self.result.is_some() {
            return false;
        }
        let first = !self.received_audio;
        if first {
            self.received_audio = true;
            if let Some(owner) = &self.feedback {
                (owner.notify)(RecordingPhase::Recording);
            }
        }
        if let Some(mic) = &mut self.box_mic {
            if let Some(mixed) = mic.push(pcm) {
                self.send_chunk(mixed);
            }
        } else {
            self.send_chunk(pcm);
        }
        first
    }

    fn send_chunk(&mut self, pcm: Vec<i16>) {
        if let Some(audio) = &self.audio {
            if let Err(tokio::sync::mpsc::error::TrySendError::Full(_)) = audio.try_send(pcm) {
                self.interrupted = Some("语音处理积压超过限制。".into());
                self.audio.take();
                self.box_mic = None;
            }
        }
    }

    pub(super) fn end_audio(&mut self) {
        if let Some(mut mic) = self.box_mic.take() {
            while let Some(chunk) = mic.pop(true) {
                self.send_chunk(chunk);
            }
        }
        self.audio.take();
    }
}
