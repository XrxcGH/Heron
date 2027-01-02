import { useEffect, useId, useRef, useState } from 'react';
import { flushSync } from 'react-dom';
import { Dialog } from './Dialog';
import { Google } from './Google';
import { draft, FailureText, Field, failureAt, focusInvalid, GOOGLE_SERVERS, ServerList, serverErrors, Told, toSignIn, useGone, useOneAtATime, type Drafts, type Failure } from './parts';
import type { Account, Accounts, Details } from './source';
import { FAILED, GOOGLE_APP_PASSWORD, type Words } from './words';

type Props = {
  accounts: Accounts;
  account: Account;
  /** Opened to sign in again, so the password is needed. */
  signInAgain?: boolean;
  onSaved(): void;
  onClose(): void;
};

export function EditAccount({ accounts, account, signInAgain, onSaved, onClose }: Props) {
  const [details, setDetails] = useState<Details | null>(null);
  const [name, setName] = useState(account.name);
  const [drafts, setDrafts] = useState<Drafts | null>(null);
  /** Signs in with the browser from now on. */
  const [google, setGoogle] = useState(false);
  const before = useRef('');
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [failure, setFailure] = useState<Failure | null>(null);
  const [failed, setFailed] = useState<Words | null>(null);
  const [saving, setSaving] = useState(false);
  const [working, once] = useOneAtATime();
  /** Read only when it is sent, so it is never kept anywhere else. */
  const password = useRef<HTMLInputElement>(null);
  const gone = useGone();
  const failureId = useId();

  /** Google takes both ways to sign in, so the person can change it. */
  const eitherWay = details?.signIn === 'google' || (details?.signIn === 'password' && account.kind === 'gmail');
  const mustSignIn = signInAgain || (details?.signIn === 'google' && !google);
  const appPassword = eitherWay || (details?.signIn === 'password' && details.appPassword);

  useEffect(() => {
    accounts.details(account.id).then(
      (next) => {
        if (gone.current) return;
        if (next.signIn !== 'none') {
          const { servers, reading, sending } = next.signIn === 'password' ? next : { servers: GOOGLE_SERVERS };
          const shown = { reading: draft(servers.imap, 'reading', account.address, reading), sending: draft(servers.smtp, 'sending', account.address, sending) };
          before.current = JSON.stringify(shown);
          setDrafts(shown);
        }
        setGoogle(next.signIn === 'google');
        setDetails(next);
      },
      () => setFailed(FAILED),
    );
  }, [accounts, account, gone]);

  function wrongName(): Record<string, string> {
    return name.trim() ? {} : { name: 'Type a name for this account.' };
  }

  const save = () =>
    once(async () => {
      const typed = password.current?.value ?? '';
      const signing = drafts !== null && !google && (mustSignIn || typed !== '' || JSON.stringify(drafts) !== before.current);
      const wrong = { ...wrongName(), ...(signing ? serverErrors(drafts) : {}) };
      if (signing && !typed) wrong.password = 'Type the password, so that Heron can check the sign-in.';
      setErrors({});
      setFailure(null);
      setFailed(null);
      if (Object.keys(wrong).length) {
        flushSync(() => setErrors(wrong));
        return focusInvalid();
      }
      try {
        const signIn = signing ? toSignIn(drafts, account.address, typed, appPassword) : undefined;
        if (signIn) {
          const refused = await accounts.check(signIn);
          if (gone.current) return;
          if (refused) {
            flushSync(() => setFailure(refused));
            return focusInvalid();
          }
        }
        setSaving(true);
        await accounts.edit(account.id, { name: name.trim(), signIn });
        onSaved();
        onClose();
      } catch {
        setFailed(FAILED);
      } finally {
        setSaving(false);
      }
    });

  async function signedIn() {
    setSaving(true);
    try {
      await accounts.edit(account.id, { name: name.trim() || account.name, google: true });
    } finally {
      setSaving(false);
    }
    onSaved();
    onClose();
    return null;
  }

  return (
    <Dialog
      title={signInAgain ? `Sign in again to ${account.name}` : `Edit ${account.name}`}
      step={details ? `${details.signIn} ${google}` : 'loading'}
      locked={saving}
      onCancel={onClose}
      onSubmit={() => details && void save()}
      buttons={
        <>
          {details && (
            <button type="submit" className={google ? 'btn' : 'btn primary'} aria-disabled={working || saving || undefined}>
              {google ? 'Save name' : signInAgain ? 'Sign in' : 'Save changes'}
            </button>
          )}
          {eitherWay && (
            <button
              type="button"
              className="btn"
              aria-disabled={working || saving || undefined}
              onClick={() => {
                if (working || saving) return;
                setErrors({});
                setFailure(null);
                setFailed(null);
                setGoogle(!google);
              }}
            >
              {google ? 'Use an app password' : 'Sign in with the browser instead'}
            </button>
          )}
          <button type="button" className="btn" aria-disabled={saving || undefined} onClick={() => !saving && onClose()}>
            Cancel
          </button>
        </>
      }
    >
      <p>{account.address}</p>
      {!details && !failed && <p role="status">Loading the account</p>}
      {details && (
        <Field label="Account name" autoComplete="off" data-first={mustSignIn ? undefined : true} value={name} error={errors.name} onChange={(event) => setName(event.target.value)} />
      )}
      {google && <Google accounts={accounts} address={account.address} onSignedIn={signedIn} />}
      {drafts && !google && (
        <>
          <ServerList drafts={drafts} open errors={errors} failure={failure} failureId={failureId} onChange={setDrafts} />
          {/* Here, because the dialog opens at the password. */}
          {details?.signIn === 'google' && <p>{GOOGLE_APP_PASSWORD}</p>}
          <Field
            ref={password}
            data-first={mustSignIn ? true : undefined}
            label={appPassword ? 'App password' : 'Password'}
            type="password"
            autoComplete="current-password"
            error={errors.password}
            failure={failureAt(failure, true) === 'password' ? failureId : undefined}
          />
          <FailureText at="password" failure={failure} open id={failureId} />
          {!mustSignIn && <p>Leave the password empty to change only the name.</p>}
        </>
      )}
      <p role="status">{saving ? 'Saving the account' : working ? 'Checking the sign-in' : ''}</p>
      {failed && <Told late words={failed} />}
    </Dialog>
  );
}
