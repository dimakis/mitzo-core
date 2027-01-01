// Code with its label, language and copy button, from today's
// components/CodeBlock.tsx. "Open in viewer" is not here: the kernel has no
// file viewer to open.

import { useMemo } from 'react';
import { CopyButton } from './CopyButton';
import { highlight } from './highlight';

export function CodeBlock({
  code,
  language,
  label,
  maxHeight = 400,
  variant,
}: {
  code: string;
  language?: string;
  /** Shown above the code, for example a file's path. */
  label?: string;
  /** In px, before it scrolls. */
  maxHeight?: number;
  /** Which side of a change it is. */
  variant?: 'added' | 'removed';
}) {
  const shown = useMemo(() => highlight(code, language), [code, language]);
  return (
    <div
      className={`code-block-highlight${variant ? ` code-block-highlight--${variant}` : ''}`}
      role={variant ? 'group' : undefined}
      aria-label={variant === 'added' ? 'Added' : variant === 'removed' ? 'Removed' : undefined}
    >
      {label ? (
        <div className="code-block-highlight-header">
          <span className="code-block-highlight-label">{label}</span>
          {language && <span className="code-block-highlight-lang">{language}</span>}
          <CopyButton text={code} className="code-block-highlight-copy" label="Copy" />
        </div>
      ) : (
        <div className="code-block-highlight-float-actions">
          <CopyButton text={code} label="Copy" />
        </div>
      )}
      <pre className="code-block-highlight-pre hljs" style={{ maxHeight }}>
        <code>{shown}</code>
      </pre>
    </div>
  );
}
