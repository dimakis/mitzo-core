// A new chat, as in today's app: the chat screen with nothing in it yet, ready
// to type. Its settings hold what it opens with, each with a default. Its
// composer is NewChatComposer.tsx.

import { useCallback, useEffect, useLayoutEffect } from 'react';
import { useOpen } from '../../data/open/store';
import { UserBubble } from './MessageBubble';
import { MODE_NAMES } from './ModeControl';
import { useNewChat } from './newChatChoices';
import { NewChatSettings, type SettingsPage } from './NewChatSettings';
import { SettingsHeader } from './SettingsHeader';
import '../../styles/chat-settings.css';

/** The message a chat is opened with, shown from Send until the chat's own rows are. */
export interface FirstMessage {
  text: string;
  at: number;
}

export function FirstBubble({ first }: { first: FirstMessage }) {
  return <UserBubble text={first.text} at={first.at} origin="owner" />;
}

export function NewChat({
  first,
  onFirst,
  onOpened,
  page,
  onPage,
}: {
  first: FirstMessage | null;
  onFirst: (first: FirstMessage | null) => void;
  /** The chat is open: stable, and called once for each. */
  onOpened: (session: string) => void;
  /** The settings' page that is open, if they are. */
  page: SettingsPage | null;
  onPage: (page: SettingsPage | null) => void;
}) {
  const { picks, offers, chosen, loading, read, repositories, knowledge } = useNewChat();
  const attempt = useOpen((s) => s.attempt);
  const load = useOpen((s) => s.load);
  const onOpen = useCallback((open: boolean) => onPage(open ? 'main' : null), [onPage]);

  // An attempt that opened or was refused is not shown again. One still on
  // its way, or whose answer was lost, is.
  useLayoutEffect(() => {
    useOpen.getState().fresh();
    if (useOpen.getState().attempt?.state !== 'sending') onFirst(null);
    void load();
    return () => onPage(null);
  }, [load, onFirst, onPage]);

  // From here, or from before the owner left this screen and came back.
  useEffect(() => {
    const now = useOpen.getState().attempt;
    if (now?.state === 'opened' && now.session) onOpened(now.session);
  }, [attempt, onOpened]);

  return (
    <>
      <SettingsHeader
        heading="New chat"
        title="New chat"
        detail={
          loading
            ? 'Loading settings…'
            : [chosen.account?.label ?? 'Choose account', chosen.model, MODE_NAMES[picks.mode]]
                .filter(Boolean)
                .join(' · ')
        }
        open={page !== null}
        onOpen={onOpen}
        settings={(close) => (
          <NewChatSettings
            page={page ?? 'main'}
            onPage={onPage}
            onClose={close}
            onRetry={() => void load()}
            offers={offers}
            chosen={chosen}
            accounts={read}
            repositories={repositories}
            knowledge={knowledge}
            locked={attempt?.state === 'sending' || attempt?.state === 'uncertain'}
          />
        )}
      />
      <div className="chat-messages">{first && <FirstBubble first={first} />}</div>
    </>
  );
}
