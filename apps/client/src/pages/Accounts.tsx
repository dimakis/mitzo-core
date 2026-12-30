// Accounts and usage (docs/app.md section 4.9; slice 24): the day's model
// requests and their cap, which the owner sets, changes or removes here;
// every enrolled account with its state; and each live chat's own count and
// budget, which the owner can raise before it runs out.
// Every number is the kernel's. It counts for each chat and for the day, not
// for each account, and the screen says so.

import { useEffect, useState } from 'react';
import { Link } from 'react-router-dom';
import { ActionOutcome } from '../components/chat/ActionOutcome';
import { Icon } from '../components/chat/Icon';
import { useAccounts, type ChatUsage, type DayUsage, type Reading } from '../data/accounts/store';
import { useChat } from '../data/chat/store';
import type { NeedsYouItem } from '../data/gateway';
import { ACCESS_REASONS } from '../data/needs-you/describe';
import { useNeedsYou } from '../data/needs-you/store';
import { kindName, type AccountView } from '../data/open/picker';
import { describeRefusal } from '../data/refusals';
import '../styles/chat-shared.css';
import '../styles/chat-list.css';
import '../styles/accounts.css';

/** The action key of the cap's commands: one change at a time. */
const CAP_KEY = 'cap:installation';

const requests = (n: number) => `${n.toLocaleString()} model request${n === 1 ? '' : 's'}`;

function Unread({ what, reading }: { what: string; reading: Reading<unknown> }) {
  if (!reading.refusal) return null;
  const { text, next } = describeRefusal(reading.refusal);
  return (
    <p className="chat-status-message chat-status-message--error" role="alert">
      Couldn’t read {what}
      {reading.value === null ? '.' : ' again; showing the last answer.'} {text} {next}
    </p>
  );
}

function Cap({ day }: { day: DayUsage }) {
  const [value, setValue] = useState('');
  const [done, setDone] = useState('');
  const command = useChat((s) => s.command);
  const sending = useChat((s) => s.actions[CAP_KEY]?.state === 'sending');
  const load = useAccounts((s) => s.load);
  const cap = Number(value);
  const valid = /^[0-9]+$/.test(value) && Number.isSafeInteger(cap);
  const send = async (to: number | null) => {
    setDone('');
    // Admitted: the kernel wrote it, with its receipt.
    if (!(await command(CAP_KEY, { method: 'budget.set_cap', value: to }))) return;
    setValue('');
    setDone(to === null ? 'The daily cap is removed.' : `The daily cap is now ${requests(to)}.`);
    await load();
  };
  return (
    <form
      className="accounts-cap"
      aria-label="Daily cap"
      onSubmit={(e) => {
        e.preventDefault();
        if (valid && !sending) void send(cap);
      }}
    >
      <label>
        {day.cap === undefined ? 'Set a daily cap' : 'Change the daily cap'}
        <input
          type="number"
          inputMode="numeric"
          min={0}
          step={1}
          placeholder="Model requests"
          value={value}
          onChange={(e) => setValue(e.target.value)}
        />
      </label>
      <div className="accounts-actions">
        <button type="submit" disabled={sending || !valid}>
          {day.cap === undefined ? 'Set the cap' : 'Change the cap'}
        </button>
        {day.cap !== undefined && (
          <button type="button" disabled={sending} onClick={() => void send(null)}>
            Remove the cap
          </button>
        )}
      </div>
      {done && (
        <p className="chat-status-message" role="status">
          {done}
        </p>
      )}
      <ActionOutcome actionKey={CAP_KEY} className="chat-status-message" />
    </form>
  );
}

/**
 * One live chat's count, and its budget to change: a new total, not an
 * addition, as the kernel takes it.
 */
function Chat({ chat }: { chat: ChatUsage }) {
  const key = `budget:${chat.session}`;
  const [value, setValue] = useState('');
  const [done, setDone] = useState('');
  const command = useChat((s) => s.command);
  const sending = useChat((s) => s.actions[key]?.state === 'sending');
  const live = useChat((s) => s.sessions[chat.session]?.view.session_revision);
  const load = useAccounts((s) => s.load);
  const budget = Number(value);
  const valid = /^[0-9]+$/.test(value) && Number.isSafeInteger(budget) && budget > 0;
  const send = async () => {
    setDone('');
    const admitted = await command(key, {
      method: 'budget.set_session',
      session: chat.session,
      // A revision only goes up, so the higher of the two is the newer.
      expect: Math.max(chat.revision, live ?? 0),
      value: budget,
    });
    if (admitted) {
      setValue('');
      setDone(`The budget is now ${requests(budget)}.`);
    }
    await load();
  };
  return (
    <li className="accounts-chat">
      <div className="accounts-chat-line">
        <Link to={`/chats/${encodeURIComponent(chat.session)}`}>{chat.name}</Link>
        <span className="accounts-detail">
          {chat.spent.toLocaleString()} of {requests(chat.budget)}
        </span>
      </div>
      <details className="accounts-signin">
        <summary>Change the budget</summary>
        <form
          className="accounts-cap"
          aria-label={`Budget of ${chat.name}`}
          onSubmit={(e) => {
            e.preventDefault();
            if (valid && !sending) void send();
          }}
        >
          <label>
            New budget in total
            <input
              type="number"
              inputMode="numeric"
              min={1}
              step={1}
              placeholder="Model requests"
              value={value}
              onChange={(e) => setValue(e.target.value)}
            />
          </label>
          {valid && budget <= chat.spent && (
            <p className="accounts-detail">
              This chat has already used {requests(chat.spent)}, so its next one would be refused.
            </p>
          )}
          <div className="accounts-actions">
            <button type="submit" disabled={sending || !valid}>
              Set the budget
            </button>
          </div>
          {done && (
            <p className="chat-status-message" role="status">
              {done}
            </p>
          )}
          <ActionOutcome actionKey={key} className="chat-status-message" />
        </form>
      </details>
    </li>
  );
}

const STATES: Record<AccountView['state'], string> = {
  usable: 'Ready to use',
  expired: 'Expired. Nothing renews it.',
  refused: 'Refused by the provider.',
  not_enrolled: 'Not enrolled.',
};

/** How to sign in again at the Mac. */
function SignInAgain({ account, open }: { account: AccountView; open: boolean }) {
  return (
    <details className="accounts-signin" open={open}>
      <summary>Sign in again</summary>
      <p>On the Mac, in the Mitzo repository, run this and paste the new credential when asked:</p>
      <pre>
        <code>{`scripts/app-install/app-install.sh enrol ${account.label} --kind ${account.kind}`}</code>
      </pre>
      {account.kind === 'anthropic-oauth' && (
        <p>
          <code>claude setup-token</code> prints a new one for a Claude subscription.
        </p>
      )}
      <p>A chat that is already open uses it once you restart its agent.</p>
    </details>
  );
}

function Account({ account, items }: { account: AccountView; items: NeedsYouItem[] }) {
  // What the provider last said, chat by chat: the kernel's own state for an
  // account does not change when a provider refuses a request.
  const refusals = items.filter(
    (i) => i.kind === 'model_access' && i.detail.account === account.label,
  );
  const signIn =
    account.state === 'expired' ||
    account.state === 'refused' ||
    refusals.some((i) => i.reason === 'credential_refused' || i.reason === 'credential_expired');
  return (
    <li className="accounts-item" aria-label={account.label}>
      <strong>{account.label}</strong>
      <p className="accounts-detail">
        {kindName(account.kind)}
        {account.expiry !== undefined &&
          ` · ${account.state === 'expired' ? 'Expired' : 'Expires'} ${new Date(account.expiry).toLocaleString()}`}
      </p>
      {refusals.length === 0 ? (
        <p className="accounts-detail">{STATES[account.state]}</p>
      ) : (
        [...new Set(refusals.map((i) => i.reason))].map((reason) => (
          <p key={reason} className="accounts-problem">
            {ACCESS_REASONS[reason] ?? reason} <Link to="/needs-you">Open Needs you</Link>
          </p>
        ))
      )}
      {account.state !== 'not_enrolled' && <SignInAgain account={account} open={signIn} />}
    </li>
  );
}

const NO_ITEMS: NeedsYouItem[] = [];

export function Accounts() {
  const accounts = useAccounts((s) => s.accounts);
  const day = useAccounts((s) => s.day);
  const chats = useAccounts((s) => s.chats);
  const follow = useAccounts((s) => s.follow);
  const items = useNeedsYou((s) => s.view?.items ?? NO_ITEMS);
  useEffect(() => follow(), [follow]);
  const used = [...(chats.value ?? [])].sort((a, b) => b.spent - a.spent);

  return (
    <div className="session-list-page workspace-page conversation-library accounts-page">
      <header className="session-list-header">
        <div className="session-list-header-title">
          <Link className="header-action" aria-label="Back to chats" to="/">
            <Icon name="back" />
          </Link>
          <h1>Accounts and usage</h1>
        </div>
      </header>
      <div className="session-list-scroll">
        <section aria-label="Today">
          <p className="conversation-list-caption">Today</p>
          <Unread what="today’s usage" reading={day} />
          {day.value && (
            <div className="accounts-item">
              <strong>{requests(day.value.count)}</strong>
              <p className="accounts-detail">
                {day.value.cap === undefined
                  ? 'No daily cap.'
                  : `Daily cap: ${requests(day.value.cap)}.`}
              </p>
              <Cap day={day.value} />
            </div>
          )}
        </section>
        <section aria-label="Accounts">
          <p className="conversation-list-caption">Accounts</p>
          <Unread what="the accounts" reading={accounts} />
          {accounts.value?.length === 0 && (
            <p className="accounts-detail">No account is enrolled.</p>
          )}
          <ul className="accounts-list">
            {accounts.value?.map((a) => <Account key={a.label} account={a} items={items} />)}
          </ul>
        </section>
        <section aria-label="Chats">
          <p className="conversation-list-caption">Open chats</p>
          <Unread what="the chats’ usage" reading={chats} />
          {chats.value?.length === 0 && <p className="accounts-detail">No chat is open.</p>}
          <ul className="accounts-list">
            {used.map((c) => (
              <Chat key={c.session} chat={c} />
            ))}
          </ul>
          <p className="accounts-detail">
            Requests are counted for each chat and for the day, not for each account.
          </p>
        </section>
      </div>
    </div>
  );
}
