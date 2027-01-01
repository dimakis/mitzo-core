// "A key was added on another device" (docs/harnesses.md section 5.8): over
// every signed-in screen until the owner has seen it on this device. A key
// may be paid for and used by any chat, so one that the owner did not add
// must not go unnoticed.

import { useEffect } from 'react';
import { Link } from 'react-router-dom';
import { useKeyTries, type KeyTry } from '../../data/accounts/tries';
import { kindName } from '../../data/open/picker';
import '../../styles/key-notice.css';

const CERTAIN = new Set(['added', 'added_not_ready']);

function Line({ t }: { t: KeyTry }) {
  return (
    <p>
      <strong>
        {CERTAIN.has(t.answer) ? 'API key added' : 'An API key may have been added'}
        {t.label ? `: ${t.label}` : ''}
      </strong>
      <br />
      {t.kind ? `${kindName(t.kind)}, from` : 'From'} {t.device}, {new Date(t.at).toLocaleString()}
    </p>
  );
}

export function KeyNotice() {
  const tries = useKeyTries((s) => s.tries);
  const follow = useKeyTries((s) => s.follow);
  const seen = useKeyTries((s) => s.seen);
  useEffect(() => follow(), [follow]);
  const unseen = (tries ?? []).filter((t) => t.unseen);
  if (unseen.length === 0) return null;
  const dismiss = () => void seen(unseen.map((t) => t.id));
  return (
    <section className="key-notice" role="alert" aria-label="Key added on another device">
      <div className="key-notice-lines">
        {unseen.map((t) => (
          <Line key={t.id} t={t} />
        ))}
      </div>
      <p className="key-notice-next">
        Not you? <Link to="/devices">Remove that device</Link>, then remove the account at the
        Mac.
      </p>
      <div className="key-notice-actions">
        <Link to="/accounts">See accounts</Link>
        <button type="button" onClick={dismiss}>
          OK
        </button>
      </div>
    </section>
  );
}
