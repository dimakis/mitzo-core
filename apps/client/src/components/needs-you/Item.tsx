// One Needs-you item: its kind, its chat, why it waits and for how long, and
// the commands that resolve it. The Needs-you list shows every item; a chat
// shows its own (MVP 1 line 3.9), from the same store and with the same
// controls, so the two can never disagree.

import { memo, useEffect, useRef, useState } from 'react';
import { Link } from 'react-router-dom';
import { ActionOutcome } from '../chat/ActionOutcome';
import { ContinueElsewhere } from './ContinueElsewhere';
import { relativeTime } from '../../data/chat/describe';
import { chatName } from '../../data/chat/model';
import { askAgainId } from '../../data/chat/outbox';
import { actionKey, selectChat, useChat, wasAskedAgain } from '../../data/chat/store';
import type { NeedsYouItem, Resolve } from '../../data/gateway';
import { itemSentence, kindTitle, resolveLabel } from '../../data/needs-you/describe';
import { useNeedsYou } from '../../data/needs-you/store';
import { describeRefusal } from '../../data/refusals';
import '../../styles/needs-you.css';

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
        placeholder="Requests"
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

/** Where an item waits: its chat or background run, or Mitzo itself, which has no page. */
export function usePlace(item: NeedsYouItem): { name: string; to?: string } {
  const session = useChat((s) => (item.session ? s.sessions[item.session] : undefined));
  if (!item.session) return { name: 'Mitzo' };
  return {
    name: session ? chatName(session) : `Chat ${item.session}`,
    to: `/${session?.run ? 'pipelines' : 'chats'}/${encodeURIComponent(item.session)}`,
  };
}

/**
 * In place of Approve, which is only where the whole request is (docs/kernel.md,
 * revision 24): an item does not carry it. Opens the page that has it, at that request.
 */
function ReviewRequest({ item, op }: { item: NeedsYouItem; op: unknown }) {
  const { to } = usePlace(item);
  return to && typeof op === 'string' ? (
    <Link className="needs-you-action" to={`${to}?approval=${encodeURIComponent(op)}`}>
      Review request
    </Link>
  ) : null;
}

/** The commands that resolve an item, and what became of them. */
export function ItemControls({ item }: { item: NeedsYouItem }) {
  return (
    <>
      <div className="needs-you-actions">
        {item.resolve.map((r, i) =>
          r.by === 'command' ? (
            r.command.method === 'op.approve' ? (
              <ReviewRequest key={i} item={item} op={r.command.op} />
            ) : r.needs?.includes('account') ? (
              <ContinueElsewhere key={i} item={item} r={r} actionKey={itemKey(item)} />
            ) : (
              <CommandButton key={i} item={item} r={r} />
            )
          ) : r.by === 'outside' ? (
            <p key={i} className="needs-you-outside">
              {resolveLabel(r)}
              {r.action === 'sign_in_again' && (
                <>
                  {' '}
                  <Link to="/accounts">Show me how</Link>
                </>
              )}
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
    </>
  );
}

export const Item = memo(function Item({
  item,
  now,
  opened,
  inChat = false,
}: {
  item: NeedsYouItem;
  now: number;
  /** Opened from a notification (`?item=`): shown and focused. */
  opened: boolean;
  /** Shown in its own chat: the link to that chat is left out. */
  inChat?: boolean;
}) {
  const { name, to } = usePlace(item);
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
      {inChat ? null : to ? (
        <Link className="needs-you-where" to={to}>
          {name}
        </Link>
      ) : (
        <span className="needs-you-where">{name}</span>
      )}
      <p className="needs-you-sentence">{itemSentence(item)}</p>
      <ItemControls item={item} />
    </li>
  );
});

