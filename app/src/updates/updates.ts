import { useEffect, useState } from 'react';
import { updates } from '../native';
import type { Settings } from '../settings/settings';

/** Where an update is. The app sends this. */
export type Progress =
  | { is: 'unknown' | 'checking' | 'newest' | 'failed' }
  | { is: 'offered' | 'downloading' | 'ready'; version: string };

export type Updates = {
  /** Tells the app what the person chose. Answers with where things are now. */
  choose(choice: Settings['updates']): Promise<Progress>;
  /** Answers `false` if this build cannot update itself. */
  check(): Promise<boolean>;
  download(): void;
  restart(): void;
  onProgress(changed: (progress: Progress) => void): () => void;
};

const WORDS: Record<Progress['is'], (version: string) => string> = {
  unknown: () => 'Not checked yet.',
  checking: () => 'Looking for a newer Heron.',
  newest: () => 'This is the newest Heron.',
  offered: (version) => `Heron ${version} is available.`,
  downloading: (version) => `Heron ${version} is downloading.`,
  ready: (version) => `Heron ${version} is ready. It installs when you quit.`,
  failed: () => 'The update did not work. Check your connection and try again.',
};
const NO_UPDATES = 'This build of Heron does not update itself.';

export type UpdateState = {
  words: string;
  /** What the person can do now. */
  action: { label: string; run(): void } | null;
  /** Whether this belongs in the status bar: there is something to do, or the person asked. */
  shows: boolean;
  check(): void;
};

/** `null` in a plain browser, which has nothing to update. */
export function useUpdates(choice: Settings['updates']): UpdateState | null {
  const [progress, setProgress] = useState<Progress>({ is: 'unknown' });
  const [asked, setAsked] = useState(false);
  const [able, setAble] = useState(true);
  useEffect(() => updates?.onProgress(setProgress), []);
  // An answer can arrive after newer news.
  useEffect(() => void updates?.choose(choice).then((now) => setProgress((heard) => (heard.is === 'unknown' ? now : heard))), [choice]);
  if (!updates) return null;
  const app = updates;

  const check = () => {
    setAsked(true);
    void app.check().then(setAble);
  };
  const actions: Partial<Record<Progress['is'], UpdateState['action']>> = {
    offered: { label: 'Download', run: app.download },
    ready: { label: 'Restart to update', run: app.restart },
  };
  return {
    words: able ? WORDS[progress.is]('version' in progress ? progress.version : '') : NO_UPDATES,
    action: actions[progress.is] ?? null,
    shows: progress.is in actions || (asked && (!able || progress.is !== 'unknown')),
    check,
  };
}
