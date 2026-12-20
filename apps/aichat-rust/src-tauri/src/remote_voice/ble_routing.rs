use super::*;
use crate::remote_voice::bumi_speech::{is_addressed_command, needs_motion_feedback, is_stop};

const NO_ROBOT_CAPTURE: &str = "本次录音没有可用的 Bumi 遥控连接，请检查连接后重试。";

impl RemoteVoice {
    pub(super) async fn deliver_desktop_speech(
        &self,
        generation: u64,
        owner: Option<&RecordingFeedback>,
        text: &str,
    ) {
        if self
            .deliver_recognition(generation, owner, text, true)
            .await
            && self.recording_window(owner).is_some()
            && needs_motion_feedback(text)
        {
            self.report_bumi_step_error(
                generation,
                "这次录音已写入草稿。请确认 Bumi 已连接，并已启用小米遥控器的机器人口令。",
            );
        }
    }

    pub(super) fn finish_bumi_speech(
        &self,
        generation: u64,
        deliver: &super::super::BumiDelivery,
        addressed_motion: bool,
        result: Result<String, RecognitionError>,
    ) {
        let (state, error) = deliver_bumi_result(deliver, result);
        self.update(generation, state, &error, None);
        if addressed_motion && state != "ready" {
            let detail = if error.starts_with("无法确认语音") {
                "无法确认录音与方向键来自同一只 RC003。请核对已连接的遥控器。"
            } else {
                "Bumi 遥控连接未接受本次行走口令。请确认遥控已就绪后重新按住语音键。"
            };
            self.report_bumi_step_error(generation, detail);
        }
    }
}

impl Recognition {
    pub(super) fn start(
        service: &RemoteVoice,
        destination: &VoiceTarget,
        prepared: Option<RecordingTarget>,
        editor_target: impl FnOnce() -> RecordingTarget,
        cancel: watch::Receiver<bool>,
        speech: std::sync::Arc<asr::SpeechConnection>,
    ) -> Self {
        let mut mixed_focus = None;
        let target = match destination {
            VoiceTarget::ChatAndBumi(None) => {
                // The robot capture is unavailable. Gate ASR on the bound
                // editor's focus acknowledgement just as ordinary dictation does.
                mixed_focus = Some(Ok(None));
                prepared.unwrap_or(Ok(None)).and_then(|owner| {
                    owner
                        .filter(|o| {
                            o.focus.is_some() && service.recording_window(Some(o)).is_some()
                        })
                        .map(Some)
                        .ok_or_else(|| "请打开聊天或桌宠输入框，再重新录音。".into())
                })
            }
            VoiceTarget::ChatAndBumi(Some(_)) => {
                // A robot press remains valid across desktop focus changes. Keep
                // the original editor acknowledgement exclusively for dictation.
                let bound = prepared
                    .and_then(Result::ok)
                    .flatten()
                    .and_then(|mut owner| {
                        let window = service.recording_window(Some(&owner))?;
                        let ack = owner.focus.take()?;
                        let notify = std::mem::replace(&mut owner.notify, Box::new(|_| {}));
                        owner.notify = Box::new(move |phase| {
                            if window.current() || matches!(phase, RecordingPhase::End) {
                                notify(phase);
                            }
                        });
                        Some((owner, ack))
                    });
                match bound {
                    Some((owner, ack)) => {
                        mixed_focus = Some(Ok(Some(ack)));
                        Ok(Some(owner))
                    }
                    None => {
                        mixed_focus = Some(Err("请打开聊天或桌宠输入框，再重新录音。".into()));
                        Ok(None)
                    }
                }
            }
            VoiceTarget::Bumi(_) | VoiceTarget::Blocked => Ok(None),
            VoiceTarget::Desktop => prepared.unwrap_or_else(editor_target),
        };
        let mut window = if matches!(destination, VoiceTarget::ChatAndBumi(Some(_))) {
            None
        } else {
            target
                .as_ref()
                .ok()
                .and_then(|o| service.recording_window(o.as_ref()))
        };
        // Pet recordings have their own phase events. Dictation and explicit
        // robot commands must never acquire a conversational listening cue.
        if matches!(destination, VoiceTarget::Desktop) && service.auto_send_after_hold() {
            if let Some(main) = window.as_mut().filter(|w| w.expected.foreground) {
                main.on_audio = service.main_listening.get().cloned();
            }
        }
        let mut job = Self::with_window(target, window, move |pcm, preview| {
            Box::pin(async move { speech.transcribe(pcm, cancel, preview).await })
        });
        job.bumi = destination.bumi_delivery();
        job.mixed_focus = mixed_focus;
        job
    }

    // true means the mixed press is finished. Only a complete, addressed command
    // or standalone stop can proceed to the original robot delivery callback.
    pub(super) async fn finish_mixed(
        &mut self,
        service: &RemoteVoice,
        generation: u64,
        result: &Result<String, RecognitionError>,
    ) -> bool {
        let Some(focus) = self.mixed_focus.take() else {
            return false;
        };
        match result {
            Ok(text) if is_addressed_command(text) || is_stop(text) => {
                if self.bumi.is_some() {
                    return false;
                }
                service.update(generation, "input-blocked", NO_ROBOT_CAPTURE, None);
                if needs_motion_feedback(text) {
                    service.report_bumi_step_error(generation, NO_ROBOT_CAPTURE);
                }
            }
            Ok(text) if text.trim().is_empty() => {
                service.update(generation, "no-speech", "没有识别到语音文字。", None)
            }
            Ok(text) => {
                let owner = self.feedback.as_deref();
                if !service.input_target_current(generation, owner) {
                    service.update(
                        generation,
                        "input-blocked",
                        "输入窗口已切换，请在目标输入框重新录音。",
                        None,
                    );
                    return true;
                }
                match confirm_composer(focus, service.recording_window(owner)).await {
                    Ok(()) => {
                        service
                            .deliver_text(generation, owner, text, false, false)
                            .await;
                    }
                    Err(RecognitionError::Focus(error)) => {
                        service.update(generation, "input-blocked", &error, None)
                    }
                    Err(_) => unreachable!("composer acknowledgement only reports focus errors"),
                }
            }
            Err(RecognitionError::Cloud(error)) => {
                service.update(generation, "cloud-error", error, None)
            }
            Err(RecognitionError::Focus(error)) => {
                service.update(generation, "input-blocked", error, None)
            }
            Err(RecognitionError::Partial(_, _)) => service.update(
                generation,
                "cloud-error",
                "语音识别不完整，请重新录音。",
                None,
            ),
        }
        true
    }
}
