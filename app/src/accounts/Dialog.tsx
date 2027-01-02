import { useId, useLayoutEffect, useRef, type ReactNode } from 'react';
import '../shell/shell.css';
import './accounts.css';

type Props = {
  title: string;
  /** Focus moves when this changes. */
  step: string;
  /** While something is saved, Escape does nothing. */
  locked?: boolean;
  onCancel(): void;
  onSubmit?(): void;
  buttons: ReactNode;
  children: ReactNode;
};

export function Dialog({ title, step, locked, onCancel, onSubmit, buttons, children }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  useLayoutEffect(() => {
    const element = dialog.current!;
    const before = document.activeElement as HTMLElement | null;
    element.showModal();
    return () => {
      element.close();
      before?.focus();
    };
  }, []);
  useLayoutEffect(() => {
    const element = dialog.current!;
    // A step with nothing to type starts at its text, so a second Enter answers nothing unread.
    (element.querySelector<HTMLElement>('[data-first]') ?? element.querySelector<HTMLElement>('.account-field input') ?? element.querySelector<HTMLElement>('.dialog-body'))!.focus();
  }, [step]);
  return (
    <dialog
      ref={dialog}
      className="account-dialog"
      aria-labelledby={id}
      closedby={locked ? 'none' : undefined}
      onCancel={(event) => {
        // A file field sends its own `cancel` when no file is chosen.
        if (event.target !== event.currentTarget) return;
        event.preventDefault();
        if (!locked) onCancel();
      }}
    >
      <form
        noValidate
        onSubmit={(event) => {
          event.preventDefault();
          onSubmit?.();
        }}
      >
        <h2 id={id}>{title}</h2>
        <div className="dialog-body" role="group" aria-labelledby={id} tabIndex={0}>
          {children}
        </div>
        {/* New buttons for each step, so a click never lands on one that changed under the pointer. */}
        <div key={`${step} buttons`} className="dialog-buttons">
          {buttons}
        </div>
      </form>
    </dialog>
  );
}
