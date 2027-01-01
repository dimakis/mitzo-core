// What became of the owner's last action, in words: the kernel's or the
// gateway's refusal with its next step, or an uncertain answer with "Send
// again", which sends the same command with the same ID, so it cannot happen
// twice.

import { describeRefusal } from '../../data/refusals';
import { useChat, type Allowing } from '../../data/chat/store';

const NO_EFFECT: Record<string, string> = {
  op: 'Nothing changed: it was already answered.',
  needs: 'Nothing changed: the kernel had nothing to do.',
  close: 'Nothing changed: the chat was already closed or closing.',
};
const NO_EFFECT_DEFAULT = 'Nothing changed: the kernel had nothing to do.';

/** How far "Allow in this chat" came, before what became of the half that did not go through. */
function allowingText({ tool, allowed }: Allowing, uncertain: boolean): string {
  if (allowed) {
    return uncertain
      ? `${tool} is allowed in this chat now. This request may or may not be approved.`
      : `${tool} is allowed in this chat now, but this tap did not approve the request.`;
  }
  return uncertain
    ? `${tool} may or may not be allowed in this chat. This request is not approved yet.`
    : `${tool} was not allowed in this chat, and this request still waits.`;
}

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
        {action.allowing?.allowed && `${action.allowing.tool} is allowed in this chat now. `}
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
  const { allowing } = action;
  const late =
    actionKey.startsWith('op:') &&
    (!allowing || allowing.allowed) &&
    action.state === 'refused' &&
    action.refusal.source === 'command' &&
    action.refusal.code === 'stale';
  const { text, next } = late
    ? {
        text: allowing
          ? 'It had already been answered or had expired.'
          : 'Too late: the kernel refused the answer as stale, because this approval had already been answered or had expired. Nothing was done.',
        next: '',
      }
    : describeRefusal(action.refusal);
  return (
    <p className={`${className} ${className}--error`} role="alert">
      {allowing && `${allowingText(allowing, action.state === 'uncertain')} `}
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
