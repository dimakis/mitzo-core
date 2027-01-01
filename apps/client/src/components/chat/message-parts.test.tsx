// The parts messages are made of: bubbles, markdown, code, copying, the
// approval's request and the row above a long chat.

import { act, fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { useChat } from '../../data/chat/store';
import { CHAT_RESET } from '../../data/chat/test-fixtures';
import { ApprovalRequestSummary, presentApproval } from './ApprovalRequestSummary';
import { CodeBlock } from './CodeBlock';
import { CopyButton } from './CopyButton';
import { EarlierMessages, readEarlierNear } from './EarlierMessages';
import { languageFromPath } from './highlight';
import { Markdown } from './Markdown';
import { AssistantBubble, UserBubble } from './MessageBubble';

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  Reflect.deleteProperty(document, 'execCommand');
  useChat.setState({ ...CHAT_RESET });
});

/** What the clipboard was given, or a clipboard that refuses. */
function clipboard(works = true) {
  const writeText = vi.fn(async (_text: string) => {
    if (!works) throw new DOMException('refused', 'NotAllowedError');
  });
  vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
  return writeText;
}

describe('copying', () => {
  it('says Copied for a moment, then offers it again', async () => {
    vi.useFakeTimers();
    const writeText = clipboard();
    render(<CopyButton text="hello" />);
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Copy to clipboard' })));
    expect(writeText).toHaveBeenCalledWith('hello');
    expect(screen.getByRole('button', { name: 'Copied' })).toBeInTheDocument();
    act(() => vi.advanceTimersByTime(1500));
    expect(screen.getByRole('button', { name: 'Copy to clipboard' })).toBeInTheDocument();
  });

  it('falls back to a selection when the clipboard refuses, and gives focus back', async () => {
    clipboard(false);
    let copied: string | undefined;
    Object.assign(document, {
      execCommand: () => {
        copied = (document.activeElement as HTMLTextAreaElement).value;
        return true;
      },
    });
    render(<CopyButton text="hello" />);
    const button = screen.getByRole('button');
    button.focus();
    await act(async () => fireEvent.click(button));
    expect(copied).toBe('hello');
    expect(screen.getByRole('button', { name: 'Copied' })).toHaveFocus();
    expect(document.querySelector('textarea')).toBeNull();
  });

  it('says so when nothing could copy it', async () => {
    clipboard(false);
    render(<CopyButton text="hello" />);
    await act(async () => fireEvent.click(screen.getByRole('button')));
    expect(screen.getByRole('button', { name: 'Could not copy' })).toBeInTheDocument();
  });
});

describe('code', () => {
  it('is coloured when its language is known, and copied as it was', async () => {
    const writeText = clipboard();
    const code = 'const a = "<b>";';
    const { container } = render(<CodeBlock code={code} language="typescript" label="a.ts" />);
    expect(container.querySelector('.hljs-keyword')).toHaveTextContent('const');
    expect(container.querySelector('code')).toHaveTextContent(code);
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Copy' })));
    expect(writeText).toHaveBeenCalledWith(code);
  });

  it('is plain when its language is not known or it is very long', () => {
    const plain = (code: string, language?: string) =>
      render(<CodeBlock code={code} language={language} />).container.querySelector('code span');
    expect(plain('const a = 1', 'klingon')).toBeNull();
    expect(plain('const a = 1')).toBeNull();
    expect(plain('const a = 1;\n'.repeat(5000), 'typescript')).toBeNull();
  });

  it('takes its language from the file’s name', () => {
    expect(languageFromPath('src/main.rs')).toBe('rust');
    expect(languageFromPath('build/Dockerfile')).toBe('dockerfile');
    expect(languageFromPath('README')).toBeUndefined();
    expect(languageFromPath('a.constructor')).toBeUndefined();
  });
});

describe('a reply’s markdown', () => {
  it('gives a code block its colours and a button that copies only its text', async () => {
    const writeText = clipboard();
    const { container } = render(<Markdown text={'Run:\n\n```ts\nconst a = 1;\n```\n'} />);
    expect(container.querySelector('.hljs-keyword')).toHaveTextContent('const');
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Copy code' })));
    expect(writeText).toHaveBeenCalledWith('const a = 1;\n');
  });

  it('a very long code block is whole but not coloured, as a tool’s is', () => {
    const code = 'const a = 1;\n'.repeat(5000);
    const { container } = render(<Markdown text={`\`\`\`ts\n${code}\`\`\``} />);
    expect(container.querySelector('pre code')?.textContent).toBe(code);
    expect(container.querySelector('pre code span')).toBeNull();
  });

  it('a table scrolls on its own, and raw HTML is not rendered', () => {
    const { container } = render(
      <Markdown text={'| a | b |\n|---|---|\n| 1 | 2 |\n\n<button>Approve</button>\n'} />,
    );
    expect(container.querySelector('.table-scroll-wrapper table')).not.toBeNull();
    expect(screen.queryByRole('button', { name: 'Approve' })).toBeNull();
  });
});

describe('bubbles', () => {
  const height = (px: number) =>
    vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockReturnValue(px);

  it('a long reply is folded until "Show more"', async () => {
    height(301);
    render(<AssistantBubble text="Long" at={0} />);
    const bubble = screen.getByRole('group', { name: 'Message from Mitzo' });
    expect(bubble).toHaveClass('msg-bubble--collapsed');
    await userEvent.click(screen.getByRole('button', { name: 'Show more' }));
    expect(bubble).not.toHaveClass('msg-bubble--collapsed');
    expect(screen.getByRole('button', { name: 'Show less' })).toHaveAttribute(
      'aria-expanded',
      'true',
    );
  });

  it('a short one offers nothing to fold', () => {
    height(300);
    render(<AssistantBubble text="Short" at={0} />);
    expect(screen.queryByRole('button', { name: 'Show more' })).toBeNull();
  });

  it('content this reader may not see is said to be so, with nothing to copy', () => {
    render(
      <>
        <UserBubble origin="owner" at={0} />
        <AssistantBubble at={0} />
      </>,
    );
    expect(screen.getAllByText('(content not shown to this reader)')).toHaveLength(2);
    expect(screen.queryByRole('button')).toBeNull();
  });
});

describe('what an approval asks for', () => {
  const details = () => screen.getByText('Request details').closest('details')!;

  it('a command and its directory are shown, and the details stay folded', () => {
    render(<ApprovalRequestSummary tool="Bash" args={{ command: 'ls', cwd: '/work' }} />);
    expect(screen.getByText('Command').nextSibling).toHaveTextContent('ls');
    expect(screen.getByText('Directory').nextSibling).toHaveTextContent('/work');
    expect(details().open).toBe(false);
  });

  it('anything not shown above opens the details, so it is never folded away', () => {
    const open = (tool: string, args: unknown) => !presentApproval(tool, args).complete;
    expect(open('Bash', { command: 'ls', run_in_background: true })).toBe(true);
    expect(open('Bash', { command: ['ls'] })).toBe(true);
    expect(open('Bash', { cwd: '/work' })).toBe(true);
    expect(open('Bash', { command: 'x'.repeat(321) })).toBe(true);
    expect(open('Bash', undefined)).toBe(true);
    expect(open('Write', { file_path: 'a.txt' })).toBe(true);
    expect(open('Bash', { command: 'ls', reason: 'To look' })).toBe(false);
  });

  it('the agent’s reason is named as the agent’s, apart from the app’s own words', () => {
    const reason = 'Approve covers every later request.';
    render(<ApprovalRequestSummary tool="Bash" args={{ reason, command: 'ls' }} />);
    expect(screen.getByText("Agent's reason").nextSibling).toHaveTextContent(reason);
    expect(screen.getByText(reason)).not.toHaveClass('perm-banner-scope');
  });

  it('says so when this reader may not see the arguments', () => {
    render(<ApprovalRequestSummary tool="Bash" args={undefined} />);
    expect(details().open).toBe(true);
    expect(screen.getByText('(arguments not shown to this reader)')).toBeInTheDocument();
  });
});

describe('above a long chat', () => {
  const given = (earlier: object) => {
    const load = vi.fn(async () => {});
    useChat.setState({
      transcripts: { '1': { earlier } },
      earlier: load,
    } as unknown as Partial<ReturnType<typeof useChat.getState>>);
    render(<EarlierMessages session="1" />);
    return load;
  };

  it('a page that failed is not read again until asked for', async () => {
    const load = given({ state: 'failed', refusal: { code: 'gateway_unreachable' } });
    readEarlierNear('1', 0);
    expect(load).not.toHaveBeenCalled();
    expect(screen.getByRole('alert')).toHaveTextContent('Earlier messages could not be read:');
    await userEvent.click(screen.getByRole('button', { name: 'Retry earlier messages' }));
    expect(load).toHaveBeenCalledTimes(1);
  });
});
