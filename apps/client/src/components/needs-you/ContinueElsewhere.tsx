// "Continue on another account" on a refused model account's item
// (docs/app.md section 4.9): the same chat, restarted with a fresh context.
// The accounts are read when the owner asks for them.

import { useId, useState } from 'react';
import { otherAccounts } from '../../data/accounts/elsewhere';
import { useChat } from '../../data/chat/store';
import type { NeedsYouItem, Resolve } from '../../data/gateway';
import { resolveLabel } from '../../data/needs-you/describe';
import { kindName } from '../../data/open/picker';
import { harnessKey, ownerOf, useOpen } from '../../data/open/store';
import { describeRefusal } from '../../data/refusals';
import { useSession } from '../../data/store';

export function ContinueElsewhere({
  item,
  r,
  actionKey,
}: {
  item: NeedsYouItem;
  r: Extract<Resolve, { by: 'command' }>;
  actionKey: string;
}) {
  const [asking, setAsking] = useState(false);
  const [picked, setPicked] = useState<string>();
  /** The account an admitted restart named. */
  const [next, setNext] = useState<string>();
  const command = useChat((s) => s.command);
  const sending = useChat((s) => s.actions[actionKey]?.state === 'sending');
  const manifests = useOpen((s) => s.manifests);
  const accounts = useOpen((s) => s.accounts);
  const load = useOpen((s) => s.load);
  const owner = useSession((s) => ownerOf(s.kernel));
  const harness = useOpen((s) =>
    owner && item.session ? s.harnessOf[harnessKey(owner, item.session)] : undefined,
  );
  const ids = useId();
  const label = resolveLabel(r);

  if (next) {
    return (
      <p className="needs-you-outside" role="status">
        This chat continues on {next} with your next message.
      </p>
    );
  }
  if (!asking) {
    return (
      <button
        type="button"
        className="needs-you-action"
        disabled={sending}
        onClick={() => {
          setAsking(true);
          void load();
        }}
      >
        {label}
      </button>
    );
  }

  const failed = [manifests, accounts].find((s) => s.state === 'failed');
  const loaded = manifests.state === 'loaded' && accounts.state === 'loaded';
  const current = typeof item.detail.account === 'string' ? item.detail.account : undefined;
  const choices = loaded ? otherAccounts(manifests.value, accounts.value, harness, current) : [];
  const account = choices.find((a) => a.usable && a.label === picked)?.label;

  return (
    <fieldset className="needs-you-choice">
      <legend>{label}</legend>
      {failed?.state === 'failed' && (
        <p className="chat-status-message chat-status-message--error" role="alert">
          Couldn’t read the accounts. {describeRefusal(failed.refusal).text}{' '}
          {describeRefusal(failed.refusal).next}
        </p>
      )}
      {!failed && !loaded && <p role="status">Reading the accounts…</p>}
      {loaded && choices.length === 0 && <p>No other account is enrolled.</p>}
      {choices.map((a) => {
        const detail = `${ids}-${a.label}`;
        return (
          <label key={a.label} className="needs-you-option" data-disabled={!a.usable || undefined}>
            <input
              type="radio"
              name={ids}
              value={a.label}
              disabled={!a.usable}
              checked={a.label === account}
              aria-describedby={detail}
              onChange={() => setPicked(a.label)}
            />
            <span>{a.label}</span>
            <span className="needs-you-option-detail" id={detail}>
              {kindName(a.kind)}
              {!a.usable && ` · ${[a.why, a.next].filter(Boolean).join(' ')}`}
            </span>
          </label>
        );
      })}
      {choices.length > 0 && (
        <p className="needs-you-outside">
          The agent starts fresh: it won’t know what was said before, so put what it needs in your
          next message.
        </p>
      )}
      <div className="needs-you-actions">
        {choices.length > 0 && (
          <button
            type="button"
            className="needs-you-action"
            disabled={sending || !account}
            onClick={() => {
              if (!account) return;
              void command(actionKey, { ...r.command, account }).then((ok) => {
                if (ok) setNext(account);
              });
            }}
          >
            Continue there
          </button>
        )}
        <button type="button" className="needs-you-action" onClick={() => setAsking(false)}>
          Not now
        </button>
      </div>
    </fieldset>
  );
}
