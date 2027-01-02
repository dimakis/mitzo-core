// A brief as formatted text, from today's components/ReadableBrief.tsx. A long
// one shows its start; opening it shows the whole brief. Today's start is the
// source, marks and all; here it is formatted too.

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
  return (
    <div className="readable-brief">
      {!expanded && <Markdown text={value} limit={EXCERPT} />}
      <details onToggle={(e) => setExpanded(e.currentTarget.open)}>
        <summary>Full brief</summary>
        {expanded && <Markdown text={value} />}
      </details>
    </div>
  );
}
