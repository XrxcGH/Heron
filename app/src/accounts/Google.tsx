import { useEffect, useRef, useState } from 'react';
import { flushSync } from 'react-dom';
import { Field, scrollTo, Told, useGone } from './parts';
import type { Accounts, SignInError } from './source';
import { FAILED, SIGN_IN, type Words } from './words';

/** A client file is a few hundred bytes. */
const MOST_BYTES = 64 * 1024;
const NEEDS_FILE: SignInError[] = ['clientFile', 'noSecret', 'unknownClient'];

type Props = {
  accounts: Accounts;
  address: string;
  /** Stores what the sign-in gave. Returns what is wrong, if it is known. */
  onSignedIn(): Promise<Words | null>;
};

/** Signing in with Google in the browser, and the client file that this needs. */
export function Google({ accounts, address, onSignedIn }: Props) {
  const [hasClient, setHasClient] = useState<boolean | null>(null);
  const [failure, setFailure] = useState<Words | null>(null);
  const [state, setState] = useState<'ready' | 'waiting' | 'saving'>('ready');
  const waiting = useRef<AbortController | null>(null);
  const gone = useGone();
  // The button and the file field take each other's place, and focus must not go with the one that leaves.
  const button = useRef<HTMLButtonElement>(null);
  const fileField = useRef<HTMLInputElement>(null);

  useEffect(() => {
    accounts.hasGoogleClient().then(setHasClient, () => setHasClient(false));
    return () => waiting.current?.abort();
  }, [accounts]);

  async function chooseFile(input: HTMLInputElement) {
    const file = input.files?.[0];
    // So that the same file can be chosen again after it was changed.
    input.value = '';
    if (!file) return;
    setFailure(null);
    try {
      const error = file.size > MOST_BYTES ? 'clientFile' : await accounts.readGoogleClient(await file.text());
      flushSync(() => {
        if (error) setFailure(SIGN_IN[error]);
        setHasClient(!error);
      });
      button.current?.focus();
    } catch {
      setFailure(FAILED);
    }
  }

  async function signIn() {
    if (waiting.current) return;
    const stop = (waiting.current = new AbortController());
    setFailure(null);
    setState('waiting');
    try {
      const error = await accounts.googleSignIn(address, stop.signal);
      if (stop.signal.aborted || gone.current) return;
      if (error) {
        flushSync(() => {
          setFailure(SIGN_IN[error]);
          if (NEEDS_FILE.includes(error)) setHasClient(false);
        });
        fileField.current?.focus();
      } else {
        setState('saving');
        setFailure(await onSignedIn());
      }
    } catch {
      if (stop.signal.aborted) return;
      setFailure(FAILED);
    }
    waiting.current = null;
    setState('ready');
  }

  function stopWaiting() {
    waiting.current?.abort();
    waiting.current = null;
    flushSync(() => setState('ready'));
    button.current?.focus();
  }

  return (
    <div className="account-google">
      {hasClient === false && (
        <>
          <p>
            Until Google has reviewed Heron, you need a client file of your own, once. In Google Cloud, make a project, set it to External and In production, add a client of the type Desktop
            app, and download its file.
          </p>
          <Field ref={fileField} label="Google client file" type="file" accept=".json" onChange={(event) => void chooseFile(event.target)} />
        </>
      )}
      {hasClient && (
        <button ref={button} type="button" className="btn primary" aria-disabled={state !== 'ready' || undefined} onClick={() => void signIn()}>
          Sign in with Google
        </button>
      )}
      <p role="status">{state === 'waiting' ? 'Finish signing in with your browser.' : state === 'saving' ? 'Saving the account' : ''}</p>
      {state === 'waiting' && (
        <button ref={scrollTo} type="button" className="btn" onClick={stopWaiting}>
          Stop waiting
        </button>
      )}
      {failure && <Told late words={failure} />}
    </div>
  );
}
