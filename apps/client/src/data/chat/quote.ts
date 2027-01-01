// A reply's quote, sent as part of the message's text (docs/app.md, slice 38):
//
//   > You wrote:
//   > The first line of the message
//   > and the next.
//
//   The owner's own words.
//
// The agent reads it as any quoted text, and the screens tell it from the
// owner's own words by the same form. Nothing else is sent with it.

/** Who wrote the quoted message: the owner, this chat's agent, or someone by name. */
export type Author = 'owner' | 'agent' | { name: string };

export interface Quote {
  author: Author;
  /** The message's own words, shortened as `excerpt` does. */
  text: string;
}

/** The longest quote, in characters, and what is kept of a longer message: today's limits. */
const LONGEST = 1_200;
const HEAD = 900;
const TAIL = 300;
const CUT = '\n[… excerpt truncated …]\n';

/**
 * What a quote holds of a message. The chat has the rest of a long one, so its
 * start and end are enough to say which it is.
 */
export function excerpt(text: string): string {
  // By whole characters, so that none is cut in half.
  const chars = [...text.trim().replace(/\r\n?/g, '\n')];
  return chars.length <= LONGEST
    ? chars.join('')
    : chars.slice(0, HEAD).join('') + CUT + chars.slice(-TAIL).join('');
}

const ATTRIBUTION = /^> (.+) wrote:$/;

/** The owner's view of who wrote it, as the agent reads it. */
function attribution(author: Author): string {
  if (author === 'owner') return 'I';
  return author === 'agent' ? 'You' : author.name;
}

function authorOf(attributed: string): Author {
  if (attributed === 'I') return 'owner';
  return attributed === 'You' ? 'agent' : { name: attributed };
}

/** The text that is sent: the quote, then the owner's own words. */
export function withQuote(quote: Quote, text: string): string {
  const lines = [`${attribution(quote.author)} wrote:`, ...quote.text.split('\n')];
  return `${lines.map((l) => (l ? `> ${l}` : '>')).join('\n')}\n\n${text}`;
}

/** A sent text's quote, if it begins with one, and the writer's own words. */
export function splitQuote(sent: string): { quote?: Quote; text: string } {
  const lines = sent.split('\n');
  const attributed = ATTRIBUTION.exec(lines[0])?.[1];
  const end = lines.findIndex((l) => !/^>( |$)/.test(l));
  // Without a quoted line, a blank one and words of its own, it is not a reply.
  if (!attributed || end < 2 || lines[end] !== '' || end === lines.length - 1) return { text: sent };
  return {
    quote: {
      author: authorOf(attributed),
      text: lines
        .slice(1, end)
        .map((l) => l.slice(2))
        .join('\n'),
    },
    text: lines.slice(end + 1).join('\n'),
  };
}
