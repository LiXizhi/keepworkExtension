//! One physical press. The remote sets the timeline and is the only source
//! allowed to advance the speech stream, including its final partial chunk.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, Weak};

const RATE: usize = 16_000;

#[derive(Default)]
pub(crate) struct BoxPcm {
    samples: VecDeque<i16>,
    late: usize,
}

impl BoxPcm {
    // The box is pulled in bursts. Drop samples for time already covered by
    // remote-only audio, and abandon an overrun instead of shifting speech.
    pub(crate) fn push(&mut self, samples: &[i16]) -> bool {
        let skip = self.late.min(samples.len());
        self.late -= skip;
        if self.samples.len() + samples.len() - skip > RATE {
            return false;
        }
        self.samples.extend(&samples[skip..]);
        true
    }
}

pub(crate) struct BoxMicrophone {
    input: Weak<Mutex<BoxPcm>>,
    stop: Option<Box<dyn FnOnce() + Send + Sync>>,
    remote: VecDeque<Vec<i16>>,
    filter: Denoiser,
}

impl Drop for BoxMicrophone {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop();
        }
    }
}

impl BoxMicrophone {
    pub(crate) fn new(
        input: &Arc<Mutex<BoxPcm>>,
        stop: impl FnOnce() + Send + Sync + 'static,
    ) -> Self {
        Self {
            input: Arc::downgrade(input),
            stop: Some(Box::new(stop)),
            remote: VecDeque::new(),
            filter: Denoiser::default(),
        }
    }

    // Allow up to two 80 ms chunks of jitter for the 100 ms box pull cycle.
    // Never wait on the network in the Bluetooth event loop.
    pub(crate) fn push(&mut self, pcm: Vec<i16>) -> Option<Vec<i16>> {
        self.remote.push_back(pcm);
        self.pop(false)
    }

    pub(super) fn pop(&mut self, flush: bool) -> Option<Vec<i16>> {
        let count = self.remote.front()?.len();
        let Some(source) = self.input.upgrade() else {
            return self.remote.pop_front();
        };
        let mut input = source.lock().unwrap();
        if !flush && self.remote.len() <= 2 && input.samples.len() < count {
            return None;
        }
        let mut pcm = self.remote.pop_front()?;
        let shared = count.min(input.samples.len());
        input.late += count - shared;
        // Keep the near-field mic dominant. Widen before weighting full-scale PCM.
        for (remote, far) in pcm.iter_mut().zip(input.samples.drain(..shared)) {
            *remote = ((2 * i32::from(*remote) + i32::from(far)) / 3) as i16;
        }
        drop(input);
        self.filter.process(&mut pcm[..shared]);
        if shared < count {
            self.filter = Denoiser::default();
        }
        Some(pcm)
    }
}

#[derive(Default)]
struct Denoiser {
    previous: f32,
    high_pass: f32,
    gain: f32,
}

impl Denoiser {
    // Stateful ~90 Hz high-pass, then a soft noise gate on 10 ms RMS.
    // Smooth attack/release to avoid clicks and retain quiet consonants.
    fn process(&mut self, samples: &mut [i16]) {
        for frame in samples.chunks_mut(RATE / 100) {
            let mut power = 0.0;
            for sample in frame.iter_mut() {
                let value = f32::from(*sample);
                self.high_pass = 0.966 * (self.high_pass + value - self.previous);
                self.previous = value;
                power += self.high_pass * self.high_pass;
                *sample = self.high_pass.round() as i16;
            }
            let rms = (power / frame.len() as f32).sqrt();
            let target = (rms / 240.0).clamp(0.12, 1.0);
            for sample in frame {
                let speed = if target > self.gain { 0.08 } else { 0.002 };
                self.gain += speed * (target - self.gain);
                *sample = (f32::from(*sample) * self.gain).round() as i16;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_precedes_denoising_and_survives_full_scale_input() {
        let source = Arc::new(Mutex::new(BoxPcm::default()));
        let mut mic = BoxMicrophone::new(&source, || {});
        let alternating = |level: i16| [level, -level].repeat(640);
        // Different input levels cancel exactly at the 2:1 mix ratio.
        assert!(source.lock().unwrap().push(&alternating(-200)));
        assert_eq!(mic.push(alternating(100)).unwrap(), vec![0; 1280]);
        assert!(source.lock().unwrap().push(&alternating(48)));
        let noise = mic.push(alternating(48)).unwrap();
        assert!(noise.iter().all(|v| v.unsigned_abs() < 15));
        assert!(source.lock().unwrap().push(&alternating(i16::MAX)));
        let loud = mic.push(alternating(i16::MAX)).unwrap();
        assert!(loud[1200] > 30_000 && loud[1201] < -30_000);
        assert!(source.lock().unwrap().push(&[3000; 1280]));
        let dc = mic.push(vec![3000; 1280]).unwrap();
        assert!(dc[1200..].iter().all(|v| v.unsigned_abs() < 2));
    }

    #[test]
    fn jitter_is_bounded_late_frames_are_skipped_and_disconnect_preserves_remote_audio() {
        let source = Arc::new(Mutex::new(BoxPcm::default()));
        let mut mic = BoxMicrophone::new(&source, || {});
        assert!(!source.lock().unwrap().push(&vec![1; RATE + 1]));
        assert!(mic.push(vec![123; 1280]).is_none());
        assert!(mic.push(vec![0; 1280]).is_none());
        assert_eq!(mic.push(vec![456; 1280]).unwrap(), vec![123; 1280]);
        assert!(source.lock().unwrap().push(&[9000; 1280]));
        assert!(source.lock().unwrap().push(&[0; 1280]));
        assert_eq!(mic.pop(false).unwrap(), vec![0; 1280]);
        drop(source);
        assert_eq!(mic.pop(false).unwrap(), vec![456; 1280]);
        assert_eq!(mic.push(vec![1, 2, 3]).unwrap(), [1, 2, 3]);
        assert!(mic.pop(true).is_none());
    }
}
