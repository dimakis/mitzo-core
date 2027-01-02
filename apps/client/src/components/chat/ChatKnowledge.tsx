// What a chat was told when it opened, in its settings (docs/app.md section
// 3.7): the revision of the owner's published knowledge, or that there is
// none. It is read when the settings open, from the digest in the chat's log.

import { useEffect } from 'react';
import { useOpen } from '../../data/open/store';
import { describeRefusal } from '../../data/refusals';
import '../../styles/chat-settings.css';

export function ChatKnowledge({
  session,
  digest,
}: {
  session: string;
  /** Its opening's digest: null if that has none, undefined if it was not read here. */
  digest: string | null | undefined;
}) {
  const told = useOpen((s) => s.toldOf[session]);
  const readTold = useOpen((s) => s.readTold);
  useEffect(() => void readTold(session, digest), [readTold, session, digest]);

  const failed = told?.state === 'failed' ? describeRefusal(told.refusal) : null;
  return (
    <section className="chat-settings-group">
      <h3>Knowledge</h3>
      {failed ? (
        <>
          <p className="quick-settings-note" role="alert">
            Couldn’t read what this chat started with. {failed.text} {failed.next}
          </p>
          <button
            type="button"
            className="quick-settings-action"
            onClick={() => void readTold(session, digest)}
          >
            Try again
          </button>
        </>
      ) : (
        <p className="quick-settings-note" role="status">
          {told?.state !== 'loaded'
            ? 'Loading…'
            : told.value === null
              ? 'Not recorded. This chat is from before Mitzo kept what a chat starts with.'
              : told.value.revision === undefined
                ? 'This chat started without your knowledge.'
                : `This chat started with your knowledge, revision ${told.value.revision}.`}
          {told?.state === 'loaded' &&
            told.value?.others &&
            ` It was also told: ${told.value.others.join(', ')}.`}
        </p>
      )}
    </section>
  );
}
