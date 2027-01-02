import { useEffect, useId, useRef, useState, type InputHTMLAttributes, type Ref } from 'react';
import type { CheckError, Login, Security, Server, Servers, Side } from './source';
import { CHECK, SIDES, type Words } from './words';

/** For what appears after a click, which a small window can cut off. As a `ref`, it runs once. */
export const scrollTo = (element: HTMLElement | null) => element?.scrollIntoView({ block: 'nearest' });

/** `late` when it appears after a click. */
export function Told({ id, words, late }: { id?: string; words: Words; late?: boolean }) {
  return (
    <div ref={late ? scrollTo : undefined} id={id} className="account-failure" role="alert">
      <p>{words.what}</p>
      <p>{words.todo}</p>
    </div>
  );
}

type FieldProps = InputHTMLAttributes<HTMLInputElement> & {
  label: string;
  /** What is wrong with what was typed. */
  error?: string;
  /** The id of a failure that is about this field. */
  failure?: string;
  ref?: Ref<HTMLInputElement>;
};

export function Field({ label, error, failure, ...input }: FieldProps) {
  const id = useId();
  const about = [error && `${id}-error`, failure].filter(Boolean).join(' ');
  return (
    <div className="account-field">
      <label htmlFor={id}>{label}</label>
      <input id={id} type="text" spellCheck={false} aria-invalid={about ? true : undefined} aria-describedby={about || undefined} {...input} />
      {error && (
        <p id={`${id}-error`} className="account-error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

/** Runs one job at a time, so that two quick clicks do one call. */
export function useOneAtATime() {
  const busy = useRef(false);
  const [working, setWorking] = useState(false);
  async function run(job: () => Promise<void>) {
    if (busy.current) return;
    busy.current = true;
    setWorking(true);
    try {
      await job();
    } finally {
      busy.current = false;
      setWorking(false);
    }
  }
  return [working, run] as const;
}

/** True once the screen is closed, so that a late answer changes nothing. */
export function useGone() {
  const gone = useRef(false);
  useEffect(() => {
    gone.current = false;
    return () => {
      gone.current = true;
    };
  }, []);
  return gone;
}

export function focusInvalid() {
  const field = document.querySelector<HTMLElement>('dialog [aria-invalid="true"]');
  field?.focus();
  // What is wrong stands below the field, which a small window can cut off.
  for (const id of field?.getAttribute('aria-describedby')?.split(' ') ?? []) document.getElementById(id)?.scrollIntoView({ block: 'nearest' });
}

/** One server as it is typed. */
export type Draft = { host: string; port: string; security: Security; name: string };
export type Drafts = Record<Side, Draft>;
export type Failure = { side: Side; error: CheckError };

const USUAL_PORT: Record<Side, number> = { reading: 993, sending: 465 };
const SECURITY: Record<Security, string> = { tls: 'TLS from the start', startTls: 'TLS after connecting (Start TLS)' };
const SIDE_LIST: Side[] = ['reading', 'sending'];

/** For an account that used the browser before. */
export const GOOGLE_SERVERS: Servers = {
  imap: { host: 'imap.gmail.com', port: 993, security: 'tls', login: 'address' },
  smtp: { host: 'smtp.gmail.com', port: 465, security: 'tls', login: 'address' },
};

const local = (address: string) => address.slice(0, address.lastIndexOf('@'));
const nameFor = (login: Login, address: string) => (login === 'address' ? address : login === 'name' ? local(address) : '');

export function draft(server: Server | null, side: Side, address: string, name?: string): Draft {
  return {
    host: server?.host ?? '',
    port: String(server?.port ?? USUAL_PORT[side]),
    security: server?.security ?? 'tls',
    name: name ?? nameFor(server?.login ?? 'address', address),
  };
}

/** Google shows an app password as four groups of four letters. The spaces are not part of it. */
const GROUPS = /^\s*[a-z]{4}(\s+[a-z]{4}){3}\s*$/i;
const GMAIL = /^imap\.(gmail|googlemail)\.com$/i;

export function toSignIn(drafts: Drafts, address: string, typed: string, appPassword: boolean) {
  const password = GMAIL.test(drafts.reading.host.trim()) && GROUPS.test(typed) ? typed.replace(/\s/g, '') : typed;
  const server = ({ host, port, security, name }: Draft): Server => ({
    host: host.trim(),
    port: Number(port),
    security,
    login: name.trim() === address ? 'address' : name.trim() === local(address) ? 'name' : 'other',
  });
  const servers: Servers = { imap: server(drafts.reading), smtp: server(drafts.sending) };
  return { servers, reading: drafts.reading.name.trim(), sending: drafts.sending.name.trim(), password, appPassword };
}

/** What is missing or wrong, by field. */
export function serverErrors(drafts: Drafts): Record<string, string> {
  const errors: Record<string, string> = {};
  for (const side of SIDE_LIST) {
    const { host, port, name } = drafts[side];
    if (!/^[^\s/@]+$/.test(host.trim())) errors[`${side}.host`] = 'Type the name of the server, without spaces.';
    if (!/^\d+$/.test(port.trim()) || Number(port) < 1 || Number(port) > 65535) errors[`${side}.port`] = 'Type a number from 1 to 65535.';
    if (!name.trim()) errors[`${side}.name`] = 'Type the name that this server expects.';
  }
  return errors;
}

/** A failure about these is about what was typed, and not about the server. */
const ABOUT_PASSWORD: CheckError[] = ['refused', 'characters'];

/** The field that a failure belongs to: the password, or else the server name, when it is shown. */
export function failureAt(failure: Failure | null, open: boolean): 'password' | Side | null {
  if (!failure) return null;
  return !open || ABOUT_PASSWORD.includes(failure.error) ? 'password' : failure.side;
}

/** What a server said, below the field that it belongs to. Nothing when that is not `at`. */
export function FailureText({ at, failure, open, id }: { at: 'password' | Side; failure: Failure | null; open: boolean; id: string }) {
  if (!failure || failureAt(failure, open) !== at) return null;
  const { what, todo } = CHECK[failure.error];
  return <Told id={id} words={{ what: `${SIDES[failure.side]}: ${what}`, todo }} />;
}

type ServersProps = {
  drafts: Drafts;
  /** Fields to change them, instead of only showing them. */
  open: boolean;
  errors?: Record<string, string>;
  failure?: Failure | null;
  failureId?: string;
  onChange?(next: Drafts): void;
};

/** Both servers, with a failure below the one whose name is wrong. */
export function ServerList({ drafts, open, errors = {}, failure = null, failureId, onChange }: ServersProps) {
  const id = useId();
  return (
    <>
      {SIDE_LIST.map((side) => {
        const one = drafts[side];
        const change = (part: Partial<Draft>) => onChange?.({ ...drafts, [side]: { ...one, ...part } });
        if (!open)
          return (
            <div key={side} className="account-server">
              <p>
                <strong>{SIDES[side]}:</strong>{' '}
                {one.host
                  ? `${one.host}, port ${one.port}, ${SECURITY[one.security]}, ${one.name ? `signing in as ${one.name}` : 'signing in with a name that you type in the next step'}`
                  : 'Heron did not find this server. You type it in the next step.'}
              </p>
            </div>
          );
        return (
          <fieldset key={side} className="account-server">
            <legend>{SIDES[side]}</legend>
            <Field label="Server" value={one.host} error={errors[`${side}.host`]} failure={failureAt(failure, open) === side ? failureId : undefined} onChange={(event) => change({ host: event.target.value })} />
            {failureId && <FailureText at={side} failure={failure} open={open} id={failureId} />}
            {/* Not a number field, because the mouse wheel would change it. */}
            <Field label="Port" inputMode="numeric" value={one.port} error={errors[`${side}.port`]} onChange={(event) => change({ port: event.target.value })} />
            <div className="account-field">
              <label htmlFor={`${id}-${side}`}>Encryption</label>
              <select id={`${id}-${side}`} value={one.security} onChange={(event) => change({ security: event.target.value as Security })}>
                {Object.entries(SECURITY).map(([value, name]) => (
                  <option key={value} value={value}>
                    {name}
                  </option>
                ))}
              </select>
            </div>
            <Field label="Sign-in name" autoComplete="off" value={one.name} error={errors[`${side}.name`]} onChange={(event) => change({ name: event.target.value })} />
          </fieldset>
        );
      })}
    </>
  );
}
