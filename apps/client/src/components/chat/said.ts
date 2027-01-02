// What a transcript's item says, and who says it: the words a menu copies and
// a reply quotes.

import type { TranscriptItem } from '../../data/chat/model';
import { splitQuote, type Author } from '../../data/chat/quote';
import { asText } from './toolText';

function writerOf(origin: string): Author {
  if (origin === 'owner') return 'owner';
  return { name: origin.startsWith('agent:') ? 'Another chat' : origin.replace(/^service:/, '') };
}

/** Null for an item that is not a message, or whose words this reader may not read. */
export function saidIn(item: TranscriptItem): { author: Author; text: string } | null {
  let said: { author: Author; text: string };
  if ((item.kind === 'input' || item.kind === 'steer') && item.text !== undefined) {
    const author = writerOf(item.origin);
    // The owner's own words, without what they reply to.
    said = { author, text: author === 'owner' ? splitQuote(item.text).text : item.text };
  } else if (item.kind === 'content' && item.contentKind === 'assistant' && item.body !== undefined) {
    said = { author: 'agent', text: asText(item.body) };
  } else return null;
  return said.text.trim() ? said : null;
}
