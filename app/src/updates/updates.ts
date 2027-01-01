import { useEffect, useRef, useState } from 'react';
import { updates } from '../native';
import type { Settings } from '../settings/settings';

/** Where an update is. The app sends this. */
export type Progress =
  | { is: 'unknown' | 'unable' | 'checking' | 'newest' | 'unchecked' }
  | { is: 'offered' | 'downloading' | 'ready' | 'broken' | 'refused' | 'unstarted'; version: string };

export type Updates = {
  /** Tells the app what the person chose. Answers with where things are now. */
  choose(choice: Settings['updates']): Promise<Progress>;
  /** Answers with whether Heron could look. */
  check(): Promise<boolean>;
  download(): void;
  restart(): void;
  onProgress(changed: (progress: Progress) => void): () => void;
};

const WORDS: Record<Progress['is'], (version: string) => string> = {
  unknown: () => 'Heron has not looked for updates yet.',
  unable: () => 'This build of Heron does not update itself.',
  checking: () => 'Looking for a newer Heron.',
  newest: () => 'This is the newest Heron.',
  offered: (version) => `Heron ${version} is available.`,
  downloading: (version) => `Heron ${version} is downloading.`,
  ready: (version) => `Heron ${version} is ready. Restart or quit Heron to install it.`,
  unchecked: () => 'Heron could not look for updates. Check your connection and try again.',
  broken: (version) => `Heron ${version} could not be downloaded. Check your connection, or try again later.`,
  refused: (version) => `Heron ${version} did not pass its safety check, so it was not installed.`,
  unstarted: (version) => `Heron ${version} was not installed, because its installer did not start. Try again, or download it from the release page.`,
};
/** How long the status bar shows an answer that needs nothing from the person. Settings keeps showing it. */
const ANSWER_TIME = 30_000;

export type UpdateState = {
  words: string;
  /** What the person can do now. */
  action: { label: string; run(): void } | null;
  /** Whether this build updates itself. */
  works: boolean;
  /** Whether Heron is busy, so that nothing can be done now. */
  busy: boolean;
  /** Whether this belongs in the status bar: there is something to do, or the person asked. */
  shows: boolean;
  check(): void;
};

/** `null` in a plain browser, which has nothing to update. */
export function useUpdates(choice: Settings['updates']): UpdateState | null {
  const [progress, setProgress] = useState<Progress>({ is: 'unknown' });
  const [asked, setAsked] = useState(false);
  /** Whether the last look that the person asked for failed while a version was known. That version stays. */
  const [failed, setFailed] = useState(false);
  /** How often the app has told where things are. */
  const told = useRef(0);
  useEffect(
    () =>
      updates?.onProgress((now) => {
        told.current++;
        setProgress(now);
        setFailed(false);
      }),
    [],
  );
  // An answer can arrive after newer news.
  useEffect(() => {
    const before = told.current;
    void updates?.choose(choice).then((now) => {
      if (told.current === before) setProgress(now);
    });
  }, [choice]);
  const answered = asked && (failed || ['newest', 'unable', 'unchecked'].includes(progress.is));
  useEffect(() => {
    if (!answered) return;
    const timer = setTimeout(() => {
      setAsked(false);
      setFailed(false);
    }, ANSWER_TIME);
    return () => clearTimeout(timer);
  }, [answered]);
  if (!updates) return null;
  const app = updates;

  const check = () => {
    setAsked(true);
    setFailed(false);
    void app.check().then((looked) => setFailed(looked === false));
  };
  // Shows how it goes too, and not only that there is something to do.
  const download = () => {
    setAsked(true);
    app.download();
  };
  const actions: Partial<Record<Progress['is'], UpdateState['action']>> = {
    offered: { label: 'Download', run: download },
    broken: { label: 'Download again', run: download },
    refused: { label: 'Download again', run: download },
    ready: { label: 'Restart to update', run: app.restart },
    unstarted: { label: 'Try again', run: download },
  };
  const version = 'version' in progress ? progress.version : '';
  return {
    // After "Never check", an offer is forgotten, and "has not looked yet" would not be true.
    words:
      progress.is === 'unknown' && choice === 'never'
        ? 'Heron does not check for updates unless you ask.'
        : `${failed && version ? 'Heron could not look for a newer version. ' : ''}${WORDS[progress.is](version)}`,
    action: actions[progress.is] ?? null,
    works: progress.is !== 'unable',
    busy: progress.is === 'checking' || progress.is === 'downloading',
    shows: ['offered', 'ready', 'unstarted'].includes(progress.is) || (asked && progress.is !== 'unknown'),
    check,
  };
}
