// The owner's devices (docs/app.md section 3.8; MVP 1 line 1.6). Each
// device's login, live or expired; removing another device ends its login
// and its notifications, and no other, after the owner confirms; this
// device's login is renewed with the passphrase. Signing a device out or
// removing it stops no agent.

import { useEffect, useState } from 'react';
import { Link } from 'react-router-dom';
import { Icon } from '../components/chat/Icon';
import { useDevices } from '../data/devices/store';
import type { Device } from '../data/gateway';
import { describeRefusal } from '../data/refusals';
import '../styles/chat-shared.css';
import '../styles/chat-list.css';
import '../styles/devices.css';

const when = (ms: number) => new Date(ms).toLocaleString();

function Refused({ refusal, prefix }: { refusal: Parameters<typeof describeRefusal>[0]; prefix: string }) {
  const { text, next } = describeRefusal(refusal);
  return (
    <p className="chat-status-message chat-status-message--error" role="alert">
      {prefix} {text} {next}
    </p>
  );
}

function OtherDevice({ d }: { d: Device }) {
  const [asking, setAsking] = useState(false);
  const pending = useDevices((s) => s.removing[d.id] ?? null);
  const remove = useDevices((s) => s.remove);
  const sending = pending?.state === 'sending';
  return (
    <>
      {asking ? (
        <div className="device-confirm" role="group" aria-label={`Remove ${d.device}`}>
          <p>
            Remove {d.device}? It is signed out at once and gets no more notifications. Its agents
            keep running.
          </p>
          <div className="device-actions">
            <button
              type="button"
              className="device-danger"
              disabled={sending}
              onClick={() => {
                setAsking(false);
                void remove(d.id);
              }}
            >
              Remove it
            </button>
            <button type="button" onClick={() => setAsking(false)}>
              Keep it
            </button>
          </div>
        </div>
      ) : (
        <div className="device-actions">
          <button type="button" disabled={sending} onClick={() => setAsking(true)}>
            Remove
          </button>
        </div>
      )}
      {pending?.state === 'refused' && <Refused refusal={pending.refusal} prefix="Not removed:" />}
    </>
  );
}

function Renew() {
  const [passphrase, setPassphrase] = useState('');
  const renewing = useDevices((s) => s.renewing);
  const renewedUntil = useDevices((s) => s.renewedUntil);
  const renew = useDevices((s) => s.renew);
  const sending = renewing?.state === 'sending';
  return (
    <form
      className="device-renew"
      aria-label="Renew this device’s login"
      onSubmit={(e) => {
        e.preventDefault();
        if (!passphrase) return;
        void renew(passphrase).then((ok) => {
          if (ok) setPassphrase('');
        });
      }}
    >
      <label>
        Passphrase
        <input
          type="password"
          autoComplete="current-password"
          value={passphrase}
          onChange={(e) => setPassphrase(e.target.value)}
        />
      </label>
      <button type="submit" disabled={sending || !passphrase}>
        Renew this login
      </button>
      {renewedUntil !== null && renewing === null && (
        <p className="chat-status-message" role="status">
          Renewed until {when(renewedUntil)}.
        </p>
      )}
      {renewing?.state === 'refused' && <Refused refusal={renewing.refusal} prefix="Not renewed:" />}
    </form>
  );
}

export function Devices() {
  const list = useDevices((s) => s.list);
  const readRefusal = useDevices((s) => s.readRefusal);
  const load = useDevices((s) => s.load);
  const reset = useDevices((s) => s.reset);
  // Read on opening; forgotten on closing, so the next visit (after a
  // sign-out or not) never shows this list or its messages again.
  useEffect(() => {
    void load();
    return reset;
  }, [load, reset]);
  return (
    <div className="session-list-page workspace-page conversation-library">
      <header className="session-list-header">
        <div className="session-list-header-title">
          <Link className="header-action" aria-label="Back to chats" to="/">
            <Icon name="back" />
          </Link>
          <h1>Devices</h1>
        </div>
      </header>
      <div className="session-list-scroll">
        {readRefusal && (
          <Refused
            refusal={readRefusal}
            prefix={list ? 'Couldn’t read the devices again; showing the last list.' : 'Couldn’t read the devices.'}
          />
        )}
        {list && (
          <ul className="device-list">
            {list.map((d) => (
              <li key={d.id} className="device-item" aria-label={d.device}>
                <div className="device-head">
                  <strong>{d.device}</strong>
                  {d.self && <span className="device-badge">This device</span>}
                </div>
                <p className="device-detail">
                  {d.state === 'live' ? `Signed in until ${when(d.expiresAt)}` : `Expired ${when(d.expiresAt)}`}
                  {d.push ? ' · Notifications on' : ''}
                </p>
                {d.self ? <Renew /> : <OtherDevice d={d} />}
              </li>
            ))}
          </ul>
        )}
        {!list && !readRefusal && <p className="session-list-empty">Reading the devices…</p>}
      </div>
    </div>
  );
}
