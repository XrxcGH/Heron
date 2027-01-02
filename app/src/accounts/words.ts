import type { CheckError, Problem, Side, SignInError } from './source';

/** What happened, and what to do. */
export type Words = { what: string; todo: string };

export const CHECK: Record<CheckError, Words> = {
  unreachable: { what: 'Heron cannot reach the server.', todo: 'Check your internet connection, the server name, and the port.' },
  certificate: { what: 'The server cannot prove that it is the one named here.', todo: 'Check the server name with your provider. Heron does not send your password until this is right.' },
  noEncryption: { what: 'The server offers no encryption.', todo: 'Check the port and the encryption, or ask your provider for a server that has it.' },
  oldEncryption: { what: 'The server offers only encryption that is too old to be safe.', todo: 'Ask your provider to update the server, or use another server that they offer.' },
  refused: { what: 'The server does not accept this name and password.', todo: 'Type the password again. Many providers want an app password, which you make on their site.' },
  noPasswords: { what: 'The server does not allow signing in with a password.', todo: 'Look on the site of your provider for a setting that allows mail apps, or for app passwords.' },
  busy: { what: 'The server is busy.', todo: 'Wait a few minutes, and then try again.' },
  tooSlow: { what: 'The server takes too long to answer.', todo: 'Try again. If it happens again, check the port and the encryption.' },
  characters: { what: 'The name or the password holds a character that cannot be sent.', todo: 'Type it again without line breaks, or change the password on the site of your provider.' },
  unexpected: { what: 'The server gave an answer that Heron does not understand.', todo: 'Check that the server name and the port are for mail, and then try again.' },
};

export const SIGN_IN: Record<SignInError, Words> = {
  clientFile: { what: 'This is not a client file for a desktop app.', todo: 'In Google Cloud, make a client of the type Desktop app, download its file, and choose that file.' },
  noSecret: { what: 'The client file does not hold the client secret.', todo: 'Google shows the secret only once. Make a new client in Google Cloud, and download its file right away.' },
  declined: { what: 'The sign-in was declined.', todo: 'Sign in again, and allow Heron in the browser.' },
  noPermission: { what: 'Heron did not get permission to read and send mail.', todo: 'Sign in again, and check every box that Google shows.' },
  tooSlow: { what: 'The sign-in took too long.', todo: 'Sign in again, and finish in the browser within a few minutes.' },
  withdrawn: { what: 'Google ended the sign-in.', todo: 'Sign in again. If this happens every week, set your Google Cloud project to In production.' },
  unknownClient: { what: 'Google does not accept this client file.', todo: 'Check that the client still exists in Google Cloud, or choose a new client file.' },
  notAllowed: { what: 'The administrator of this account does not allow Heron.', todo: 'Ask your administrator to allow it, or use an app password.' },
  unreachable: { what: 'Heron cannot reach Google.', todo: 'Check your internet connection, and then try again.' },
  noReturn: { what: 'This computer does not let the answer from Google arrive.', todo: 'Allow Heron in your firewall or security software, or use an app password.' },
  unexpected: { what: 'Google gave an answer that Heron does not understand.', todo: 'Try again. If it happens again, use an app password.' },
  otherAccount: {
    what: 'The sign-in was for another Google account, or this account does not allow mail apps.',
    todo: 'Sign in again with the account of this address. If you did, allow mail apps in your Gmail settings, or ask your administrator.',
  },
};

const SYNC: Record<Extract<Problem, { from: 'sync' }>['error'], Words> = {
  limit: { what: 'The daily limit of your provider for getting mail is used up.', todo: 'You do not need to do anything. Heron goes on by itself later.' },
  diskFull: { what: 'The disk is full.', todo: 'Free some space on this computer. Heron then goes on by itself.' },
  database: { what: 'Heron cannot read or write its stored mail.', todo: 'Close Heron and open it again. If it happens again, check that the disk works.' },
  held: { what: 'The server does not give Heron all of your mail.', todo: 'Heron tries again by itself. Until then, new mail arrives, but mail that you deleted or moved elsewhere can still show here.' },
};

export const NO_SERVERS: Words = {
  what: 'Heron did not find the servers for this address.',
  todo: 'Type them below. The help pages of your provider list them.',
};

export const ONE_SERVER: Words = {
  what: 'Heron found only one of the two servers for this address.',
  todo: 'Type the other one below. The help pages of your provider list it.',
};

export const TAKEN: Words = { what: 'Heron already has this account.', todo: 'Close this and find it in the list. There you can change how it signs in, or finish removing it.' };

export const GOOGLE_APP_PASSWORD =
  'An app password is a separate password for one app. Make one in your Google Account under App passwords. Google offers this only with 2-Step Verification on.';

export const NOT_REMOVED: Words = { what: 'Heron did not finish removing this account.', todo: 'Try again. If it happens again, close Heron and open it again.' };

/** For a call that the app could not do. */
export const FAILED: Words = { what: 'Heron could not do this.', todo: 'Try again. If it happens again, close Heron and open it again.' };

export const SIDES: Record<Side, string> = { reading: 'Reading mail', sending: 'Sending mail' };

export function problemWords(problem: Problem): Words {
  if (problem.from === 'signIn') return SIGN_IN[problem.error];
  if (problem.from === 'sync') return SYNC[problem.error];
  const { what, todo } = CHECK[problem.error];
  return { what: `${SIDES[problem.side]}: ${what}`, todo };
}
