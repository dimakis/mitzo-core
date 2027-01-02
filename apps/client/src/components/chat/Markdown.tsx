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

interface TreeNode {
  type: string;
  value?: string;
  children?: TreeNode[];
}

/** Ends a rendered text after `max` characters, at a space: no mark is cut in two. */
function shorten(max: number) {
  return (root: TreeNode) => {
    let left = max;
    const walk = (node: TreeNode) => {
      if (node.type === 'text' && node.value !== undefined) {
        if (node.value.length <= left) {
          left -= node.value.length;
          return;
        }
        const space = node.value.lastIndexOf(' ', left);
        node.value = `${node.value.slice(0, space > 0 ? space : left).trimEnd()}…`;
        left = -1;
        return;
      }
      const children = node.children ?? [];
      for (let i = 0; i < children.length; i++) {
        walk(children[i]);
        if (left < 0) children.length = i + 1;
      }
    };
    walk(root);
  };
}

/** `limit` shows only the start: that many characters of the text as it reads. */
export const Markdown = memo(function Markdown({ text, limit }: { text: string; limit?: number }) {
  return (
    <ReactMarkdown
      remarkPlugins={remarkPlugins}
      rehypePlugins={limit === undefined ? undefined : [[shorten, limit]]}
      components={components}
    >
      {text}
    </ReactMarkdown>
  );
});
