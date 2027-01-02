// Says when the list of what needs the owner may be behind: the gateway could
// not be read, or a source could not be checked and its items are the last it gave.

import { useChat } from '../../data/chat/store';
import { sourceText } from '../../data/needs-you/describe';
import { useNeedsYou } from '../../data/needs-you/store';
import { describeRefusal } from '../../data/refusals';
import '../../styles/chat-shared.css';

export function Health({ retry = false }: { retry?: boolean }) {
  const view = useNeedsYou((s) => s.view);
  const failure = useNeedsYou((s) => s.failure);
  const refresh = useNeedsYou((s) => s.refresh);
  return (
    <>
      {failure && (
        <p className="chat-status-message chat-status-message--error" role="alert">
          Couldn’t check the gateway: {describeRefusal(failure).text}{' '}
          {view
            ? 'Showing the last list.'
            : 'There is no list to show yet; it is read again when the connection moves on.'}{' '}
          {retry && (
            <button type="button" onClick={() => void refresh(useChat.getState().cursor)}>
              Retry
            </button>
          )}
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
    </>
  );
}
