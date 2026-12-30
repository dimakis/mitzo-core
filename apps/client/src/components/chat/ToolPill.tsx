// One tool call: a line that opens to its input and result, from today's
// components/ToolPill.tsx. A finished call shows no status, as today; every
// other status is in the kernel's words. Images in results, sub-agents and
// "Open in viewer" are not here: the kernel sends none of them.

import { memo, useId, useState } from 'react';
import { opStatusText } from '../../data/chat/describe';
import { opTone, type OpItem } from './activity';
import { CodeBlock } from './CodeBlock';
import { Icon } from './Icon';
import { inputDetail, resultText, asText, summarizeToolInput, type InputDetail } from './toolText';
import { ToolResultContent } from './ToolResultContent';

function InputSection({ detail }: { detail: InputDetail }) {
  switch (detail.type) {
    case 'read':
      // Its path is in the header, and labels the result.
      return null;
    case 'write':
      return (
        <div className="tool-pill-section">
          <CodeBlock
            code={detail.contents}
            language={detail.language}
            label={detail.path}
            maxHeight={300}
          />
        </div>
      );
    case 'diff':
      return (
        <div className="tool-pill-section">
          <span className="tool-pill-label">{detail.path}</span>
          {detail.before && (
            <CodeBlock
              code={detail.before}
              language={detail.language}
              variant="removed"
              maxHeight={200}
            />
          )}
          {detail.after && (
            <CodeBlock
              code={detail.after}
              language={detail.language}
              variant="added"
              maxHeight={200}
            />
          )}
        </div>
      );
    case 'command':
      return (
        <div className="tool-pill-section">
          <CodeBlock code={detail.command} language="bash" label="Command" maxHeight={200} />
        </div>
      );
    case 'agent':
      return (
        <div className="tool-pill-section">
          <CodeBlock code={detail.prompt} label="Prompt" maxHeight={300} />
        </div>
      );
  }
}

function Details({ op }: { op: OpItem }) {
  const detail = inputDetail(op.tool, op.arguments);
  const result = op.result === undefined ? '' : resultText(op.result);
  return (
    <>
      {detail ? (
        <>
          <InputSection detail={detail} />
          {detail.rest && (
            <div className="tool-pill-section">
              <ToolResultContent text={asText(detail.rest)} label="Other input" />
            </div>
          )}
        </>
      ) : (
        <div className="tool-pill-section">
          {op.arguments === undefined ? (
            <p className="tool-result-empty">Input not shown to this reader.</p>
          ) : (
            <ToolResultContent text={asText(op.arguments)} label="Input" />
          )}
        </div>
      )}
      {result && (
        <div className="tool-pill-section">
          {detail ? (
            <CodeBlock
              code={result}
              language={detail.language}
              label={detail.type === 'read' ? detail.path : 'Result'}
            />
          ) : (
            <ToolResultContent text={result} />
          )}
        </div>
      )}
    </>
  );
}

export const ToolPill = memo(function ToolPill({ op }: { op: OpItem }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const tone = opTone(op);
  return (
    <div className={`tool-pill tool-pill--${tone === 'pending' ? 'running' : tone}`}>
      <button
        type="button"
        className="tool-pill-header"
        aria-expanded={open}
        aria-controls={id}
        onClick={() => setOpen((o) => !o)}
      >
        <span className={`tool-pill-dot tool-pill-dot--${tone}`} />
        <span className="tool-pill-name">{op.tool}</span>
        <span className="tool-pill-input">{summarizeToolInput(op.tool, op.arguments)}</span>
        {op.status !== 'completed' && (
          <span className="tool-pill-status">{opStatusText(op)}</span>
        )}
        <span className="tool-pill-chevron">
          <Icon name={open ? 'down' : 'forward'} size={16} />
        </span>
      </button>
      {open && (
        <div id={id} className="tool-pill-detail">
          <Details op={op} />
        </div>
      )}
    </div>
  );
});
