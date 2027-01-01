import { useLayoutEffect, useRef } from 'react';
import { Icon } from '../shell/Icon';

type Props = {
  words: string;
  /** Such as "3 of 12", or nothing while the messages are searched. */
  count: string;
  /** Changes when the person asks for the bar while it is there. */
  asked: number;
  onWords(words: string): void;
  onStep(by: 1 | -1): void;
  onClose(): void;
};

export function FindBar({ words, count, asked, onWords, onStep, onClose }: Props) {
  const field = useRef<HTMLInputElement>(null);
  useLayoutEffect(() => {
    field.current!.focus();
    field.current!.select();
  }, [asked]);
  const button = (label: string, icon: 'up' | 'down' | 'close', onClick: () => void) => (
    <button type="button" className="btn ghost icon-only" aria-label={label} title={label} onClick={onClick}>
      <Icon name={icon} />
    </button>
  );
  return (
    <div className="find-bar" role="search" aria-label="Find in this conversation">
      <input
        ref={field}
        type="text"
        aria-label="Find in this conversation"
        placeholder="Find"
        value={words}
        onChange={(event) => onWords(event.target.value)}
        onKeyDown={(event) => {
          if (event.key !== 'Enter' || event.nativeEvent.isComposing) return;
          event.preventDefault();
          onStep(event.shiftKey ? -1 : 1);
        }}
      />
      <span className="find-count" role="status">
        {count}
      </span>
      {button('Previous', 'up', () => onStep(-1))}
      {button('Next', 'down', () => onStep(1))}
      {button('Close find', 'close', onClose)}
    </div>
  );
}
