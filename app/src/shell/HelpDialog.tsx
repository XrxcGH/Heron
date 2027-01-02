import { useLayoutEffect, useRef } from 'react';
// The version that the installer and the updater use.
import { version } from '../../src-tauri/tauri.conf.json';

export type HelpTopic = 'keys' | 'about';

const KEYS: [string, string][] = [
  ['Ctrl+F', 'Search or run a command'],
  ['Ctrl+F in the reading pane', 'Find in this conversation'],
  ['Ctrl+Plus, Ctrl+Minus, and Ctrl+0 in the reading pane', 'Make the message larger or smaller, or reset it'],
  ['Up and Down', 'Move through the message list'],
  ['Page Up and Page Down', 'Move a screen at a time'],
  ['Home and End', 'Go to the first or last conversation'],
  ['Enter', 'Open the conversation'],
  ['Escape', 'Go back to the list, or close a menu'],
  ['Tab', 'Move between panes and controls'],
  ['Arrows on a divider', 'Resize a pane'],
];

type Props = { topic: HelpTopic; /** Whether the sample mail shows. `null` when the accounts could not be read. */ sample: boolean | 'opening' | null; /** Whether this build updates itself. */ updates: boolean; onClose(): void };

export function HelpDialog({ topic, sample, updates, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const close = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    const element = dialog.current!;
    const before = document.activeElement as HTMLElement | null;
    element.showModal();
    close.current!.focus();
    return () => {
      element.close();
      before?.focus();
    };
  }, []);
  return (
    <dialog ref={dialog} aria-labelledby="help-title" onCancel={onClose}>
      <h2 id="help-title">{topic === 'keys' ? 'Keyboard shortcuts' : 'About Heron'}</h2>
      <div className="dialog-body" role="group" aria-labelledby="help-title" tabIndex={0}>
        {topic === 'keys' ? (
          <dl>
            {[...KEYS, ...(sample !== false ? [] : [['F5', 'Check for new mail'] as const])].map(([key, action]) => (
              <div key={key} style={{ display: 'contents' }}>
                <dt>{key}</dt>
                <dd>{action}</dd>
              </div>
            ))}
          </dl>
        ) : (
          <>
            <p>An open-source desktop email app, under the Apache License 2.0.</p>
            <p>{sample === null ? 'Heron could not read your accounts.' : sample === 'opening' ? 'Heron is opening your mail.' : sample ? 'Sample mail. Heron is not connected to any account.' : 'Heron gets your mail from the servers of your accounts.'}</p>
            {updates && <p>Heron looks for updates on GitHub by itself, unless you choose Never check in Settings.</p>}
            <p>Version {version}</p>
            <p>The Atkinson Hyperlegible Next typeface is under the SIL Open Font License 1.1.</p>
            <p>The licenses of everything in the app are in the folder where Heron is installed.</p>
          </>
        )}
      </div>
      <button ref={close} type="button" className="btn" onClick={onClose}>
        Close
      </button>
    </dialog>
  );
}
