// A new chat's composer. The first Send opens the session (data/open/store.ts)
// and then sends the message to it, as any other (docs/app.md sections 4.5 and
// 4.9). The message leaves the field when it is sent, and comes back if the
// chat did not open, or may not have.

import { streamText } from '../../data/chat/describe';
import { useChat } from '../../data/chat/store';
import { shortRevision } from '../../data/open/instructions';
import { useOpen, type OpenChoice } from '../../data/open/store';
import { describeRefusal } from '../../data/refusals';
import { useSession } from '../../data/store';
import type { ComposerProps } from './Composer';
import { Icon } from './Icon';
import type { FirstMessage } from './NewChat';
import { forgetPicks, pick, useNewChat } from './newChatChoices';
import type { SettingsPage } from './NewChatSettings';

/** The unsent message's place among the drafts, which a session's number never is. */
export const NEW_CHAT = 'new';

/** Why a chat cannot be opened now, and the button that helps. */
interface Problem {
  text: string;
  /** The settings' page it is put right on; without one, it is tried again. */
  page?: SettingsPage;
}

export function useNewChatComposer(
  onFirst: (first: FirstMessage | null) => void,
  onPage: (page: SettingsPage) => void,
): ComposerProps {
  const { picks, chosen, loading, read, knowledge } = useNewChat();
  const { account, route, model, budget, repository } = chosen;
  const attempt = useOpen((s) => s.attempt);
  const load = useOpen((s) => s.load);
  const kernel = useSession((s) => s.kernel);
  const stream = useChat((s) => s.stream);
  const text = useChat((s) => s.drafts[NEW_CHAT] ?? '');
  const setDraft = useChat((s) => s.setDraft);
  const sending = attempt?.state === 'sending';
  const uncertain = attempt?.state === 'uncertain';

  /** Why it cannot start with the owner's knowledge, until they choose to go without. */
  const untold =
    picks.knowledge === 'latest' && knowledge.state === 'failed'
      ? describeRefusal(knowledge.refusal)
      : null;

  const problem = ((): Problem | null => {
    if (kernel?.state !== 'connected') {
      const d = describeRefusal({ source: 'gateway', code: 'kernel_unreachable' });
      return { text: `${d.text} ${d.next}` };
    }
    if (read.state === 'failed') {
      return { text: `Couldn’t read your accounts. ${describeRefusal(read.refusal).text}` };
    }
    if (loading) return null;
    if (!account) {
      return {
        text: picks.account ? `${picks.account} can’t be used now.` : 'No account can be used.',
        page: 'account',
      };
    }
    if (!route) return { text: 'Choose the agent software.', page: 'software' };
    if (!model) return { text: 'Choose a model.', page: 'model' };
    if (repository === undefined) {
      return { text: `${picks.repository} is not set up on the Mac now.`, page: 'repository' };
    }
    if (budget === undefined) return { text: 'The budget is not a number of requests.', page: 'more' };
    if (untold) return { text: 'Your knowledge is not available.' };
    return null;
  })();

  const choice: OpenChoice | null =
    !problem && account && route && model && budget !== undefined && repository !== undefined
      ? {
          harness: route.harness,
          account: account.label,
          model,
          mode: picks.mode,
          budget,
          knowledge: picks.knowledge,
          ...(repository ? { repository } : {}),
        }
      : null;

  /** Opens the chat, or settles the last try, and sends it what is written. */
  const start = async (open: () => Promise<string | null>) => {
    const written = text.trim() ? text : null;
    setDraft(NEW_CHAT, '');
    onFirst(written === null ? null : { text: written, at: Date.now() });
    const session = await open();
    if (session) {
      forgetPicks();
      // What was written since goes on in the chat: first there, then not here,
      // so the field never empties under the owner (ChatComposer.tsx).
      setDraft(session, useChat.getState().drafts[NEW_CHAT] ?? '');
      setDraft(NEW_CHAT, '');
      if (written !== null) void useChat.getState().send(session, written);
      return;
    }
    onFirst(null);
    if (written !== null) {
      const since = useChat.getState().drafts[NEW_CHAT] ?? '';
      setDraft(NEW_CHAT, since.trim() ? `${written}\n${since}` : written);
    }
  };

  const canSend = text.trim().length > 0 && choice !== null && !sending && !uncertain;
  const submit = () => {
    if (canSend && choice) void start(() => useOpen.getState().open(choice));
  };

  const streamLine = streamText(stream);
  const ready =
    picks.knowledge === 'none'
      ? 'Ready · without your knowledge'
      : knowledge.state === 'loaded'
        ? `Ready · with your knowledge, ${shortRevision(knowledge.value)}`
        : 'Ready';
  const summary = sending
    ? attempt.choice.repository && !attempt.copy
      ? 'Copying the repository…'
      : 'Starting the chat…'
    : uncertain
      ? 'The chat may have opened'
      : (problem?.text ?? streamLine ?? (loading ? 'Loading settings…' : ready));
  const refused = attempt?.refusal;
  const refusal = refused && describeRefusal(refused);
  // That there is no knowledge is said with the choice, once, and not again after it.
  const noKnowledge = refused?.source === 'gateway' && refused.code === 'knowledge_unavailable';
  const untoldNote = untold && !sending && !uncertain && (
    <div className="chat-status-message chat-status-message--action" role="alert">
      <span>
        <strong>
          {noKnowledge && 'The chat did not open. '}
          It can’t start with your knowledge.
        </strong>{' '}
        {untold.text} {untold.next}
      </span>
      <button type="button" onClick={() => pick({ knowledge: 'none' })}>
        Start without it
      </button>
    </div>
  );

  return {
    summary,
    warning: uncertain || (!sending && (problem !== null || streamLine !== null)),
    running: sending,
    aside: problem && !sending && !uncertain && (
      <button type="button" onClick={() => (problem.page ? onPage(problem.page) : void load())}>
        {problem.page ? 'Review' : 'Try again'}
      </button>
    ),
    notes: untoldNote || (
      refusal &&
      !noKnowledge &&
      (uncertain ? (
        <div className="chat-status-message chat-status-message--action" role="alert">
          <span>
            <strong>The answer was lost: it may have happened.</strong> {refusal.text} Trying
            again opens no second chat. Starting over forgets it: if it did open, that chat
            stays in the list.
          </span>
          <button type="button" onClick={() => void start(useOpen.getState().retry)}>
            Try again
          </button>
          <button type="button" onClick={useOpen.getState().dismiss}>
            Start over
          </button>
        </div>
      ) : (
        <p className="chat-status-message chat-status-message--error" role="alert">
          <span>
            <strong>
              {attempt?.stage === 'working_copy'
                ? 'No working copy was made.'
                : 'The chat did not open.'}
            </strong>{' '}
            {refusal.text} {refusal.next}
          </span>
        </p>
      ))
    ),
    label: 'Message Mitzo',
    placeholder: 'Message Mitzo...',
    text,
    onText: (t) => setDraft(NEW_CHAT, t),
    onSubmit: submit,
    children: (
      <button
        type="button"
        className="chat-input-btn chat-input-btn--send"
        aria-label="Start session"
        disabled={!canSend}
        onClick={submit}
      >
        <Icon name="sendPrompt" />
      </button>
    ),
  };
}
