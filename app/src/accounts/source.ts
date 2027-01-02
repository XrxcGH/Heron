// What the account screens ask of the app. The unions mirror the Rust enums of `heron-net`, in camel case.

export type Security = 'tls' | 'startTls';
export type Login = 'address' | 'name' | 'other';
export type Server = { host: string; port: number; security: Security; login: Login };
export type Servers = { imap: Server; smtp: Server };
export type SignIn = 'password' | 'appPassword' | 'google' | 'microsoft' | 'browser';
export type Source = 'known' | 'published' | 'database' | 'dns' | 'guessed';
export type Found = { imap: Server | null; smtp: Server | null; signIn: SignIn; source: Source; confirm: boolean };
export type Side = 'reading' | 'sending';
export type CheckError =
  | 'unreachable'
  | 'certificate'
  | 'noEncryption'
  | 'oldEncryption'
  | 'refused'
  | 'noPasswords'
  | 'busy'
  | 'tooSlow'
  | 'characters'
  | 'unexpected';
export type SignInError =
  | 'clientFile'
  | 'noSecret'
  | 'declined'
  | 'noPermission'
  | 'tooSlow'
  | 'withdrawn'
  | 'unknownClient'
  | 'notAllowed'
  | 'unreachable'
  | 'noReturn'
  | 'unexpected'
  | 'otherAccount';

export type Problem = { from: 'check'; side: Side; error: CheckError } | { from: 'signIn'; error: SignInError } | { from: 'sync'; error: 'limit' | 'diskFull' | 'database' | 'held' };
export type Account = {
  id: string;
  name: string;
  address: string;
  kind: 'gmail' | 'imap' | 'local';
  /** Milliseconds since 1970. */
  lastSync: number | null;
  problem: Problem | null;
  /** The person removed it, but Heron did not finish that. */
  removing: boolean;
};

/** The names that the servers expect, and the password for both. A password only goes into a call, and never comes back. */
export type PasswordSignIn = { servers: Servers; reading: string; sending: string; password: string; appPassword: boolean };
/** With `google`, the app uses the tokens that `googleSignIn` got for this address, and Google's own servers. */
export type NewAccount = { name: string; address: string } & ({ with: 'password'; signIn: PasswordSignIn } | { with: 'google' });
export type Change = { name: string; signIn?: PasswordSignIn; google?: true };
/** How an account signs in now. Never its password. */
export type Details = { signIn: 'password'; servers: Servers; reading: string; sending: string; appPassword: boolean } | { signIn: 'google' } | { signIn: 'none' };

/** A rejected call means that the app itself failed. Its reason is not shown, because it could hold what was sent. */
export interface Accounts {
  list(): Promise<Account[]>;
  details(id: string): Promise<Details>;
  /** The best answer first. Empty when no servers are found. */
  findServers(address: string): Promise<Found[]>;
  /** `null` when both servers accept the sign-in. Changes nothing. */
  check(signIn: PasswordSignIn): Promise<{ side: Side; error: CheckError } | null>;
  hasGoogleClient(): Promise<boolean>;
  /** Takes the text of the file from Google, and stores it encrypted. */
  readGoogleClient(text: string): Promise<SignInError | null>;
  /** Opens the browser. When `signal` aborts, the app stops waiting for the answer. */
  googleSignIn(address: string, signal: AbortSignal): Promise<SignInError | null>;
  /** False when Heron already has an account with this address. */
  add(account: NewAccount): Promise<boolean>;
  edit(id: string, change: Change): Promise<void>;
  remove(id: string, onProgress: (done: number, total: number) => void): Promise<void>;
}
