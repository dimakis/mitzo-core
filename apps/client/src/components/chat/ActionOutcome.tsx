// What became of the owner's last action, in words: the kernel's or the
// gateway's refusal with its next step, or an uncertain answer with "Send
// again", which sends the same command with the same ID, so it cannot happen
// twice.

import { describeRefusal } from '../../data/refusals';
import { useChat } from '../../data/chat/store';

const NO_EFFECT: Record<string, string> = {
  op: 'Nothing changed: it was already answered.',
  needs: 'Nothing changed: the kernel had nothing to do.',
  close: 'Nothing changed: the chat was already closed or closing.',
};
const NO_EFFECT_DEFAULT = 'Nothing changed: the kernel had nothing to do.';

export function ActionOutcome({
  actionKey,
  className,
}: {
  actionKey: string;
  className: string;
}) {
  const action = useChat((s) => s.actions[actionKey]);
  const retry = useChat((s) => s.retry);
  const dismiss = useChat((s) => s.dismiss);
  if (!action || action.state === 'sending') return null;
  if (action.state === 'no_effect') {
    const kind = actionKey.slice(0, actionKey.indexOf(':'));
    return (
      <p className={className} role="status">
        {NO_EFFECT[kind] ?? NO_EFFECT_DEFAULT}{' '}
        <button type="button" onClick={() => dismiss(actionKey)}>
          OK
        </button>
      </p>
    );
  }
  // An approval answer that arrived after the approval was answered or had
  // expired: the kernel's answer is a `stale` refusal, and nothing was written
  // (kernel note, row 11).
  const late =
    actionKey.startsWith('op:') &&
    action.state === 'refused' &&
    action.refusal.source === 'command' &&
    action.refusal.code === 'stale';
  const { text, next } = late
    ? {
        text: 'Too late: the kernel refused the answer as stale, because this approval had already been answered or had expired. Nothing was done.',
        next: '',
      }
    : describeRefusal(action.refusal);
  return (
    <p className={`${className} ${className}--error`} role="alert">
      {text}{' '}
      {action.state === 'uncertain' ? (
        <button type="button" onClick={() => void retry(actionKey)}>
          {action.request?.kind === 'take_back' ? 'Take back again' : 'Send again'}
        </button>
      ) : (
        <>
          {next}{' '}
          <button type="button" onClick={() => dismiss(actionKey)}>
            OK
          </button>
        </>
      )}
    </p>
  );
}
