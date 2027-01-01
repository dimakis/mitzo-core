// A brief as formatted text, from today's components/ReadableBrief.tsx. A long
// one shows its start; opening it shows the whole brief as it was written.

import { useState } from 'react';
import { Markdown } from '../chat/Markdown';

const EXCERPT = 320;

export function Brief({ text }: { text: string }) {
  const [expanded, setExpanded] = useState(false);
  const value = text || 'Not recorded';
  if (value.length <= EXCERPT) {
    return (
      <div className="readable-brief">
        <Markdown text={value} />
      </div>
    );
  }
  const space = value.lastIndexOf(' ', EXCERPT);
  return (
    <div className="readable-brief">
      {!expanded && <p>{value.slice(0, space > 0 ? space : EXCERPT).trimEnd()}…</p>}
      <details onToggle={(e) => setExpanded(e.currentTarget.open)}>
        <summary>Full brief</summary>
        {expanded && <Markdown text={value} />}
      </details>
    </div>
  );
}
