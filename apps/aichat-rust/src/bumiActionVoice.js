// Runs in the retained AIChat main document, alongside its SpeechRTC client.
// Only the four fixed phrases can be synthesized. Native code owns the ticket,
// the audio lease and the deadline, including across navigation or disconnect.
export function createBumiActionVoice(send) {
  const phrases = new Map([
    ["wave", "你好呀！"], ["handshake", "很高兴认识你！"],
    ["cheer", "你很棒！"], ["dance", "一起跳舞吧！"],
  ]);
  const clips = new Map();
  let cachedVoice;
  let active;

  function selectedVoice() {
    // Match AIChat global_settings.js, including the default on a fresh profile.
    const fallback = "zh_female_tianmeiyueyue_moon_bigtts";
    let settings;
    try {
      settings = JSON.parse(window.localStorage.getItem("aichat_app_settings") || "{}");
    } catch {
      return fallback;
    }
    const voice = settings?.readAloudVoice || fallback;
    if (voice === "system" || voice === fallback) return voice;
    const supported = window.keepwork?.speech?.getSupportedVoices?.();
    return Array.isArray(supported) && supported.some(item => item?.id === voice && item.name) ? voice : fallback;
  }

  async function synthesize(voiceType, text) {
    const session = window.keepwork.speechRTC.createSession({
      voiceType, autoPlay: false, audioFormat: "pcm", sampleRate: 16000,
    });
    const bytes = new Uint8Array(5 * 16000 * 2);
    let length = 0;
    let invalid = false;
    function append(chunk) {
      const data = chunk?.bytes instanceof ArrayBuffer ? new Uint8Array(chunk.bytes) : chunk?.bytes;
      if (chunk?.format !== "pcm" || Number(chunk.sampleRate) !== 16000 ||
          !ArrayBuffer.isView(data) || data.BYTES_PER_ELEMENT !== 1 ||
          !data.byteLength || data.byteLength > bytes.length - length) {
        invalid = true;
        return;
      }
      bytes.set(data, length);
      length += data.byteLength;
    }
    let timer;
    const cancelled = new Promise(resolve => {
      active = () => resolve(false);
      timer = setTimeout(active, 1900);
    });
    const cancel = active;
    try {
      session.on("audioChunk", append);
      const done = session.synthesize(text, { voiceType, close: false })
        .then(result => !result?.status || result.status === "finished");
      if (!await Promise.race([done, cancelled]) || invalid || !length || length % 2) return;
      const pcm = new DataView(bytes.buffer, 0, length);
      return Array.from({ length: length / 2 }, (_, i) => pcm.getInt16(i * 2, true));
    } finally {
      clearTimeout(timer);
      if (active === cancel) active = undefined;
      session.off?.("audioChunk", append);
      void Promise.resolve(session.interrupt?.({ timeout: 1500 })).catch(() => {});
    }
  }

  window.addEventListener("pagehide", () => active?.(), { once: true });
  return async function play({ sessionId, action } = {}) {
    if (!phrases.has(action) || typeof sessionId !== "string" || !sessionId) return;
    active?.();
    const voice = selectedVoice();
    if (voice !== cachedVoice) {
      clips.clear();
      cachedVoice = voice;
    }
    // System speech has no PCM output for the box.
    if (voice === "system" || !window.keepwork?.speechRTC?.createSession) return;
    let samples = clips.get(action);
    if (!samples) {
      samples = await synthesize(voice, phrases.get(action));
      if (!samples || voice !== cachedVoice || voice !== selectedVoice()) return;
      clips.set(action, samples);
    }
    await send({ operation: "actionCue", sessionId, samples });
  };
}
