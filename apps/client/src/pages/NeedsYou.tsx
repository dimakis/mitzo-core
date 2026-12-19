// Needs you (docs/app.md section 4.2): everything waiting on the owner, in
// two groups, blocking an agent first. Each source says when it could not be
// checked, and its items are then the last it gave. Each item names its
// chat, why it waits, for how long, and the commands that resolve it.

import { memo, useEffect, useRef, useState } from 'react';
import { Link, useSearchParams } from 'react-router-dom';
import { ActionOutcome } from '../components/chat/ActionOutcome';
import { MitzoBrand } from '../components/shell';
import { TabBar } from '../components/TabBar';
import { relativeTime } from '../data/chat/describe';
import { chatName } from '../data/chat/model';
import { askAgainId } from '../data/chat/outbox';
import { actionKey, selectChat, useChat, wasAskedAgain } from '../data/chat/store';
import type { NeedsYouItem, Resolve } from '../data/gateway';
import { itemSentence, kindTitle, resolveLabel, sourceText } from '../data/needs-you/describe';
import { useNeedsYou } from '../data/needs-you/store';
import { describeRefusal } from '../data/refusals';
import '../styles/chat-shared.css';
import '../styles/chat-list.css';
import '../styles/needs-you.css';

/** The action key an item's command goes under: an approval shares its chat card's. */
export function itemKey(item: NeedsYouItem): string {
  const op = item.detail.op;
  if (item.kind === 'approval_waiting' && item.session && typeof op === 'string') {
    return actionKey.op(item.session, op);
  }
  return actionKey.needs(item.id);
}

function CommandButton({ item, r }: { item: NeedsYouItem; r: Extract<Resolve, { by: 'command' }> }) {
  const command = useChat((s) => s.command);
  const key = itemKey(item);
  const sending = useChat((s) => s.actions[key]?.state === 'sending');
  const needs = r.needs ?? [];
  const [value, setValue] = useState('');
  const label = resolveLabel(r);
  const send = () => {
    const body: Record<string, unknown> = { ...r.command };
    for (const n of needs) body[n] = Number(value);
    void command(key, body as Parameters<typeof command>[1]);
  };
  if (needs.length === 0) {
    return (
      <button type="button" className="needs-you-action" disabled={sending} onClick={send}>
        {label}
      </button>
    );
  }
  const valid = /^[0-9]+$/.test(value);
  return (
    <span className="needs-you-value">
      <input
        type="number"
        inputMode="numeric"
        min={0}
        aria-label={`${label}: requests`}
        value={value}
        onChange={(e) => setValue(e.target.value)}
      />
      <button type="button" className="needs-you-action" disabled={sending || !valid} onClick={send}>
        {label}
      </button>
    </span>
  );
}

/**
 * "Ask again" (one standard turn asking the agent to repeat the request, once
 * for each operation) and "Not needed" (the item is dismissed for every
 * device). An approval that has expired cannot be approved: the kernel has no
 * such command in version 1. While the offer is shown, its chat's own events
 * are followed, as the chat page follows them: the log says whether the
 * operation was asked about before, here or on another device.
 */
function ApplicationButton({ item, action }: { item: NeedsYouItem; action: string }) {
  const askAgain = useChat((s) => s.askAgain);
  const dismiss = useNeedsYou((s) => s.dismiss);
  const openChat = useChat((s) => s.openChat);
  const op = typeof item.detail.op === 'string' ? item.detail.op : undefined;
  const tool = typeof item.detail.tool === 'string' ? item.detail.tool : 'the tool';
  const askKey = item.session && op ? actionKey.ask(item.session, op) : '';
  useEffect(() => {
    if (action !== 'ask_again' || !item.session) return;
    return openChat(item.session);
  }, [action, item.session, openChat]);
  // Asked here, or found in the chat's log (another device, or before a reload).
  const asked = useChat((s) => {
    const chat = item.session ? selectChat(s, item.session) : undefined;
    return (
      s.askedAgain[askKey] === true ||
      (chat !== undefined && op !== undefined && wasAskedAgain(chat, op, tool))
    );
  });
  // An ask already on its way to the gateway: the chat's outbox rows say
  // what became of it.
  const asking = useChat((s) =>
    item.session && op ? s.outbox.pending[askAgainId(item.session, op)] !== undefined : false,
  );
  // The chat's own events have not arrived yet: until they do, its log cannot
  // say whether the operation was asked about before, so the offer waits, and
  // askAgain refuses the same state (Centaur CEN-DBCB90A14FC5).
  const arrived = useChat((s) => {
    if (!item.session) return false;
    const t = s.transcripts[item.session];
    return (
      t !== undefined &&
      t.stream.state === 'live' &&
      t.chats.sessions[item.session] !== undefined
    );
  });
  const dismissing = useNeedsYou((s) => s.dismissing[item.id] === 'sending');
  if (action === 'ask_again') {
    if (!item.session || !op) return null;
    return asked ? (
      <p className="needs-you-outside">Asked the agent again.</p>
    ) : (
      <button
        type="button"
        className="needs-you-action"
        disabled={asking || !arrived}
        onClick={() => void askAgain(item.session as string, op, tool)}
      >
        {resolveLabel({ by: 'application', action })}
      </button>
    );
  }
  if (action === 'not_needed') {
    return (
      <button
        type="button"
        className="needs-you-action"
        disabled={dismissing}
        onClick={() => void dismiss(item.id)}
      >
        {resolveLabel({ by: 'application', action })}
      </button>
    );
  }
  return <p className="needs-you-outside">{resolveLabel({ by: 'application', action })}</p>;
}

function DismissOutcome({ id }: { id: string }) {
  const state = useNeedsYou((s) => s.dismissing[id]);
  if (!state || state === 'sending') return null;
  const { text, next } = describeRefusal(state);
  return (
    <p className="chat-status-message chat-status-message--error" role="alert">
      Not dismissed: {text} {next}
    </p>
  );
}

const Item = memo(function Item({
  item,
  now,
  opened,
}: {
  item: NeedsYouItem;
  now: number;
  /** Opened from a notification (`?item=`): shown and focused. */
  opened: boolean;
}) {
  const session = useChat((s) => (item.session ? s.sessions[item.session] : undefined));
  const where = item.session ? (session ? chatName(session) : `Chat ${item.session}`) : 'Mitzo';
  const ref = useRef<HTMLLIElement>(null);
  useEffect(() => {
    if (!opened || !ref.current) return;
    ref.current.scrollIntoView?.({ block: 'center' });
    ref.current.focus();
  }, [opened]);
  return (
    <li
      ref={ref}
      className="needs-you-item"
      id={item.id}
      data-kind={item.kind}
      tabIndex={-1}
      aria-current={opened ? 'true' : undefined}
    >
      <div className="needs-you-item-head">
        <span className="needs-you-kind">{kindTitle(item.kind)}</span>
        <time dateTime={new Date(item.since).toISOString()}>{relativeTime(item.since, now)}</time>
      </div>
      {item.session ? (
        <Link className="needs-you-where" to={`/chats/${encodeURIComponent(item.session)}`}>
          {where}
        </Link>
      ) : (
        <span className="needs-you-where">{where}</span>
      )}
      <p className="needs-you-sentence">{itemSentence(item)}</p>
      <div className="needs-you-actions">
        {item.resolve.map((r, i) =>
          r.by === 'command' ? (
            <CommandButton key={i} item={item} r={r} />
          ) : r.by === 'outside' ? (
            <p key={i} className="needs-you-outside">
              {resolveLabel(r)}
            </p>
          ) : (
            <ApplicationButton key={i} item={item} action={r.action} />
          ),
        )}
      </div>
      {item.kind === 'approval_expired' && item.session && typeof item.detail.op === 'string' && (
        <>
          {/* A late answer to this approval, and "Ask again", report here. */}
          <ActionOutcome
            actionKey={actionKey.op(item.session, item.detail.op)}
            className="chat-status-message"
          />
          <ActionOutcome
            actionKey={actionKey.ask(item.session, item.detail.op)}
            className="chat-status-message"
          />
        </>
      )}
      <DismissOutcome id={item.id} />
      <ActionOutcome actionKey={itemKey(item)} className="chat-status-message" />
    </li>
  );
});

export function NeedsYou() {
  const view = useNeedsYou((s) => s.view);
  const failure = useNeedsYou((s) => s.failure);
  const items = view?.items ?? [];
  const blocking = items.filter((i) => i.group === 'blocking');
  const decisions = items.filter((i) => i.group === 'decision');
  // A notification opens `?item=ID` (slice 14).
  const [params] = useSearchParams();
  const opened = params.get('item');
  // The list held may be from before the notification (the app was in the
  // background, or the stream is behind): opening an item reads the list
  // again, and only that read, or a later one, can say the item has gone.
  const refresh = useNeedsYou((s) => s.refresh);
  const readSeq = useNeedsYou((s) => s.readSeq);
  // The read that can answer for the opened item, tied to that item: a read
  // made for one item never answers for the next one opened.
  const [checkedFrom, setCheckedFrom] = useState<{ item: string; from: number } | null>(null);
  useEffect(() => {
    if (opened === null) return;
    setCheckedFrom({ item: opened, from: useNeedsYou.getState().nextReadSeq() });
    void refresh(useChat.getState().cursor);
  }, [opened, refresh]);
  const listed = opened !== null && items.some((i) => i.id === opened);
  const checked =
    checkedFrom !== null &&
    checkedFrom.item === opened &&
    readSeq >= checkedFrom.from &&
    !failure;
  const openedGone = opened !== null && !listed && checked;
  const openedChecking = opened !== null && !listed && !checked;
  // Times are as of this render; nothing ticks (FE-12).
  const now = Date.now();
  return (
    // The chat list's frame: full height inside the safe area, with its gutter.
    <div className="session-list-page workspace-page conversation-library">
      <header className="session-list-header">
        <div className="session-list-header-title">
          <MitzoBrand />
          <h1>Needs you</h1>
        </div>
      </header>
      <TabBar />
      <div className="session-list-scroll">
        {failure && (
          <p className="chat-status-message chat-status-message--error" role="alert">
            Couldn’t check the gateway: {describeRefusal(failure).text}{' '}
            {view
              ? 'Showing the last list.'
              : 'There is no list to show yet; it is read again when the connection moves on.'}
          </p>
        )}
        {view?.sources.map((s) => {
          const text = sourceText(s);
          return text ? (
            <p key={s.source} className="chat-status-message" role="status">
              {text}
            </p>
          ) : null;
        })}
        {openedGone && (
          <p className="chat-status-message" role="status">
            That item no longer needs you: it was answered or resolved.
          </p>
        )}
        {openedChecking && (
          <p className="chat-status-message" role="status">
            Checking that item…
          </p>
        )}
        {blocking.length > 0 && (
          <section aria-label="Blocking an agent">
            <p className="conversation-list-caption">Blocking an agent</p>
            <ul className="needs-you-list">
              {blocking.map((i) => (
                <Item key={i.id} item={i} now={now} opened={i.id === opened} />
              ))}
            </ul>
          </section>
        )}
        {decisions.length > 0 && (
          <section aria-label="Your decision, nothing blocked">
            <p className="conversation-list-caption">Your decision, nothing blocked</p>
            <ul className="needs-you-list">
              {decisions.map((i) => (
                <Item key={i.id} item={i} now={now} opened={i.id === opened} />
              ))}
            </ul>
          </section>
        )}
        {view && items.length === 0 && <p className="session-list-empty">Nothing needs you.</p>}
        {!view && !failure && <p className="session-list-empty">Checking…</p>}
      </div>
    </div>
  );
}
