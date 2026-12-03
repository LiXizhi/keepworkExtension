// Isolated WebView2 media instrumentation. No physical capture device is opened.
(() => {
  window.__VOICE_SMOKE_INIT__ = location.href;
  const state = { requests: 0, created: 0, stopped: 0, closed: 0, frames: 0, errors: [], ipc: [] };
  window.__VOICE_SMOKE_MEDIA__ = state;
  const invoke = window.__TAURI_INTERNALS__?.invoke;
  if (typeof invoke === 'function') {
    window.__TAURI_INTERNALS__.invoke = function(command, args, options) {
      if (command !== 'desktop_pet_audio_event') return invoke.call(this, command, args, options);
      const call = { type: args?.event?.type, id: args?.id, result: 'pending' };
      state.ipc.push(call);
      return invoke.call(this, command, args, options).then(result => {
        call.result = result;
        return result;
      }, error => {
        call.result = String(error);
        throw error;
      });
    };
  }
  addEventListener('aichat-desktop:pet-audio-command', event => {
    state.ipc.push({ command: event.detail });
  });
  const contexts = new Set();
  window.__VOICE_SMOKE_PUMP__ = () => {
    for (const context of contexts) {
      context.processor?.onaudioprocess?.({ inputBuffer: { getChannelData: () => new Float32Array(64).fill(0.1) } });
    }
    state.frames++;
  };
  Object.defineProperty(navigator, 'mediaDevices', { configurable: true, value: {
    async getUserMedia(constraints) {
      state.requests++;
      if (!constraints.audio) throw new Error('fixture requires audio');
      const track = {
        readyState: 'live', listeners: new Map(),
        addEventListener(name, callback) { this.listeners.set(name, callback); },
        stop() { if (this.readyState === 'ended') return; this.readyState = 'ended'; state.stopped++; }
      };
      state.created++;
      return { getTracks: () => [track] };
    }
  }});
  class FakeAudioContext {
    constructor() {
      this.state = 'suspended'; this.sampleRate = 16000; this.destination = {};
      contexts.add(this);
    }
    async resume() { this.state = 'running'; }
    async close() { if (this.state === 'closed') return; this.state = 'closed'; contexts.delete(this); state.closed++; }
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    createScriptProcessor() { this.processor = { onaudioprocess: null, connect() {}, disconnect() {} }; return this.processor; }
    createGain() { return { gain: { value: 1 }, connect() {}, disconnect() {} }; }
  }
  Object.defineProperty(window, 'AudioContext', { configurable: true, value: FakeAudioContext });
  addEventListener('error', event => state.errors.push(String(event.message)));
  addEventListener('unhandledrejection', event => state.errors.push(String(event.reason)));
})();
