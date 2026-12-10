// Fake only the browser microphone. App tests can still use the real audio API.
export function fakeVoiceRecorder() {
  window.__notes = [];
  window.__tracks = [];
  const stream = { getTracks: () => [{ stop() { window.__tracks.push('stopped'); } }] };
  Object.defineProperty(navigator, 'mediaDevices', { configurable: true, value: {
    getUserMedia: async () => { window.__notes.push('permission'); return stream; },
  } });
  window.MediaRecorder = class {
    static isTypeSupported(type) { return type === 'audio/webm'; }
    constructor() { this.mimeType = 'audio/webm'; this.state = 'inactive'; this.listeners = {}; }
    addEventListener(name, fn) { this.listeners[name] = fn; }
    start() { this.state = 'recording'; }
    stop() {
      this.state = 'inactive';
      this.listeners.dataavailable({ data: new Blob(['voice'], { type: 'audio/webm' }) });
      this.listeners.stop();
    }
  };
}
