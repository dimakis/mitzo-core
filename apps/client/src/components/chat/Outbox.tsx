// The owner's messages that the transcript does not show yet: written on
// this device and not yet with the gateway, waiting at the gateway, kept back
// by a stop, or refused. Each says what became of it (docs/app.md section
// 4.5) and offers its ways out: take it back into the composer if it was
// certainly not sent, send it, or stop the turn it waits behind (two taps,
// because stopping discards work).

import { memo, useEffect, useMemo, useState } from 'react';
import { inFlightText, messageSentence, pendingSentence } from '../../data/chat/describe';
import { canTakeBack, unsentFor, type Unsent } from '../../data/chat/outbox';
import { actionKey, selectChat, useChat } from '../../data/chat/store';
import { splitQuote } from '../../data/chat/quote';
import { ActionOutcome } from './ActionOutcome';
import { ReplyQuote } from './ReplyQuote';

/** The time now, once a minute, for "running for 12 min". */
function useMinute(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 60_000);
    return () => clearInterval(t);
  }, []);
  return now;
}

function StopTheTurn({ session }: { session: string }) {
  const [armed, setArmed] = useState(false);
  const stop = useChat((s) => s.stop);
  if (!armed) {
    return (
      <button type="button" onClick={() => setArmed(true)}>
        Stop the turn
      </button>
    );
  }
  return (
    <>
      <span>Stopping discards the turn’s work.</span>{' '}
      <button type="button" onClick={() => void stop(session)}>
        Stop it
      </button>{' '}
      <button type="button" onClick={() => setArmed(false)}>
        Keep waiting
      </button>
    </>
  );
}

const UnsentRow = memo(function UnsentRow({ session, entry }: { session: string; entry: Unsent }) {
  const takeBack = useChat((s) => s.takeBack);
  const sendKept = useChat((s) => s.sendKept);
  const chat = useChat((s) => selectChat(s, session));
  const now = useMinute();
  const id = entry.kind === 'message' ? entry.message.id : entry.pending.id;
  const { quote, text } = splitQuote(
    entry.kind === 'message' ? entry.message.text : entry.pending.text,
  );
  const busy = useChat((s) => s.actions[actionKey.message(id)]?.state === 'sending');
  let sentence: string;
  let mayTakeBack: boolean;
  let maySend = false;
  let waits = false;
  if (entry.kind === 'message') {
    const m = entry.message;
    sentence = messageSentence(m);
    mayTakeBack = canTakeBack(m);
    maySend = m.state === 'kept' || m.state === 'refused';
    waits = m.state === 'waiting';
  } else {
    sentence = pendingSentence(entry.pending);
    // While its post is out its answer decides first.
    mayTakeBack = !entry.pending.inFlight;
  }
  const flight = waits ? inFlightText(chat, now) : null;
  const turn = chat?.view.turn;
  const turnLive = waits && turn !== undefined && turn.state !== 'ended' && turn.state !== 'cancelling';
  return (
    <div className="chat-user-request">
      {quote && <ReplyQuote quote={quote} />}
      <div className="msg-bubble-group msg-bubble-group--user">
        <div className="msg-bubble msg-bubble--user msg-bubble--unsent" aria-label="Your message, not sent yet">
          <div className="msg-bubble-content">{text}</div>
        </div>
      </div>
      <div className="chat-command-meta" role="status">
        <span>
          {sentence}
          {flight && ` ${flight}`}
        </span>
        {mayTakeBack && (
          <button type="button" disabled={busy} onClick={() => void takeBack(id)}>
            Take back
          </button>
        )}
        {maySend && (
          <button type="button" disabled={busy} onClick={() => void sendKept(id)}>
            Send
          </button>
        )}
        {turnLive && <StopTheTurn session={session} />}
      </div>
      <ActionOutcome actionKey={actionKey.message(id)} className="chat-command-meta" />
    </div>
  );
});

/** The session's unsent messages, below its transcript. */
export function OutboxRows({ session }: { session: string }) {
  const outbox = useChat((s) => s.outbox);
  const commandRows = useChat((s) => selectChat(s, session)?.commandRows);
  const entries = useMemo(() => unsentFor(outbox, session, commandRows), [outbox, session, commandRows]);
  return (
    <>
      {entries.map((e) => (
        <UnsentRow
          key={e.kind === 'message' ? e.message.id : e.pending.id}
          session={session}
          entry={e}
        />
      ))}
    </>
  );
}

/** How many unsent messages a session has: the transcript scrolls when it changes. */
export function useUnsentCount(session: string): number {
  return useChat((s) => {
    const rows = selectChat(s, session)?.commandRows;
    return unsentFor(s.outbox, session, rows).length;
  });
}
