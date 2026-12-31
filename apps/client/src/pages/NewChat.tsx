// Opening a chat: the sheet (docs/app.md sections 4.5 and 4.9; slice 13).
// The harness, account and model are chosen here, once: version 1 does not
// change the model mid-session. Every choice offered is the kernel's: the
// admitted manifests and the enrolled accounts. An account that cannot be
// used is shown, disabled, with its reason. Names are shown; identifiers
// only under "Details".

import { useEffect, useId, useMemo, useState } from 'react';
import { Link, useNavigate } from 'react-router-dom';
import { Icon } from '../components/chat/Icon';
import { capReached, capText, requests } from '../data/accounts/describe';
import { useAccounts } from '../data/accounts/store';
import { describeRefusal } from '../data/refusals';
import { kindName, MISSING_CAPABILITY, pickerChoices, type Capability } from '../data/open/picker';
import {
  DEFAULT_BUDGET,
  WORKING_COPY_INSTRUCTIONS,
  instructionsDigest,
  useOpen,
  type Mode,
  type Source,
} from '../data/open/store';
import type { Refusal } from '../data/gateway';
import { useSession } from '../data/store';
import '../styles/chat-shared.css';
import '../styles/new-chat.css';

const MODES: { mode: Mode; name: string }[] = [
  { mode: 'ask', name: 'Ask' },
  { mode: 'agent', name: 'Agent' },
  { mode: 'auto', name: 'Auto' },
];

const CAPABILITY_NAMES: Record<Capability, string> = {
  steering: 'Steering',
  interrupt_stops_tools: 'Stop ends a running tool',
  resume_across_accounts: 'Resume on another account',
};

/** "Couldn't check" for a source that failed, with its name (rule 3). */
function Unchecked({ name, source }: { name: string; source: Source<unknown> }) {
  if (source.state !== 'failed') return null;
  const d = describeRefusal(source.refusal);
  return (
    <p className="chat-status-message chat-status-message--error" role="alert">
      Couldn’t check {name}. {d.text} {d.next}
    </p>
  );
}

function RefusalLine({ refusal, stage }: { refusal: Refusal; stage?: string }) {
  const d = describeRefusal(refusal);
  const what = stage === 'working_copy' ? 'No working copy was made.' : 'The chat did not open.';
  return (
    <>
      <strong>{what}</strong> {d.text} {d.next}
    </>
  );
}

/** The day's count beside the budget: a new chat spends from both. */
function DayLine() {
  const day = useAccounts((s) => s.day);
  const follow = useAccounts((s) => s.follow);
  useEffect(() => follow(), [follow]);
  return (
    <p className="new-chat-option-detail">
      {day.value && `Today: ${requests(day.value.count)}. ${capText(day.value)} `}
      {day.value &&
        capReached(day.value) &&
        'The cap is reached: this chat’s requests are refused until the next day, or until you raise it. '}
      {day.refusal && `Couldn’t read today’s usage. ${describeRefusal(day.refusal).text} `}
      <Link to="/accounts">Accounts and usage</Link>
    </p>
  );
}

export function NewChat() {
  const navigate = useNavigate();
  const manifests = useOpen((s) => s.manifests);
  const accounts = useOpen((s) => s.accounts);
  const repositories = useOpen((s) => s.repositories);
  const attempt = useOpen((s) => s.attempt);
  const load = useOpen((s) => s.load);
  const open = useOpen((s) => s.open);
  const retry = useOpen((s) => s.retry);
  const dismiss = useOpen((s) => s.dismiss);
  const kernel = useSession((s) => s.kernel);
  const ids = useId();

  useEffect(() => {
    // A fresh sheet: a past attempt that opened or was refused is not shown
    // again. One whose answer was lost stays, to be settled.
    useOpen.getState().fresh();
    void load();
  }, [load]);

  const choices = useMemo(
    () =>
      manifests.state === 'loaded' && accounts.state === 'loaded'
        ? pickerChoices(manifests.value, accounts.value)
        : [],
    [manifests, accounts],
  );

  const [harnessPick, setHarness] = useState<string>();
  const [accountPick, setAccount] = useState<string>();
  const [modelPick, setModel] = useState<string>();
  const [mode, setMode] = useState<Mode>('agent');
  const [budget, setBudget] = useState(String(DEFAULT_BUDGET));
  const [repository, setRepository] = useState('');

  // What is chosen now: the owner's pick where it is still offered, or the
  // first that can be chosen.
  const harness = choices.find((h) => h.harness === harnessPick) ?? choices[0];
  const usable = harness?.accounts.filter((a) => a.usable) ?? [];
  const account = usable.find((a) => a.label === accountPick) ?? usable[0];
  const model = account?.models.includes(modelPick ?? '') ? modelPick : account?.models[0];
  const budgetValue = Number(budget);
  const budgetOk = Number.isSafeInteger(budgetValue) && budgetValue > 0;
  const repoNames = repositories.state === 'loaded' ? repositories.value : [];

  const sending = attempt?.state === 'sending';
  const unsettled = attempt?.state === 'uncertain';
  const connected = kernel?.state === 'connected';
  const why = unsettled
    ? 'The last open may have happened. Try it again, or start over, before opening another.'
    : !connected
    ? describeRefusal({ source: 'gateway', code: 'kernel_unreachable' }).text
    : !harness
      ? 'No harness is admitted.'
      : !account
        ? 'No account can be used with this harness.'
        : !model
          ? 'No model is offered for this account.'
          : !budgetOk
            ? 'The budget is a whole number of requests above zero.'
            : null;
  const canOpen = !why && !sending;

  const submit = async () => {
    if (!canOpen || !harness || !account || !model) return;
    const session = await open({
      harness: harness.harness,
      account: account.label,
      model,
      mode,
      budget: budgetValue,
      ...(repository ? { repository } : {}),
    });
    if (session) navigate(`/chats/${encodeURIComponent(session)}`);
  };

  const again = async () => {
    const session = await retry();
    if (session) navigate(`/chats/${encodeURIComponent(session)}`);
  };

  const loading = manifests.state === 'loading' || accounts.state === 'loading';
  const lacking = harness
    ? (Object.keys(CAPABILITY_NAMES) as Capability[]).filter((c) => !harness.capabilities[c])
    : [];

  return (
    <div className="new-chat-page">
      <header className="new-chat-header">
        <Link className="header-action" aria-label="Back to chats" to="/chats">
          <Icon name="back" />
        </Link>
        <h1>New chat</h1>
      </header>
      <form
        className="new-chat-sheet"
        aria-label="New chat"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <Unchecked name="the harnesses" source={manifests} />
        <Unchecked name="the accounts" source={accounts} />
        <Unchecked name="the repositories" source={repositories} />
        {loading && <p role="status">Reading what the kernel admits…</p>}

        {choices.length > 0 && (
          <fieldset className="new-chat-group">
            <legend>Harness</legend>
            {choices.map((h) => (
              <label key={h.harness} className="new-chat-option">
                <input
                  type="radio"
                  name="harness"
                  value={h.harness}
                  checked={h.harness === harness?.harness}
                  onChange={() => setHarness(h.harness)}
                />
                <span className="new-chat-option-name">{h.harness}</span>
              </label>
            ))}
            {lacking.length > 0 && (
              <ul className="new-chat-capabilities" aria-label="What this harness cannot do">
                {lacking.map((c) => (
                  <li key={c}>
                    <strong>{CAPABILITY_NAMES[c]}: not available.</strong> {MISSING_CAPABILITY[c]}
                  </li>
                ))}
              </ul>
            )}
          </fieldset>
        )}

        {harness && (
          <fieldset className="new-chat-group">
            <legend>Account</legend>
            {harness.accounts.length === 0 && <p>No account is enrolled.</p>}
            {harness.accounts.map((a) => {
              const reasonId = `${ids}-account-${a.label}`;
              return (
                <label key={a.label} className="new-chat-option" data-disabled={!a.usable || undefined}>
                  <input
                    type="radio"
                    name="account"
                    value={a.label}
                    disabled={!a.usable}
                    checked={a.usable && a.label === account?.label}
                    aria-describedby={reasonId}
                    onChange={() => setAccount(a.label)}
                  />
                  <span className="new-chat-option-name">{a.label}</span>
                  <span className="new-chat-option-detail" id={reasonId}>
                    {kindName(a.kind)}
                    {!a.usable && (
                      <>
                        {' · '}
                        {a.why} {a.next}
                      </>
                    )}
                  </span>
                </label>
              );
            })}
            {harness.kindsWithoutAccount.map((k) => (
              <p key={k} className="new-chat-option-detail">
                {kindName(k)}: no account of this kind is enrolled yet.
              </p>
            ))}
          </fieldset>
        )}

        {account && (
          <fieldset className="new-chat-group">
            <legend>Model</legend>
            {account.models.map((m) => (
              <label key={m} className="new-chat-option">
                <input
                  type="radio"
                  name="model"
                  value={m}
                  checked={m === model}
                  onChange={() => setModel(m)}
                />
                <span className="new-chat-option-name">{m}</span>
              </label>
            ))}
            <p className="new-chat-option-detail">The model stays for the life of the chat.</p>
          </fieldset>
        )}

        <fieldset className="new-chat-group">
          <legend>Mode</legend>
          {MODES.map((m) => (
            <label key={m.mode} className="new-chat-option">
              <input
                type="radio"
                name="mode"
                value={m.mode}
                checked={m.mode === mode}
                onChange={() => setMode(m.mode)}
              />
              <span className="new-chat-option-name">{m.name}</span>
            </label>
          ))}
          <p className="new-chat-option-detail">The mode can be changed at any time.</p>
        </fieldset>

        <fieldset className="new-chat-group">
          <legend>Repository</legend>
          <label className="new-chat-field">
            <span>Working copy</span>
            <select value={repository} onChange={(e) => setRepository(e.target.value)}>
              <option value="">None</option>
              {repoNames.map((r) => (
                <option key={r} value={r}>
                  {r}
                </option>
              ))}
            </select>
          </label>
          <p className="new-chat-option-detail">
            {repository
              ? 'The chat gets a copy of its own, made before it opens. It commits there.'
              : 'The chat has no repository.'}
          </p>
        </fieldset>

        <fieldset className="new-chat-group">
          <legend>Budget</legend>
          <label className="new-chat-field">
            <span>Model requests</span>
            <input
              type="number"
              inputMode="numeric"
              min={1}
              step={1}
              value={budget}
              onChange={(e) => setBudget(e.target.value)}
            />
          </label>
          <DayLine />
        </fieldset>

        <p className="new-chat-option-detail">
          {repository
            ? "This chat is told to read its repository's AGENTS.md and CLAUDE.md first. No knowledge publication is attached yet."
            : 'No knowledge publication is attached yet: this chat opens without standing instructions.'}
        </p>

        {attempt?.state === 'refused' && attempt.refusal && (
          <p className="chat-status-message chat-status-message--error" role="alert">
            <RefusalLine refusal={attempt.refusal} stage={attempt.stage} />
          </p>
        )}
        {attempt?.state === 'uncertain' && attempt.refusal && (
          <div className="chat-status-message chat-status-message--action" role="alert">
            <span>
              <strong>The answer was lost: it may have happened.</strong>{' '}
              {describeRefusal(attempt.refusal).text} Trying again opens no second chat. Starting
              over forgets it: if it did open, that chat stays in the list.
            </span>
            <button type="button" onClick={() => void again()}>
              Try again
            </button>
            <button type="button" onClick={() => dismiss()}>
              Start over
            </button>
          </div>
        )}

        <details className="new-chat-details">
          <summary>Details</summary>
          <dl>
            {repository && (
              <>
                <dt>Instructions</dt>
                <dd>{WORKING_COPY_INSTRUCTIONS.text}</dd>
              </>
            )}
            <dt>Instructions digest</dt>
            <dd>
              <code>{instructionsDigest(repository !== '')}</code>
            </dd>
            {attempt?.copy && (
              <>
                <dt>Working copy</dt>
                <dd>
                  <code>{attempt.copy.path}</code>
                </dd>
              </>
            )}
            {attempt?.envelope && (
              <>
                <dt>Command ID</dt>
                <dd>
                  <code>{attempt.envelope.id}</code>
                </dd>
              </>
            )}
            {attempt?.session && (
              <>
                <dt>Session</dt>
                <dd>
                  <code>{attempt.session}</code>
                </dd>
              </>
            )}
          </dl>
        </details>

        <div className="new-chat-actions">
          {why && (
            <p className="new-chat-option-detail" role="status">
              {why}
            </p>
          )}
          <button type="submit" className="new-chat-open" disabled={!canOpen}>
            {sending ? 'Opening…' : 'Open chat'}
          </button>
        </div>
      </form>
    </div>
  );
}
