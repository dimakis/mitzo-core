// A chat, and a new one before its first message: one screen, as in today's
// app, on a phone or in a wide window (components/AppShell.tsx puts the
// navigation and the chat list beside it there). Everything an open chat shows
// comes from the one chat controller, data/chat/store.ts (FE-01, FE-20).

import { useCallback, useEffect, useState } from 'react';
import { useNavigate, useParams } from 'react-router-dom';
import { PendingApproval } from '../components/chat/ApprovalCard';
import { ChatComposer } from '../components/chat/ChatComposer';
import { ChatHeader } from '../components/chat/ChatHeader';
import { ChatNeedsYou } from '../components/chat/ChatNeedsYou';
import { ChatWelcome } from '../components/chat/ChatWelcome';
import { FirstBubble, NewChat, type FirstMessage } from '../components/chat/NewChat';
import type { SettingsPage } from '../components/chat/NewChatSettings';
import { QuoteJumps } from '../components/chat/ReplyQuote';
import { StopStatus } from '../components/chat/StopStatus';
import { Transcript } from '../components/chat/Transcript';
import { streamText } from '../data/chat/describe';
import { describeRefusal } from '../data/refusals';
import { chatName } from '../data/chat/model';
import { useChat } from '../data/chat/store';
import { useOpen } from '../data/open/store';
import '../styles/chat-shared.css';
import '../styles/chat.css';
import '../styles/chat-tools.css';

function OpenChat({ session, first }: { session: string; first: FirstMessage | null }) {
  const openChat = useChat((s) => s.openChat);
  // The chat's own events, from the start of the log, while it is shown.
  useEffect(() => openChat(session), [openChat, session]);
  // The list's copy names the chat (the gateway's name); the transcript has its rows.
  const listed = useChat((s) => s.sessions[session]);
  const transcript = useChat((s) => s.transcripts[session]?.chats.sessions[session]);
  const transcriptStream = useChat((s) => s.transcripts[session]?.stream);
  const chat = transcript ?? listed;
  const stopped = transcriptStream ? streamText(transcriptStream) : null;
  const outboxRead = useChat((s) => s.outboxRead);
  // Opened from here a moment ago: it exists, and its first events are on their way.
  const justOpened = useOpen((s) => s.attempt?.session === session);
  const name = listed
    ? chatName(listed)
    : transcript
      ? chatName(transcript)
      : justOpened
        ? 'New chat'
        : `Chat ${session}`;
  // The admitted manifests say what this chat's harness can do; read once.
  useEffect(() => {
    const open = useOpen.getState();
    if (open.manifests.state === 'idle') void open.load();
  }, []);

  return (
    <>
      <ChatHeader session={session} name={name} chat={chat} />
      {stopped && (
        <p className="chat-status-message" role="status">
          {stopped}
        </p>
      )}
      {transcript ? (
        // A chat's scroll position and folds are its own.
        <Transcript
          key={session}
          session={session}
          items={transcript.items}
          canReply={transcript.view.state !== 'closed' && transcript.view.state !== 'abandoned'}
        />
      ) : justOpened ? (
        <div className="chat-messages">{first && <FirstBubble first={first} />}</div>
      ) : (
        <p className="chat-empty" role="status">
          {chat ? 'Loading this chat…' : 'Loading this chat, or it does not exist…'}
        </p>
      )}
      <ChatNeedsYou session={session} />
      {chat && <PendingApproval session={session} mode={chat.view.mode} />}
      {outboxRead.state === 'failed' && (
        <p className="chat-status-message chat-status-message--error" role="status">
          Your waiting messages could not be read: {describeRefusal(outboxRead.refusal).text} Those
          shown may be out of date.
        </p>
      )}
      {chat && <StopStatus session={session} />}
    </>
  );
}

export function Chat() {
  const { session } = useParams();
  const navigate = useNavigate();
  const [first, setFirst] = useState<FirstMessage | null>(null);

  const [settings, setSettings] = useState<SettingsPage | null>(null);
  const onOpened = useCallback(
    (opened: string) => navigate(`/chats/${encodeURIComponent(opened)}`, { replace: true }),
    [navigate],
  );

  return (
    <div className="chat-page workspace-chat">
      <QuoteJumps session={session}>
        {session ? (
          <OpenChat session={session} first={first} />
        ) : (
          <NewChat
            first={first}
            onFirst={setFirst}
            onOpened={onOpened}
            page={settings}
            onPage={setSettings}
          />
        )}
        {/* Here, not in either of them: the field stays as the new chat opens. */}
        <ChatComposer session={session} onFirst={setFirst} onPage={setSettings} />
      </QuoteJumps>
      <ChatWelcome active={!session && !first} />
    </div>
  );
}
