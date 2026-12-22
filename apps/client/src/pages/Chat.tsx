// One chat, the phone shell. Everything it shows comes from the chat
// controller (data/chat/store.ts); a desktop shell would sit over the same
// controller (FE-01, FE-20).

import { useEffect, useMemo } from 'react';
import { Link, useParams } from 'react-router-dom';
import { ActionOutcome } from '../components/chat/ActionOutcome';
import { ApprovalCard, offersAuto } from '../components/chat/ApprovalCard';
import { ChatNeedsYou } from '../components/chat/ChatNeedsYou';
import { CloseButton, CloseConfirm, useCloseAsk } from '../components/chat/CloseChat';
import { Composer } from '../components/chat/Composer';
import { Icon } from '../components/chat/Icon';
import { ModeControl } from '../components/chat/ModeControl';
import { StopStatus } from '../components/chat/StopStatus';
import { Transcript } from '../components/chat/Transcript';
import { chatStateText, streamText } from '../data/chat/describe';
import { describeRefusal } from '../data/refusals';
import { chatName, pendingApprovals } from '../data/chat/model';
import { actionKey, useChat } from '../data/chat/store';
import { useOpen } from '../data/open/store';
import '../styles/chat-shared.css';
import '../styles/chat.css';

export function Chat() {
  const { session = '' } = useParams();
  const openChat = useChat((s) => s.openChat);
  // The chat's own events, from the start of the log, while it is shown.
  useEffect(() => openChat(session), [openChat, session]);
  // The list's copy names the chat (the gateway's name); the transcript has its rows.
  const listed = useChat((s) => s.sessions[session]);
  const transcript = useChat((s) => s.transcripts[session]?.chats.sessions[session]);
  const transcriptStream = useChat((s) => s.transcripts[session]?.stream);
  const chat = transcript ?? listed;
  const approvals = useMemo(() => (transcript ? pendingApprovals(transcript) : []), [transcript]);
  const stopped = transcriptStream ? streamText(transcriptStream) : null;
  const outboxRead = useChat((s) => s.outboxRead);
  const name = listed ? chatName(listed) : transcript ? chatName(transcript) : `Chat ${session}`;
  // "Switch this chat to Auto" on the approval card shares the mode's action,
  // and the card shows its outcome; the header shows it otherwise.
  const cardSwitches = !!chat && !!approvals[0] && offersAuto(approvals[0], chat.view.mode);
  const [askingClose, toggleClose, closeAsked] = useCloseAsk();
  // The admitted manifests say what this chat's harness can do; read once.
  useEffect(() => {
    const open = useOpen.getState();
    if (open.manifests.state === 'idle') void open.load();
  }, []);

  return (
    <div className="chat-page workspace-chat">
      <div className="chat-mobile-topbar">
        <div className="workspace-controls-heading">
          <Link className="chat-top-action header-action" aria-label="Back to chats" to="/">
            <Icon name="back" />
          </Link>
          <div className="workspace-controls-context">
            <h1 className="sr-only">Conversation</h1>
            <strong className="workspace-controls-profile">{name}</strong>
            {chat && <span>{chatStateText(chat)}</span>}
          </div>
          {chat && <ModeControl session={session} mode={chat.view.mode} state={chat.view.state} />}
          {chat && <CloseButton state={chat.view.state} asking={askingClose} onAsk={toggleClose} />}
        </div>
        {chat && !cardSwitches && (
          <ActionOutcome actionKey={actionKey.mode(session)} className="chat-status-message" />
        )}
        {chat && (
          <CloseConfirm
            session={session}
            state={chat.view.state}
            asking={askingClose}
            onDone={closeAsked}
          />
        )}
      </div>
      {stopped && (
        <p className="chat-status-message" role="status">
          {stopped}
        </p>
      )}
      {transcript ? (
        <Transcript session={session} items={transcript.items} />
      ) : (
        <p className="chat-empty" role="status">
          {chat ? 'Loading this chat…' : 'Loading this chat, or it does not exist…'}
        </p>
      )}
      <ChatNeedsYou session={session} />
      {approvals[0] && (
        <ApprovalCard
          session={session}
          op={approvals[0]}
          count={approvals.length}
          mode={chat.view.mode}
        />
      )}
      {outboxRead.state === 'failed' && (
        <p className="chat-status-message chat-status-message--error" role="status">
          Your waiting messages could not be read: {describeRefusal(outboxRead.refusal).text} Those
          shown may be out of date.
        </p>
      )}
      {chat && <StopStatus session={session} />}
      {chat && <Composer session={session} />}
    </div>
  );
}

