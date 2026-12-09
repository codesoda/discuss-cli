import { useEffect, useRef, useState, type ReactNode } from 'react';
import type { VerdictConfig, VerdictSelection } from './review-model';
import { Button } from './siteplane/components/button';
import { Dialog, DialogClose, DialogDescription, DialogFooter, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from './siteplane/components/dialog';
import { Textarea } from './siteplane/components/textarea';
import './review-dialogs.css';

export type ThemeMode = 'system' | 'light' | 'dark';

export interface ReviewPreferences {
  theme?: ThemeMode;
  cmdEnterToSend?: boolean;
  filesCollapsed?: boolean;
  foldSections?: boolean;
  editMode?: boolean;
  threadPaneWidth?: number;
}

interface DialogControl {
  open: boolean;
  onClose(): void;
  returnFocus?: () => HTMLElement | null;
}

export function SettingsDialog({ open, onClose, returnFocus, prefs, onChange, extraControls }: DialogControl & {
  prefs: ReviewPreferences;
  onChange(patch: Partial<ReviewPreferences>): void;
  extraControls?: ReactNode;
}) {
  return <Dialog open={open} onOpenChange={next => { if (!next) onClose(); }}>
    <DialogPopup size="sm" className="review-dialog" finalFocus={returnFocus} showCloseButton={false}>
      <DialogHeader><DialogTitle>Settings</DialogTitle></DialogHeader>
      <DialogPanel className="review-dialog-fields">
        <label className="review-dialog-setting">Theme
          <select value={prefs.theme ?? 'system'} onChange={event => onChange({ theme: event.currentTarget.value as ThemeMode })}>
            <option value="system">System</option><option value="light">Light</option><option value="dark">Dark</option>
          </select>
        </label>
        <label className="review-dialog-setting">
          <span>Use Command or Control + Enter to send</span>
          <input type="checkbox" checked={prefs.cmdEnterToSend !== false}
            onChange={event => onChange({ cmdEnterToSend: event.currentTarget.checked })} />
        </label>
        <label className="review-dialog-setting">
          <span>Allow headings to fold sections</span>
          <input type="checkbox" checked={prefs.foldSections !== false}
            onChange={event => onChange({ foldSections: event.currentTarget.checked })} />
        </label>
        {extraControls}
      </DialogPanel>
      <DialogFooter><DialogClose render={<Button type="button" />}>Close settings</DialogClose></DialogFooter>
    </DialogPopup>
  </Dialog>;
}

type VerdictOption = VerdictConfig['options'][number];

export function VerdictDialog({ open, onClose, returnFocus, config, onSubmit }: DialogControl & {
  config: VerdictConfig;
  onSubmit(verdict: VerdictSelection): Promise<void>;
}) {
  const [selected, setSelected] = useState('');
  const [hovered, setHovered] = useState('');
  const [focused, setFocused] = useState('');
  const [feedback, setFeedback] = useState('');
  const [validation, setValidation] = useState('');
  const [failure, setFailure] = useState<{ option: VerdictOption; message: string }>();
  const [submitting, setSubmitting] = useState('');
  const input = useRef<HTMLTextAreaElement>(null);
  const current = config.options.find(option => option.id === selected) ?? config.options[0];
  const labelOption = config.options.find(option => option.id === (hovered || focused)) ?? current;
  const compact = config.options.length <= 3;

  useEffect(() => {
    if (open) return;
    setSelected(''); setHovered(''); setFocused(''); setFeedback('');
    setValidation(''); setFailure(undefined);
  }, [open]);

  async function submit(option: VerdictOption) {
    if (submitting) return;
    setValidation('');
    setFailure(undefined);
    const text = feedback.trim();
    if (option.feedbackRequired && !text) {
      setValidation('Feedback is required for this option.');
      input.current?.focus();
      return;
    }
    setSubmitting(option.id);
    try {
      await onSubmit({ optionId: option.id, ...(text ? { feedback: text } : {}) });
      onClose();
    } catch (error) {
      setFailure({ option, message: error instanceof Error ? error.message : 'Could not finish review.' });
    } finally {
      setSubmitting('');
    }
  }

  if (!current || !labelOption) return null;
  return <Dialog open={open} onOpenChange={next => { if (!next && !submitting) onClose(); }}>
    <DialogPopup size="sm" className="review-dialog" initialFocus={input} finalFocus={returnFocus} showCloseButton={false}>
      <DialogHeader>
        <DialogTitle>Finish review</DialogTitle>
        <DialogDescription>{config.prompt || 'How should this review be closed out?'}</DialogDescription>
      </DialogHeader>
      <DialogPanel className="review-dialog-fields">
        <label htmlFor="review-verdict-feedback">Feedback ({labelOption.feedbackRequired ? 'required' : 'optional'})</label>
        <Textarea ref={input} id="review-verdict-feedback" value={feedback} rows={4}
          aria-invalid={validation ? true : undefined} aria-describedby={validation ? 'review-verdict-validation' : undefined}
          onChange={event => { setFeedback(event.currentTarget.value); setValidation(''); }} />
        {validation && <p id="review-verdict-validation" role="alert">{validation}</p>}
        {failure && <div role="alert">{failure.message} <Button type="button" variant="outline" onClick={() => void submit(failure.option)}>Retry</Button></div>}
      </DialogPanel>
      <DialogFooter className="review-verdict-actions">
        {compact ? config.options.map(option => <Button key={option.id} type="button" disabled={!!submitting}
          variant={option.style === 'negative' ? 'destructive' : option.style === 'neutral' ? 'outline' : 'default'}
          onFocus={() => setFocused(option.id)} onBlur={() => setFocused('')}
          onPointerEnter={() => setHovered(option.id)} onPointerLeave={() => setHovered('')}
          onClick={() => void submit(option)}>{submitting === option.id ? 'Sending…' : option.label}</Button>) : <>
          <select aria-label="Verdict" value={current.id} disabled={!!submitting}
            onChange={event => { setSelected(event.currentTarget.value); setValidation(''); }}>
            {config.options.map(option => <option key={option.id} value={option.id}>{option.label}</option>)}
          </select>
          <Button type="button" disabled={!!submitting} onClick={() => void submit(current)}>
            {submitting ? 'Sending…' : `Submit: ${current.label}`}
          </Button>
        </>}
        <DialogClose render={<Button type="button" variant="ghost" disabled={!!submitting} />}>Cancel</DialogClose>
      </DialogFooter>
    </DialogPopup>
  </Dialog>;
}
