// A new chat, as in today's app: the chat screen with nothing in it yet, ready
// to type. Its settings hold what it opens with, each with a default. The
// first Send opens the session (data/open/store.ts) and then sends the message
// to it, as any other (docs/app.md sections 4.5 and 4.9).
//
// The message leaves the composer when it is sent, and comes back if the chat
// did not open, or may not have.

import { useCallback, useEffect, useLayoutEffect, useMemo, useState } from 'react';
import { streamText } from '../../data/chat/describe';
import { useChat } from '../../data/chat/store';
import { useOpen, type OpenChoice, type Source } from '../../data/open/store';
import { describeRefusal } from '../../data/refusals';
import { useSession } from '../../data/store';
import { ComposerFrame } from './ComposerFrame';
import { Icon } from './Icon';
import { UserBubble } from './MessageBubble';
import { MODE_NAMES } from './ModeControl';
import { accountOffers, forgetPicks, resolvePicks, usePicks } from './newChatChoices';
import { NewChatSettings, type SettingsPage } from './NewChatSettings';
import { SettingsHeader } from './SettingsHeader';
import '../../styles/chat-settings.css';

/** The unsent message's place among the drafts, which a session's number never is. */
export const NEW_CHAT = 'new';

/** The message a chat is opened with, shown from Send until the chat's own rows are. */
export interface FirstMessage {
  text: string;
  at: number;
}

export function FirstBubble({ first }: { first: FirstMessage }) {
  return <UserBubble text={first.text} at={first.at} origin="owner" />;
}

/** Why a chat cannot be opened now, and the button that helps. */
interface Problem {
  text: string;
  /** The settings' page it is put right on; without one, it is tried again. */
  page?: SettingsPage;
}

export function NewChat({
  first,
  onFirst,
  onOpened,
}: {
  first: FirstMessage | null;
  onFirst: (first: FirstMessage | null) => void;
  /** The chat is open: stable, and called once for each. */
  onOpened: (session: string) => void;
}) {
  const manifests = useOpen((s) => s.manifests);
  const accounts = useOpen((s) => s.accounts);
  const repositories = useOpen((s) => s.repositories);
  const attempt = useOpen((s) => s.attempt);
  const load = useOpen((s) => s.load);
  const kernel = useSession((s) => s.kernel);
  const stream = useChat((s) => s.stream);
  const text = useChat((s) => s.drafts[NEW_CHAT] ?? '');
  const setDraft = useChat((s) => s.setDraft);
  const picks = usePicks();
  const [page, setPage] = useState<SettingsPage | null>(null);
  const onOpen = useCallback((open: boolean) => setPage(open ? 'main' : null), []);

  // An attempt that opened or was refused is not shown again. One still on
  // its way, or whose answer was lost, is.
  useLayoutEffect(() => {
    useOpen.getState().fresh();
    if (useOpen.getState().attempt?.state !== 'sending') onFirst(null);
    void load();
  }, [load, onFirst]);

  // From here, or from before the owner left this screen and came back.
  useEffect(() => {
    const now = useOpen.getState().attempt;
    if (now?.state === 'opened' && now.session) onOpened(now.session);
  }, [attempt, onOpened]);

  const offers = useMemo(
    () =>
      manifests.state === 'loaded' && accounts.state === 'loaded'
        ? accountOffers(manifests.value, accounts.value)
        : [],
    [manifests, accounts],
  );
  const chosen = resolvePicks(offers, picks);
  const { account, route, model, budget } = chosen;
  const loading = [manifests, accounts].some((s) => s.state === 'loading' || s.state === 'idle');
  const read: Source<unknown> = manifests.state === 'failed' ? manifests : accounts;

  const sending = attempt?.state === 'sending';
  const uncertain = attempt?.state === 'uncertain';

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
    if (budget === undefined) return { text: 'The budget is not a number of requests.', page: 'more' };
    return null;
  })();

  const choice: OpenChoice | null =
    !problem && account && route && model && budget !== undefined
      ? {
          harness: route.harness,
          account: account.label,
          model,
          mode: picks.mode,
          budget,
          ...(picks.repository ? { repository: picks.repository } : {}),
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
      // What was written since goes on in the chat.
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
  const summary = sending
    ? attempt.choice.repository && !attempt.copy
      ? 'Copying the repository…'
      : 'Starting the chat…'
    : uncertain
      ? 'The chat may have opened'
      : (problem?.text ?? streamLine ?? (loading ? 'Loading settings…' : 'Ready'));
  const refusal = attempt?.refusal && describeRefusal(attempt.refusal);

  return (
    <>
      <SettingsHeader
        heading="New chat"
        title="New chat"
        detail={
          loading
            ? 'Loading settings…'
            : [account?.label ?? 'Choose account', model, MODE_NAMES[picks.mode]]
                .filter(Boolean)
                .join(' · ')
        }
        open={page !== null}
        onOpen={onOpen}
        settings={(close) => (
          <NewChatSettings
            page={page ?? 'main'}
            onPage={setPage}
            onClose={close}
            onRetry={() => void load()}
            offers={offers}
            chosen={chosen}
            accounts={read}
            repositories={repositories}
            locked={sending || uncertain}
          />
        )}
      />
      <div className="chat-messages">{first && <FirstBubble first={first} />}</div>
      <ComposerFrame
        summary={summary}
        warning={uncertain || (!sending && (problem !== null || streamLine !== null))}
        running={sending}
        aside={
          problem &&
          !sending &&
          !uncertain && (
            <button
              type="button"
              onClick={() => (problem.page ? setPage(problem.page) : void load())}
            >
              {problem.page ? 'Review' : 'Try again'}
            </button>
          )
        }
        notes={
          refusal &&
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
        }
        label="Message Mitzo"
        placeholder="Message Mitzo..."
        text={text}
        onText={(t) => setDraft(NEW_CHAT, t)}
        onSubmit={submit}
      >
        <button
          type="button"
          className="chat-input-btn chat-input-btn--send"
          aria-label="Start session"
          disabled={!canSend}
          onClick={submit}
        >
          <Icon name="sendPrompt" />
        </button>
      </ComposerFrame>
    </>
  );
}
