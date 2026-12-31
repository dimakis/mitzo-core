// A reply's text as markdown, as today's MessageBubble renders it
// (react-markdown with remark-gfm), its code blocks coloured as a tool's are,
// with a copy button (components/MarkdownCodeBlock.tsx). Raw HTML is not rendered,
// and content is only displayed: nothing in it can make a control (docs/app.md
// section 4.5). The kernel sends each piece of output whole, and a piece never
// changes, so each is parsed once (FE-04).

import { Children, isValidElement, memo, type ReactNode } from 'react';
import ReactMarkdown, { type Components } from 'react-markdown';
import remarkGfm from 'remark-gfm';
import 'highlight.js/styles/github-dark-dimmed.css';
import { CopyButton } from './CopyButton';
import { highlight } from './highlight';

/** The plain text of a rendered tree: what a code block copies. */
function textOf(node: ReactNode): string {
  if (typeof node === 'string' || typeof node === 'number') return String(node);
  if (Array.isArray(node)) return Children.toArray(node).map(textOf).join('');
  if (isValidElement<{ children?: ReactNode }>(node)) return textOf(node.props.children);
  return '';
}

const components: Components = {
  a: ({ node: _node, ...props }) => <a {...props} target="_blank" rel="noopener noreferrer" />,
  table: ({ node: _node, ...props }) => (
    <div className="table-scroll-wrapper">
      <table {...props} />
    </div>
  ),
  pre: ({ node: _node, children, ...props }) => {
    const code = textOf(children);
    const language = isValidElement<{ className?: string }>(children)
      ? /\blanguage-(\S+)/.exec(children.props.className ?? '')?.[1]
      : undefined;
    return (
      <div className="code-block-wrapper">
        <pre {...props}>
          <code className={language && `hljs language-${language}`}>
            {highlight(code, language)}
          </code>
        </pre>
        <CopyButton text={code} className="code-block-copy" label="Copy code" />
      </div>
    );
  },
};

const remarkPlugins = [remarkGfm];

export const Markdown = memo(function Markdown({ text }: { text: string }) {
  return (
    <ReactMarkdown remarkPlugins={remarkPlugins} components={components}>
      {text}
    </ReactMarkdown>
  );
});
