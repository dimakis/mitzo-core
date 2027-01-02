// A new chat's settings, from today's components/QuickChatSettings.tsx: a row
// for each choice with its value, and the choice's own page behind it. The
// rows today's app has and this one does not (thinking level, agent, where it
// runs, new-chat defaults) have nothing behind them in the kernel yet.

import { useEffect, useLayoutEffect, useRef, type KeyboardEvent, type ReactNode } from 'react';
import { Link } from 'react-router-dom';
import { capReached, capText, requests } from '../../data/accounts/describe';
import { useAccounts } from '../../data/accounts/store';
import { shortRevision } from '../../data/open/instructions';
import { kindName } from '../../data/open/picker';
import type { Source } from '../../data/open/store';
import { describeRefusal } from '../../data/refusals';
import { Icon } from './Icon';
import { ModePills } from './ModeControl';
import {
  harnessName,
  pick,
  usePicks,
  type Offer,
  type resolvePicks,
} from './newChatChoices';
import { SettingsPanelHead } from './SettingsHeader';

/** The settings' pages. `main` has the rows. */
export type SettingsPage = 'main' | 'account' | 'model' | 'software' | 'repository' | 'knowledge' | 'more';

const TITLES: Record<SettingsPage, string> = {
  main: 'Chat settings',
  account: 'Account',
  model: 'Model',
  software: 'Agent software',
  repository: 'Repository',
  knowledge: 'Knowledge',
  more: 'More options',
};

/** The maker's mark beside a model, as today's components/SettingsBrandMark.tsx. */
function ModelMark({ model }: { model: string }) {
  const brand = /\bclaude\b/i.test(model)
    ? 'claude'
    : /\b(gpt|chatgpt|codex|o[134])\b/i.test(model)
      ? 'openai'
      : null;
  return brand && <span className={`model-brand model-brand--${brand}`} aria-hidden="true" />;
}

interface Choice {
  id: string;
  label: string;
  /** Why it cannot be chosen. */
  why?: string;
  mark?: ReactNode;
}

function Choices({
  title,
  value,
  choices,
  locked,
  onChange,
}: {
  title: string;
  value: string | undefined;
  choices: Choice[];
  locked: boolean;
  onChange: (id: string) => void;
}) {
  return (
    <div className="quick-settings-choices" role="group" aria-label={title}>
      {choices.map((c) => (
        <button
          key={c.id}
          type="button"
          className="quick-settings-choice"
          aria-pressed={c.id === value}
          disabled={locked || c.why !== undefined}
          onClick={() => onChange(c.id)}
        >
          <span>
            {c.mark}
            <span>
              {c.label}
              {c.why && <small>{c.why}</small>}
            </span>
          </span>
          {c.id === value && <Icon name="check" size={16} />}
        </button>
      ))}
    </div>
  );
}

/** What could not be read, with its reason and another try. */
function Unread({
  what,
  source,
  onRetry,
}: {
  what: string;
  source: Source<unknown>;
  onRetry: () => void;
}) {
  if (source.state !== 'failed') return null;
  const d = describeRefusal(source.refusal);
  return (
    <>
      <p className="quick-settings-note" role="alert">
        Couldn’t read {what}. {d.text} {d.next}
      </p>
      <button type="button" className="quick-settings-action" onClick={onRetry}>
        Try again
      </button>
    </>
  );
}

/** The day's count beside the budget: a new chat spends from both. */
function DayLine() {
  const day = useAccounts((s) => s.day);
  const follow = useAccounts((s) => s.follow);
  useEffect(() => follow(), [follow]);
  return (
    <p className="quick-settings-note">
      {day.value && `Today: ${requests(day.value.count)}. ${capText(day.value)} `}
      {day.value &&
        capReached(day.value) &&
        'The cap is reached: this chat’s requests are refused until the next day, or until you raise it. '}
      {day.refusal && `Couldn’t read today’s usage. ${describeRefusal(day.refusal).text} `}
      <Link to="/accounts">Accounts and usage</Link>
    </p>
  );
}

export function NewChatSettings({
  page,
  onPage,
  onClose,
  onRetry,
  offers,
  chosen,
  accounts,
  repositories,
  knowledge,
  locked,
}: {
  page: SettingsPage;
  onPage: (page: SettingsPage) => void;
  onClose: () => void;
  onRetry: () => void;
  offers: Offer[];
  chosen: ReturnType<typeof resolvePicks>;
  /** What the accounts are read from: the one that failed, if either did. */
  accounts: Source<unknown>;
  repositories: Source<string[]>;
  /** The revision a chat opened now starts with, or why there is none. */
  knowledge: Source<string>;
  /** While the chat is being opened, or may have been: these are its choices. */
  locked: boolean;
}) {
  const picks = usePicks();
  const { account, route, model } = chosen;
  const body = useRef<HTMLDivElement>(null);
  const came = useRef(page);

  // The focus goes with the page, as today: to Back, and back to the row.
  useLayoutEffect(() => {
    const from = came.current;
    came.current = page;
    if (from === page) return;
    const target =
      page === 'main'
        ? body.current?.querySelector<HTMLElement>(`[data-quick-setting="${from}"]`)
        : body.current?.parentElement?.querySelector<HTMLElement>('.quick-settings-back');
    target?.focus({ preventScroll: true });
    if (body.current) body.current.scrollTop = 0;
  }, [page]);

  // Escape leaves the page first; the next one closes the settings (useDismiss).
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key !== 'Escape' || page === 'main') return;
    e.preventDefault();
    onPage('main');
  };

  const row = (key: SettingsPage, value: string, { mark, add }: { mark?: ReactNode; add?: boolean } = {}) => (
    <button
      type="button"
      className={`quick-settings-row${add ? ' quick-settings-row--add' : ''}`}
      data-quick-setting={key}
      aria-label={`${TITLES[key]}, ${value}`}
      onClick={() => onPage(key)}
    >
      <span className="quick-settings-label">{TITLES[key]}</span>
      <span className="quick-settings-value">
        {mark}
        <span>{value}</span>
        <Icon name={add ? 'plus' : 'forward'} size={16} />
      </span>
    </button>
  );

  const names = repositories.state === 'loaded' ? repositories.value : [];
  const pages: Record<SettingsPage, () => ReactNode> = {
    main: () => (
      <>
        {row('account', account?.label ?? 'Choose account')}
        {row('model', model ?? 'Choose a model', { mark: model && <ModelMark model={model} /> })}
        {account && account.routes.length > 1 && row('software', route ? harnessName(route.harness) : 'Choose')}
        {picks.repository
          ? row('repository', picks.repository)
          : names.length > 0
            ? row('repository', 'Add repository', { add: true })
            : row('repository', repositories.state === 'loading' ? 'Loading…' : 'Unavailable')}
        {row(
          'knowledge',
          picks.knowledge === 'none'
            ? 'None'
            : knowledge.state === 'loaded'
              ? `Revision ${shortRevision(knowledge.value)}`
              : knowledge.state === 'failed'
                ? 'Unavailable'
                : 'Loading…',
        )}
        {row('more', 'Permissions & budget')}
      </>
    ),
    account: () => (
      <>
        <Choices
          title="Account"
          value={account?.label}
          choices={offers.map((o) => ({
            id: o.label,
            label: o.label,
            why: o.why && `${kindName(o.kind)}. ${o.why}`,
          }))}
          locked={locked}
          onChange={(label) => pick({ account: label, harness: undefined, model: undefined })}
        />
        <Unread what="your accounts" source={accounts} onRetry={onRetry} />
        <p className="quick-settings-note">
          {accounts.state === 'loaded' && offers.length === 0 && 'No account is set up yet. '}
          <Link to="/accounts">Accounts and usage</Link>
        </p>
      </>
    ),
    model: () =>
      route ? (
        <Choices
          title="Model"
          value={model}
          choices={route.models.map((m) => ({ id: m, label: m, mark: <ModelMark model={m} /> }))}
          locked={locked}
          onChange={(m) => pick({ model: m })}
        />
      ) : (
        <p className="quick-settings-note">Choose an account first.</p>
      ),
    software: () => (
      <Choices
        title="Agent software"
        value={route?.harness}
        choices={(account?.routes ?? []).map((r) => ({ id: r.harness, label: harnessName(r.harness) }))}
        locked={locked}
        onChange={(harness) => pick({ harness, model: undefined })}
      />
    ),
    repository: () => (
      <>
        {(names.length > 0 || picks.repository) && (
          <Choices
            title="Repository"
            value={picks.repository}
            choices={[
              { id: '', label: 'No repository' },
              ...names.map((n) => ({ id: n, label: n })),
              // The pick is always here, so it can be seen and taken back.
              ...(picks.repository && !names.includes(picks.repository)
                ? [
                    {
                      id: picks.repository,
                      label: picks.repository,
                      why: chosen.repository === undefined ? 'Not set up on the Mac now.' : undefined,
                    },
                  ]
                : []),
            ]}
            locked={locked}
            onChange={(repository) => pick({ repository })}
          />
        )}
        <Unread what="the repositories" source={repositories} onRetry={onRetry} />
        {repositories.state === 'loaded' && (
          <p className="quick-settings-note">
            {names.length > 0
              ? 'The chat works in its own copy of the repository.'
              : 'No repositories are set up on the Mac.'}
          </p>
        )}
      </>
    ),
    knowledge: () => (
      <>
        <Choices
          title="Knowledge"
          value={picks.knowledge}
          choices={[
            {
              id: 'latest',
              label: 'Your knowledge',
              why: knowledge.state === 'failed' ? 'Not available now.' : undefined,
            },
            { id: 'none', label: 'No knowledge' },
          ]}
          locked={locked}
          onChange={(id) => pick({ knowledge: id === 'none' ? 'none' : 'latest' })}
        />
        <Unread what="your knowledge" source={knowledge} onRetry={onRetry} />
        {knowledge.state === 'loaded' && (
          <p className="quick-settings-note">
            Revision {knowledge.value}. A chat keeps what it started with.
          </p>
        )}
      </>
    ),
    more: () => (
      <>
        <section className="chat-settings-group">
          <h3>Permission mode</h3>
          <ModePills mode={picks.mode} disabled={locked} onChange={(mode) => pick({ mode })} />
        </section>
        <section className="chat-settings-group">
          <h3>Budget</h3>
          <label className="quick-settings-field">
            Model requests
            <input
              type="number"
              inputMode="numeric"
              min={1}
              step={1}
              value={picks.budget}
              disabled={locked}
              aria-invalid={chosen.budget === undefined || undefined}
              onChange={(e) => pick({ budget: e.target.value })}
            />
          </label>
          {chosen.budget === undefined && (
            <p className="quick-settings-note" role="alert">
              The budget is a whole number above zero.
            </p>
          )}
          <DayLine />
        </section>
      </>
    ),
  };

  return (
    <div className="quick-settings" onKeyDown={onKeyDown}>
      <SettingsPanelHead
        title={TITLES[page]}
        onBack={page === 'main' ? undefined : () => onPage('main')}
        onClose={onClose}
      />
      <div ref={body} className="workspace-controls-content workspace-controls-content--quick">
        {page === 'main' ? (
          pages.main()
        ) : (
          <div className="quick-settings-editor" role="region" aria-label={`${TITLES[page]} options`}>
            {pages[page]()}
            {locked && page !== 'more' && (
              <p className="quick-settings-note" role="status">
                This setting is locked for this chat.
              </p>
            )}
          </div>
        )}
      </div>
      <div className="workspace-controls-footer">
        <span className="quick-settings-footer-note">For this chat</span>
        <button type="button" onClick={onClose}>
          Done <Icon name="check" />
        </button>
      </div>
    </div>
  );
}
