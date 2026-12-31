import { useId, useRef, useState } from 'react';
import { flushSync } from 'react-dom';
import { Dialog } from './Dialog';
import { Google } from './Google';
import { draft, FailureText, Field, failureAt, focusInvalid, ServerList, serverErrors, Told, toSignIn, useGone, useOneAtATime, type Drafts, type Failure } from './parts';
import type { Accounts, Found } from './source';
import { FAILED, NO_SERVERS, ONE_SERVER, type Words } from './words';

type Props = {
  accounts: Accounts;
  /** The addresses that Heron already has. A second time, all of their mail would be there twice. */
  taken: string[];
  onAdded(): void;
  onClose(): void;
};

type Step = 'who' | 'looking' | 'confirm' | 'sign' | 'unsupported' | 'done';

export function AddAccount({ accounts, taken, onAdded, onClose }: Props) {
  const [step, setStep] = useState<Step>('who');
  const [name, setName] = useState('');
  const [address, setAddress] = useState('');
  const [found, setFound] = useState<Found | null>(null);
  const [drafts, setDrafts] = useState<Drafts | null>(null);
  const [open, setOpen] = useState(false);
  const [appPassword, setAppPassword] = useState(false);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [failure, setFailure] = useState<Failure | null>(null);
  const [failed, setFailed] = useState<Words | null>(null);
  const [saving, setSaving] = useState(false);
  const [working, once] = useOneAtATime();
  /** Read only when it is sent, so it is never kept anywhere else. */
  const password = useRef<HTMLInputElement>(null);
  const search = useRef<object | null>(null);
  const gone = useGone();
  const failureId = useId();

  const signIn = found?.signIn ?? 'password';
  const google = signIn === 'google' && !appPassword;
  const at = failureAt(failure, open);

  function clear() {
    setErrors({});
    setFailure(null);
    setFailed(null);
  }

  async function look() {
    if (search.current) return;
    const who = address.trim();
    const wrong: Record<string, string> = {};
    if (!name.trim()) wrong.name = 'Type a name for this account, for example Studio.';
    if (!/^\S+@[^\s@/]+\.[^\s@/.]+$/.test(who)) wrong.address = 'Type a whole address, for example ana@example.com.';
    else if (taken.some((address) => address.toLowerCase() === who.toLowerCase())) wrong.address = 'Heron already has this account. To change how it signs in, close this and choose Edit.';
    if (Object.keys(wrong).length) {
      flushSync(() => setErrors(wrong));
      return focusInvalid();
    }
    const mine = (search.current = {});
    clear();
    setAddress(who);
    setStep('looking');
    let answer: Found | null = null;
    try {
      answer = (await accounts.findServers(who))[0] ?? null;
    } catch {
      // The person can still type the servers.
    }
    if (search.current !== mine || gone.current) return;
    search.current = null;
    setFound(answer);
    setAppPassword(false);
    setDrafts({ reading: draft(answer?.imap ?? null, 'reading', who), sending: draft(answer?.smtp ?? null, 'sending', who) });
    setOpen(!answer?.imap || !answer.smtp || [answer.imap, answer.smtp].some((server) => server.login === 'other'));
    setStep(answer?.signIn === 'microsoft' || answer?.signIn === 'browser' ? 'unsupported' : answer?.confirm ? 'confirm' : 'sign');
  }

  function backToStart() {
    search.current = null;
    clear();
    setStep('who');
  }

  async function added() {
    setSaving(true);
    try {
      await accounts.add({ name: name.trim(), address, with: 'google' });
    } finally {
      setSaving(false);
    }
    onAdded();
    setStep('done');
  }

  const send = () =>
    once(async () => {
      const typed = password.current!.value;
      const wrong = open ? serverErrors(drafts!) : {};
      if (!typed) wrong.password = 'Type the password.';
      clear();
      if (Object.keys(wrong).length) {
        flushSync(() => setErrors(wrong));
        return focusInvalid();
      }
      const sent = toSignIn(drafts!, address, typed);
      try {
        const refused = await accounts.check(sent);
        if (gone.current) return;
        if (refused) {
          flushSync(() => setFailure(refused));
          return focusInvalid();
        }
        setSaving(true);
        await accounts.add({ name: name.trim(), address, with: 'password', signIn: sent });
        onAdded();
        setStep('done');
      } catch {
        setFailed(FAILED);
      } finally {
        setSaving(false);
      }
    });

  const cancel = (
    <button type="button" className="btn" aria-disabled={saving || undefined} onClick={() => !saving && onClose()}>
      Cancel
    </button>
  );
  const change = (
    <button
      type="button"
      className="btn"
      aria-disabled={working || undefined}
      onClick={() => {
        if (working) return;
        setOpen(true);
        setStep('sign');
      }}
    >
      Change servers
    </button>
  );
  const another = (
    <button type="button" className="btn" aria-disabled={working || undefined} onClick={() => !working && backToStart()}>
      Use another address
    </button>
  );

  const titles: Record<Step, string> = {
    who: 'Add an account',
    looking: 'Looking for your servers',
    confirm: 'Check these servers',
    sign: 'Sign in',
    unsupported: 'Heron cannot add this account yet',
    done: 'Account added',
  };

  return (
    <Dialog
      title={titles[step]}
      step={`${step} ${appPassword} ${open}`}
      locked={saving}
      onCancel={onClose}
      onSubmit={step === 'who' ? () => void look() : step === 'sign' && !google ? () => void send() : undefined}
      buttons={
        step === 'who' ? (
          <>
            <button type="submit" className="btn primary">
              Find servers
            </button>
            {cancel}
          </>
        ) : step === 'looking' ? (
          <>
            <button type="button" className="btn" onClick={backToStart}>
              Stop looking
            </button>
            {cancel}
          </>
        ) : step === 'confirm' ? (
          <>
            <button type="button" className="btn primary" onClick={() => setStep('sign')}>
              Use these servers
            </button>
            {change}
            {cancel}
          </>
        ) : step === 'sign' ? (
          <>
            {!google && (
              <button type="submit" className="btn primary" aria-disabled={working || undefined}>
                Sign in and add
              </button>
            )}
            {!google && !open && change}
            {signIn === 'google' && (
              <button
                type="button"
                className="btn"
                aria-disabled={working || saving || undefined}
                onClick={() => {
                  if (working || saving) return;
                  clear();
                  setAppPassword(!appPassword);
                }}
              >
                {google ? 'Use an app password' : 'Sign in with the browser instead'}
              </button>
            )}
            {another}
            {cancel}
          </>
        ) : step === 'unsupported' ? (
          <>
            {another}
            <button type="button" className="btn" onClick={onClose}>
              Close
            </button>
          </>
        ) : (
          <button type="button" className="btn primary" data-first onClick={onClose}>
            Done
          </button>
        )
      }
    >
      {step === 'who' && (
        <>
          <Field label="Account name" autoComplete="off" value={name} error={errors.name} onChange={(event) => setName(event.target.value)} />
          <Field label="Email address" type="email" autoComplete="email" value={address} error={errors.address} onChange={(event) => setAddress(event.target.value)} />
        </>
      )}
      {step === 'looking' && <p role="status">Heron asks only about the part of your address after the @ sign. This can take half a minute.</p>}
      {step === 'confirm' && drafts && (
        <>
          <p>Heron could not be sure that these servers are the right ones for {address}. Check them, for example on the help pages of your provider, before you sign in.</p>
          <ServerList drafts={drafts} open={false} />
        </>
      )}
      {step === 'sign' && drafts && (
        <>
          {!found && <Told words={NO_SERVERS} />}
          {found && (!found.imap || !found.smtp) && <Told words={ONE_SERVER} />}
          {signIn === 'appPassword' && (
            <p>This provider wants an app password. That is a separate password for one app. You make it on the site of your provider, under its security settings.</p>
          )}
          {signIn === 'google' && !google && (
            <p>An app password is a separate password for one app. Make one in your Google Account under App passwords. Google offers this only with 2-Step Verification on.</p>
          )}
          <ServerList drafts={drafts} open={!google && open} errors={errors} failure={failure} failureId={failureId} onChange={setDrafts} />
          {google ? (
            <Google accounts={accounts} address={address} onSignedIn={added} />
          ) : (
            <>
              <Field
                key="password"
                ref={password}
                data-first
                label={signIn === 'password' ? 'Password' : 'App password'}
                type="password"
                autoComplete="current-password"
                error={errors.password}
                failure={at === 'password' ? failureId : undefined}
              />
              <FailureText at="password" failure={failure} open={open} id={failureId} />
              <p role="status">{saving ? 'Saving the account' : working ? 'Checking the sign-in' : ''}</p>
              {failed && <Told words={failed} />}
            </>
          )}
        </>
      )}
      {step === 'unsupported' && (
        <>
          <p>
            {signIn === 'microsoft'
              ? `${address} is a Microsoft account. Microsoft takes a sign-in only in the browser, and Heron cannot do that yet.`
              : `The provider of ${address} takes a sign-in only in the browser, and Heron cannot do that yet.`}
          </p>
          <p>You can keep reading this mail on the site of your provider, forward it there to an account that Heron can add, or add another address.</p>
        </>
      )}
      {step === 'done' && <p role="status">{name.trim()} is ready. Heron brings in the mail of {address}.</p>}
    </Dialog>
  );
}
