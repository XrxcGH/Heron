import { useLayoutEffect, useRef } from 'react';

export type HelpTopic = 'keys' | 'about';

const KEYS: [string, string][] = [
  ['Ctrl+F', 'Search or run a command'],
  ['Up and Down', 'Move through the message list'],
  ['Page Up and Page Down', 'Move a screen at a time'],
  ['Home and End', 'Go to the first or last message'],
  ['Enter', 'Open the message'],
  ['Escape', 'Go back to the list, or close a menu'],
  ['Tab', 'Move between panes and controls'],
  ['Arrows on a divider', 'Resize a pane'],
];

export function HelpDialog({ topic, onClose }: { topic: HelpTopic; onClose(): void }) {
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
            {KEYS.map(([key, action]) => (
              <div key={key} style={{ display: 'contents' }}>
                <dt>{key}</dt>
                <dd>{action}</dd>
              </div>
            ))}
          </dl>
        ) : (
          <>
            <p>An open-source desktop email app, under the Apache License 2.0. This early build shows made-up mail and connects to nothing.</p>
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
