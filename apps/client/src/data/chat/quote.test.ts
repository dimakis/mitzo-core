import { describe, expect, it } from 'vitest';
import { excerpt, splitQuote, withQuote, type Quote } from './quote';

describe('a reply', () => {
  it('quotes the message line by line, then has the owner’s own words', () => {
    expect(withQuote({ author: 'agent', text: 'First.\n\nSecond.' }, 'Why?')).toBe(
      '> You wrote:\n> First.\n>\n> Second.\n\nWhy?',
    );
  });

  it.each<[string, Quote]>([
    ['the agent’s message', { author: 'agent', text: 'One line.' }],
    ['the owner’s own', { author: 'owner', text: 'One.\n\nTwo.\n' }],
    ['another’s, which holds a quote itself', { author: { name: 'Nightly tidy' }, text: '> You wrote:\n> a\n\nb' }],
    ['a code block', { author: 'agent', text: '```ts\n  const a = 1;\n```' }],
  ])('is told apart again: %s', (_what, quote) => {
    for (const text of ['Why?', 'Two lines\n\n> and a quote of my own\n\nof it']) {
      expect(splitQuote(withQuote(quote, text))).toEqual({ quote, text });
    }
  });

  it.each([
    'Just words.',
    '> A quote that says not whose it is\n\nand words',
    '> You wrote:\n\nnothing was quoted',
    '> You wrote:\n> only a quote',
    '> You wrote:\n> no blank line\nwords',
    '',
  ])('is not seen in a text of another form: %j', (text) => {
    expect(splitQuote(text)).toEqual({ text });
  });
});

describe('a quote’s excerpt', () => {
  it('is the whole message up to the limit', () => {
    expect(excerpt('  a\r\nb  ')).toBe('a\nb');
    expect(excerpt('x'.repeat(1_200))).toBe('x'.repeat(1_200));
  });

  it('keeps the start and the end of a longer one, and cuts no character in half', () => {
    const cut = excerpt(`${'🌱'.repeat(1_000)}${'z'.repeat(1_000)}`);
    expect(cut).toBe(`${'🌱'.repeat(900)}\n[… excerpt truncated …]\n${'z'.repeat(300)}`);
    // Quoting what is shown of it gives the same.
    expect(excerpt(excerpt('word '.repeat(500)))).toHaveLength(excerpt('word '.repeat(500)).length);
  });
});
