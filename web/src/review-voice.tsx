import { useEffect, useRef, useState, type ReactNode } from 'react';
import { Button } from './siteplane/components/button';
import type { DocumentAnchor } from './review-document';
import './review-voice.css';

const HOLD_MS = 250;
const MIN_MS = 400;
const AUDIO_TYPES = ['audio/webm', 'audio/ogg', 'audio/mp4'];

type VoiceAnchor = DocumentAnchor;
type VoiceOptions = {
  voiceNotesEnabled?: boolean;
  sharedSession?: boolean;
  complete: boolean;
  fileId: string;
  fileKind: 'markdown' | 'diff' | 'image' | 'html';
  sourceVersion: number;
  /** Return an anchor only for an eligible document block, not controls or links. */
  getHoveredAnchor(target: Element): VoiceAnchor | null;
  /** Called only after a successful upload in the same file and source version. */
  onRecorded(anchor: VoiceAnchor, audioId: string, text: string): void | Promise<void>;
};

type Hold = {
  anchor: VoiceAnchor;
  fileId: string;
  sourceVersion: number;
  fileKind: VoiceOptions['fileKind'];
  input: 'pointer' | 'key' | 'button-key';
  pointerId?: number;
  x?: number;
  y?: number;
  timer?: ReturnType<typeof setTimeout>;
  recorder?: MediaRecorder;
  stream?: MediaStream;
  chunks: Blob[];
  startedAt?: number;
  duration?: number;
  released: boolean;
  cancelled: boolean;
};

function supported(): boolean {
  return typeof MediaRecorder !== 'undefined' && !!navigator.mediaDevices?.getUserMedia;
}

function mimeType(): string | undefined {
  return AUDIO_TYPES.find(type => MediaRecorder.isTypeSupported(type));
}

/** Local-only, gesture-driven recorder. Mount its control near the document toolbar. */
export function useReviewVoice(options: VoiceOptions): { control: ReactNode; status: string } {
  const latest = useRef(options);
  latest.current = options;
  const hold = useRef<Hold | null>(null);
  const hovered = useRef<VoiceAnchor | null>(null);
  const lastAnchor = useRef<VoiceAnchor | null>(null);
  const suppressClick = useRef<number | undefined>(undefined);
  const statusTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const [status, setStatus] = useState('');
  const eligible = options.voiceNotesEnabled === true && options.sharedSession !== true
    && !options.complete && (options.fileKind === 'markdown' || options.fileKind === 'diff') && supported();
  const eligibleRef = useRef(eligible);
  eligibleRef.current = eligible;

  function announce(message: string, timeout = 0) {
    clearTimeout(statusTimer.current);
    setStatus(message);
    if (timeout) statusTimer.current = setTimeout(() => setStatus(''), timeout);
  }

  function valid(item: Hold): boolean {
    const current = latest.current;
    return eligibleRef.current && current.fileId === item.fileId && current.fileKind === item.fileKind
      && current.sourceVersion === item.sourceVersion;
  }

  function releaseTracks(item: Hold) {
    item.stream?.getTracks().forEach(track => track.stop());
    item.stream = undefined;
  }

  function cancel(item: Hold, message = '') {
    item.cancelled = true;
    item.released = true;
    clearTimeout(item.timer);
    if (hold.current === item) hold.current = null;
    if (item.recorder?.state !== 'inactive') item.recorder?.stop();
    releaseTracks(item);
    if (message) announce(message, 1500);
  }

  async function upload(item: Hold) {
    try {
      if (!valid(item) || item.cancelled) return;
      if ((item.duration ?? 0) < MIN_MS || !item.chunks.length) { announce('Voice note too short', 1800); return; }
      const type = item.recorder?.mimeType.split(';')[0] || item.chunks[0].type.split(';')[0];
      if (!AUDIO_TYPES.includes(type)) { announce('Recording format is not supported', 3000); return; }
      announce('Saving voice note…');
      const response = await fetch('/api/audio', {
        method: 'POST', headers: { 'Content-Type': type, Accept: 'application/json' },
        body: new Blob(item.chunks, { type }),
      });
      if (!response.ok) throw new Error(`Audio upload failed (${response.status})`);
      const result: unknown = await response.json();
      if (!result || typeof result !== 'object' || !('audioId' in result) || typeof result.audioId !== 'string') {
        throw new Error('Audio upload did not return an audio ID');
      }
      if (!valid(item) || item.cancelled) return;
      const seconds = Math.max(1, Math.round((item.duration ?? 0) / 1000));
      const transcript = 'transcript' in result && typeof result.transcript === 'string' ? result.transcript : '';
      await latest.current.onRecorded(item.anchor, result.audioId, transcript || `🎤 Voice note (${seconds}s)`);
      if (valid(item)) announce('Voice note saved', 1800);
    } catch (error) {
      if (valid(item) && !item.cancelled) announce(error instanceof Error ? `Could not save voice note: ${error.message}` : 'Could not save voice note', 4000);
    } finally {
      if (hold.current === item) hold.current = null;
    }
  }

  async function start(item: Hold) {
    if (hold.current !== item || !valid(item)) return;
    announce('Waiting for microphone…');
    try {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      item.stream = stream;
      if (hold.current !== item || item.released || item.cancelled || !valid(item)) {
        releaseTracks(item);
        if (hold.current === item) hold.current = null;
        return;
      }
      const type = mimeType();
      if (!type) throw new Error('Recording format is not supported');
      const recorder = new MediaRecorder(stream, { mimeType: type });
      item.recorder = recorder;
      recorder.addEventListener('dataavailable', event => { if (event.data.size) item.chunks.push(event.data); });
      recorder.addEventListener('error', () => cancel(item, 'Recording failed'));
      recorder.addEventListener('stop', () => {
        releaseTracks(item);
        if (!item.cancelled) void upload(item);
      });
      item.startedAt = performance.now();
      recorder.start();
      announce('Recording… release to save; Escape to cancel');
    } catch (error) {
      if (hold.current !== item || item.cancelled) return;
      cancel(item, error instanceof DOMException && error.name === 'NotAllowedError'
        ? 'Microphone permission denied' : 'Microphone or recording unavailable');
    }
  }

  function begin(anchor: VoiceAnchor, input: Hold['input'], event?: PointerEvent, delay = 0) {
    if (!eligibleRef.current || hold.current) return;
    const item: Hold = { anchor: { ...anchor }, fileId: latest.current.fileId,
      sourceVersion: latest.current.sourceVersion, fileKind: latest.current.fileKind,
      input, pointerId: event?.pointerId,
      x: event?.clientX, y: event?.clientY, chunks: [], released: false, cancelled: false };
    hold.current = item;
    if (delay) item.timer = setTimeout(() => { item.timer = undefined; void start(item); }, delay);
    else void start(item);
  }

  function finish(item: Hold) {
    item.released = true;
    clearTimeout(item.timer);
    if (item.timer) { hold.current = null; return; }
    if (item.recorder?.state === 'recording') {
      item.duration = performance.now() - (item.startedAt ?? performance.now());
      item.recorder.stop();
    } else if (!item.recorder) {
      // Permission dialog is still open. A later grant must release the stream without recording.
      hold.current = null;
      announce('Released before recording started', 1800);
    }
  }

  useEffect(() => {
    hovered.current = null;
    lastAnchor.current = null;
    if (hold.current && !valid(hold.current)) cancel(hold.current);
    if (!eligible) {
      clearTimeout(statusTimer.current);
      setStatus('');
    }
  }, [eligible, options.fileId, options.fileKind, options.sourceVersion]);

  useEffect(() => {
    function pointerMove(event: PointerEvent) {
      const item = hold.current;
      if (item?.input === 'pointer' && item.pointerId === event.pointerId && item.timer
        && Math.hypot(event.clientX - (item.x ?? 0), event.clientY - (item.y ?? 0)) > 4) cancel(item);
      if (eligibleRef.current && !item && event.target instanceof Element) {
        hovered.current = latest.current.getHoveredAnchor(event.target);
        if (hovered.current) lastAnchor.current = hovered.current;
      }
    }
    function pointerDown(event: PointerEvent) {
      // If the preceding release did not generate a click, don't consume this one.
      suppressClick.current = undefined;
      if (!eligibleRef.current || event.pointerType === 'touch' || event.button !== 0 || !event.isPrimary
        || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey || !(event.target instanceof Element)
        || event.target.closest('a, button, input, textarea, select, audio, summary, [contenteditable="true"]')
        || window.getSelection()?.toString().trim()) return;
      const anchor = latest.current.getHoveredAnchor(event.target);
      if (anchor) begin(anchor, 'pointer', event, HOLD_MS);
    }
    function pointerUp(event: PointerEvent) {
      const item = hold.current;
      if (!item || item.input !== 'pointer' || item.pointerId !== event.pointerId) return;
      if (!item.timer) suppressClick.current = event.pointerId;
      finish(item);
    }
    function pointerCancel(event: PointerEvent) {
      const item = hold.current;
      if (item?.input === 'pointer' && item.pointerId === event.pointerId) cancel(item, 'Voice note cancelled');
    }
    function click(event: MouseEvent) {
      if (suppressClick.current === undefined || !event.detail) return;
      if ('pointerId' in event && event.pointerId !== suppressClick.current) return;
      suppressClick.current = undefined;
      event.preventDefault();
      event.stopImmediatePropagation();
    }
    function keyDown(event: KeyboardEvent) {
      if (event.key === 'Escape' && hold.current) {
        event.preventDefault();
        event.stopImmediatePropagation();
        cancel(hold.current, 'Voice note cancelled');
      } else if (event.key.toLowerCase() === 'v' && !event.repeat && !event.metaKey && !event.ctrlKey && !event.altKey
        && !event.shiftKey && eligibleRef.current && hovered.current && !(event.target instanceof Element &&
          event.target.closest('input, textarea, select, button, [contenteditable="true"]'))
        && !window.getSelection()?.toString().trim()) {
        event.preventDefault();
        begin(hovered.current, 'key');
      }
    }
    function keyUp(event: KeyboardEvent) {
      const item = hold.current;
      if (event.key.toLowerCase() === 'v' && item?.input === 'key') { event.preventDefault(); finish(item); }
    }
    function blur() { if (hold.current) cancel(hold.current, 'Voice note cancelled'); }
    document.addEventListener('pointermove', pointerMove, true);
    document.addEventListener('pointerdown', pointerDown, true);
    document.addEventListener('pointerup', pointerUp, true);
    document.addEventListener('pointercancel', pointerCancel, true);
    document.addEventListener('click', click, true);
    document.addEventListener('keydown', keyDown, true);
    document.addEventListener('keyup', keyUp, true);
    window.addEventListener('blur', blur);
    return () => {
      document.removeEventListener('pointermove', pointerMove, true);
      document.removeEventListener('pointerdown', pointerDown, true);
      document.removeEventListener('pointerup', pointerUp, true);
      document.removeEventListener('pointercancel', pointerCancel, true);
      document.removeEventListener('click', click, true);
      document.removeEventListener('keydown', keyDown, true);
      document.removeEventListener('keyup', keyUp, true);
      window.removeEventListener('blur', blur);
      if (hold.current) cancel(hold.current);
      clearTimeout(statusTimer.current);
    };
  }, []);

  const control = eligible ? <div className="review-voice">
    <Button type="button" size="sm" className="review-voice-button"
      aria-label="Hold to record a voice note on the hovered document block"
      onPointerDown={event => {
        if (event.button !== 0 || !event.isPrimary || !lastAnchor.current) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        begin(lastAnchor.current, 'pointer', event.nativeEvent);
      }}
      onPointerUp={event => {
        const item = hold.current;
        if (item?.input === 'pointer' && item.pointerId === event.pointerId) finish(item);
      }}
      onPointerCancel={() => { if (hold.current) cancel(hold.current, 'Voice note cancelled'); }}
      onKeyDown={event => {
        if ((event.key === ' ' || event.key === 'Enter') && !event.repeat && lastAnchor.current) {
          event.preventDefault();
          begin(lastAnchor.current, 'button-key');
        }
      }}
      onKeyUp={event => {
        if (event.key === ' ' || event.key === 'Enter') {
          const item = hold.current;
          if (item?.input === 'button-key') { event.preventDefault(); finish(item); }
        }
      }}
      onClick={event => event.preventDefault()}>
      Hold to record
    </Button>
    <span className="review-voice-status" role="status" aria-live="polite">{status || 'Hover a block, then hold V or this button'}</span>
  </div> : null;
  return { control, status };
}
