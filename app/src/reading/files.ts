// What the page asks of the app about the original of a message and its attachments. A plain browser, as in tests, cannot answer.

/** The original of a message as text, headers first. */
export type Source = {
  text: string;
  /** It is only the first part of a very large one. */
  cut: boolean;
  /** Attachments are not kept any more, so this is not the whole original. */
  missing: boolean;
};

/** What became of opening or saving an attachment. */
export type Answer =
  | { is: 'opened' | 'saved' | 'canceled' | 'gone' | 'noDownload' }
  /** It is risky: the person has to say yes first, or Heron only saves it. */
  | { is: 'ask' | 'blocked'; name: string; kind: string };

/** Each call names a message and a position in it, never a path. */
export interface Files {
  source(id: string): Promise<Source>;
  /** `sure` after the person said yes to a risky file, and `download` to get one that is not kept. */
  open(id: string, position: number, sure: boolean, download: boolean): Promise<Answer>;
  save(id: string, position: number): Promise<Answer>;
}
