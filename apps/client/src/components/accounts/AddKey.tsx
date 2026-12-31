// The form that adds an API key (docs/app.md section 4.9;
// docs/harnesses.md section 5.8). Only the owner fills it in: it starts
// empty, and nothing here reads a link, the page's address or a message.
//
// The key is never in React's state. It is in the field until the owner
// submits, and then in one request (`data/accounts/add-key.ts`). The field
// is cleared as the form is sent, when the screen goes away and when the
// app goes to the background.
//
// After an answer that leaves it open whether the key was saved, the
// accounts are read before another try is offered.

import { useCallback, useEffect, useRef, useState } from 'react';
import {
  addKey,
  KEY_KINDS,
  kindsTaken,
  labelProblem,
  type AddKeyAnswer,
  type KeyKind,
} from '../../data/accounts/add-key';
import { readAccounts, useAccounts } from '../../data/accounts/store';
import { useKeyTries } from '../../data/accounts/tries';
import { kindName } from '../../data/open/picker';
import { describeRefusal } from '../../data/refusals';

/** What the last try came to. */
type Outcome =
  | { state: 'none' }
  | { state: 'sending' }
  | { state: 'said'; good: boolean; text: string }
  /** It may have been saved as `label`; `look` is what reading the accounts said. */
  | { state: 'unknown'; label: string; look: 'reading' | 'failed' };

const MEMBERS: Record<string, string> = {
  label: 'That isn’t a name an account can have.',
  kind: 'A key of that kind can’t be added here.',
  value: 'That isn’t a key of the kind you chose.',
};

/** An answer that settles it, in words. */
function said(answer: Exclude<AddKeyAnswer, { state: 'unknown' }>, label: string): Outcome {
  if (answer.state === 'added') {
    return {
      state: 'said',
      good: true,
      text: answer.ready
        ? `${label} is added and ready to use.`
        : `The key is saved as ${label}. It can’t be used yet.`,
    };
  }
  let text: string;
  if (answer.state === 'not_sent') {
    const why = describeRefusal(answer.refusal);
    text = `The key was not saved. ${why.text} ${why.next}`;
  } else if (answer.code === 'label_in_use') {
    text = 'That name is taken. Choose another.';
  } else if (answer.code === 'forbidden') {
    text = 'The key was not saved. The kernel did not take the gateway as the owner.';
  } else if (answer.code === 'store_failed') {
    text = 'The key was not saved. The Mac couldn’t store it.';
  } else {
    const why = MEMBERS[answer.member ?? ''] ?? 'The kernel did not accept the form.';
    text = `The key was not saved. ${why}`;
  }
  return { state: 'said', good: false, text };
}

/** Clears the field when the page is hidden, left or brought back. */
function useClearedField(clear: () => void) {
  useEffect(() => {
    const hidden = () => {
      if (document.visibilityState === 'hidden') clear();
    };
    document.addEventListener('visibilitychange', hidden);
    document.addEventListener('freeze', clear);
    window.addEventListener('pagehide', clear);
    // A page the browser kept comes back as it was left.
    window.addEventListener('pageshow', clear);
    return () => {
      document.removeEventListener('visibilitychange', hidden);
      document.removeEventListener('freeze', clear);
      window.removeEventListener('pagehide', clear);
      window.removeEventListener('pageshow', clear);
    };
  }, [clear]);
}

export function AddKey({ onClose }: { onClose: () => void }) {
  const [label, setLabel] = useState('');
  const [kind, setKind] = useState<KeyKind>(KEY_KINDS[0]);
  const [filled, setFilled] = useState(false);
  const [outcome, setOutcome] = useState<Outcome>({ state: 'none' });
  const [taken, setTaken] = useState<Set<string> | null>(null);
  const accounts = useAccounts((s) => s.accounts.value);
  const field = useRef<HTMLInputElement | null>(null);
  const shown = useRef(true);

  const clear = useCallback(() => {
    if (field.current) field.current.value = '';
    setFilled(false);
  }, []);
  useClearedField(clear);
  // Leaving the screen: the field is cleared before it goes, since the
  // browser may keep a removed one for a while.
  const attach = useCallback((el: HTMLInputElement | null) => {
    if (el === null && field.current) field.current.value = '';
    field.current = el;
  }, []);
  useEffect(() => {
    shown.current = true;
    return () => {
      shown.current = false;
    };
  }, []);
  useEffect(() => {
    let wanted = true;
    void kindsTaken().then((k) => {
      if (wanted) setTaken(k);
    });
    return () => {
      wanted = false;
    };
  }, []);

  const problem = label === '' ? null : labelProblem(label, (accounts ?? []).map((a) => a.label));
  const busy = outcome.state === 'sending' || outcome.state === 'unknown';

  /** Reads the accounts, which settles a try with no answer. */
  const look = async (name: string) => {
    setOutcome({ state: 'unknown', label: name, look: 'reading' });
    const now = await readAccounts();
    if (!shown.current) return;
    if (!now.ok || !now.value.refreshed) {
      setOutcome({ state: 'unknown', label: name, look: 'failed' });
      return;
    }
    void useAccounts.getState().load();
    if (now.value.accounts.some((a) => a.label === name)) {
      setLabel('');
      setOutcome({
        state: 'said',
        good: true,
        text: `The answer was lost, but the key was saved: ${name} is there.`,
      });
    } else {
      setOutcome({
        state: 'said',
        good: false,
        text:
          `The answer was lost, and ${name} isn’t among your accounts, so the key was probably not saved. ` +
          'You can add it again under the same name: if it was saved after all, that is refused and changes nothing.',
      });
    }
  };

  const submit = async () => {
    const value = field.current?.value.trim() ?? '';
    clear();
    setOutcome({ state: 'sending' });
    const answer = await addKey(label, kind, value);
    void useKeyTries.getState().load();
    if (!shown.current) return;
    // Anything typed since goes too: the answer ends the try.
    clear();
    if (answer.state === 'unknown') return look(label);
    if (answer.state === 'added') {
      setLabel('');
      void useAccounts.getState().load();
    }
    // Added somewhere else since this list was read.
    if (answer.state === 'refused' && answer.code === 'label_in_use') {
      void useAccounts.getState().load();
    }
    setOutcome(said(answer, label));
  };

  return (
    <form
      className="accounts-cap accounts-item"
      aria-label="Add an API key"
      autoComplete="off"
      onSubmit={(e) => {
        e.preventDefault();
        if (!busy && accounts !== null && label !== '' && !problem && filled) void submit();
      }}
    >
      <strong>Add an API key</strong>
      <label>
        Name
        <input
          type="text"
          autoComplete="off"
          autoCapitalize="none"
          autoCorrect="off"
          spellCheck={false}
          placeholder="For example, work"
          value={label}
          disabled={busy}
          onChange={(e) => setLabel(e.target.value)}
        />
      </label>
      {problem && <p className="accounts-problem">{problem}</p>}
      <label>
        Kind
        <select
          value={kind}
          disabled={busy}
          onChange={(e) => setKind(KEY_KINDS.find((k) => k === e.target.value) ?? KEY_KINDS[0])}
        >
          {KEY_KINDS.map((k) => (
            <option key={k} value={k}>
              {kindName(k)}
            </option>
          ))}
        </select>
      </label>
      {taken && !taken.has(kind) && (
        <p className="accounts-detail">
          No agent set up on this Mac takes this kind, so no chat could use it yet.
        </p>
      )}
      <label>
        Key
        <input
          ref={attach}
          type="password"
          autoComplete="off"
          autoCapitalize="none"
          autoCorrect="off"
          spellCheck={false}
          data-1p-ignore="true"
          data-lpignore="true"
          data-bwignore="true"
          placeholder="Paste the key"
          disabled={busy}
          onInput={(e) => setFilled(e.currentTarget.value.trim() !== '')}
        />
      </label>
      <p className="accounts-detail">
        It goes straight to the Mac and is never shown again. Leaving Mitzo clears this field.
      </p>
      {accounts === null && (
        <p className="accounts-detail">You can add a key once your accounts have been read.</p>
      )}
      <div className="accounts-actions">
        {outcome.state !== 'unknown' && (
          <button
            type="submit"
            disabled={busy || accounts === null || label === '' || problem !== null || !filled}
          >
            {outcome.state === 'sending' ? 'Adding…' : 'Add the key'}
          </button>
        )}
        {outcome.state === 'unknown' && outcome.look === 'failed' && (
          <button type="button" onClick={() => void look(outcome.label)}>
            Check the accounts again
          </button>
        )}
        <button type="button" disabled={outcome.state === 'sending'} onClick={onClose}>
          Close
        </button>
      </div>
      {outcome.state === 'said' && (
        <p
          className={`chat-status-message${outcome.good ? '' : ' chat-status-message--error'}`}
          role={outcome.good ? 'status' : 'alert'}
        >
          {outcome.text}
        </p>
      )}
      {outcome.state === 'unknown' && (
        <p className="chat-status-message chat-status-message--error" role="alert">
          The key may have been saved.{' '}
          {outcome.look === 'reading'
            ? 'Checking the accounts…'
            : 'The accounts couldn’t be checked just now. Check them before you try again.'}
        </p>
      )}
    </form>
  );
}
