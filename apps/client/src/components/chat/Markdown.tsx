// A reply's text as markdown, as today's MessageBubble renders it
// (react-markdown with remark-gfm). Raw HTML is not rendered, and content is
// only displayed: nothing in it can make a control (docs/app.md section 4.5).
// The kernel sends each piece of output whole, and a piece never changes, so
// each is parsed once (FE-04).

import { memo } from 'react';
import ReactMarkdown, { type Components } from 'react-markdown';
import remarkGfm from 'remark-gfm';

const components: Components = {
  a: ({ node: _node, ...props }) => <a {...props} target="_blank" rel="noopener noreferrer" />,
  table: ({ node: _node, ...props }) => (
    <div className="table-scroll-wrapper">
      <table {...props} />
    </div>
  ),
};

const plugins = [remarkGfm];

export const Markdown = memo(function Markdown({ text }: { text: string }) {
  return (
    <ReactMarkdown remarkPlugins={plugins} components={components}>
      {text}
    </ReactMarkdown>
  );
});
