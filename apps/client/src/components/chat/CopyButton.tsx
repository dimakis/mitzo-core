// Today's copy button (components/CopyButton.tsx, hooks/useCopyFeedback.ts):
// a tick for a moment after a copy. A copy that did not work says so too;
// today's button stays silent.

import { useEffect, useRef, useState } from 'react';
import { copyToClipboard } from './clipboard';
import { Icon } from './Icon';

const FEEDBACK_MS = 1500;

export function CopyButton({
  text,
  className,
  label = 'Copy to clipboard',
}: {
  text: string;
  className?: string;
  label?: string;
}) {
  const [result, setResult] = useState<'copied' | 'failed' | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);

  const copy = async () => {
    const ok = await copyToClipboard(text);
    setResult(ok ? 'copied' : 'failed');
    clearTimeout(timer.current);
    timer.current = setTimeout(() => setResult(null), FEEDBACK_MS);
  };

  const classes = ['copy-btn', className, result && `copy-btn--${result}`];
  return (
    <button
      type="button"
      className={classes.filter(Boolean).join(' ')}
      aria-label={result === 'copied' ? 'Copied' : result === 'failed' ? 'Could not copy' : label}
      onClick={() => void copy()}
    >
      <Icon
        name={result === 'copied' ? 'check' : result === 'failed' ? 'error' : 'copy'}
        size={16}
      />
    </button>
  );
}
