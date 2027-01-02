import { describe, expect, it } from 'vitest';
import { accountChoice, kindName, pickerChoices, type AccountView } from './picker';
import { ACCOUNTS, CLAUDE, CODEX } from './test-fixtures';

describe('the picker', () => {
  it('offers exactly the admitted manifests, in the kernel’s order', () => {
    const choices = pickerChoices([CODEX, CLAUDE], ACCOUNTS);
    expect(choices.map((c) => c.harness)).toEqual(['codex', 'claude-code']);
    expect(pickerChoices([], ACCOUNTS)).toEqual([]);
  });

  it('lists every enrolled account, and an unusable one disabled with its reason', () => {
    const [claude] = pickerChoices([CLAUDE], ACCOUNTS);
    const byLabel = Object.fromEntries(claude.accounts.map((a) => [a.label, a]));
    expect(claude.accounts.map((a) => a.label)).toEqual(ACCOUNTS.map((a) => a.label));

    expect(byLabel['work-key']).toMatchObject({ usable: true });
    expect(byLabel.subscription).toMatchObject({
      usable: false,
      why: 'Expired: its credential expired. Nothing renews it.',
      next: 'Sign in again.',
      models: [],
    });
    expect(byLabel['old-key']).toMatchObject({
      usable: false,
      why: 'Refused: the provider refused its credential.',
    });
    // A kind the manifest does not take.
    expect(byLabel.openai).toMatchObject({
      usable: false,
      why: 'claude-code does not take OpenAI API key accounts.',
    });
    for (const a of claude.accounts) {
      if (!a.usable) expect(a.why?.length).toBeGreaterThan(0);
    }
  });

  it('offers exactly the manifest’s models for the account’s kind, and nothing else', () => {
    const [claude, codex] = pickerChoices([CLAUDE, CODEX], ACCOUNTS);
    expect(claude.accounts.find((a) => a.label === 'work-key')?.models).toEqual([
      'model-large',
      'model-small',
    ]);
    expect(codex.accounts.find((a) => a.label === 'openai')?.models).toEqual(['model-o']);
    expect(codex.accounts.find((a) => a.label === 'work-key')?.usable).toBe(false);
  });

  it('says when a kind has no model, and when no account of a kind is enrolled', () => {
    const empty = { ...CLAUDE, accounts: { 'anthropic-api-key': [] } };
    expect(accountChoice(empty, ACCOUNTS[0])).toMatchObject({
      usable: false,
      why: 'claude-code has no model admitted for Anthropic API key accounts.',
    });
    const [claude] = pickerChoices([CLAUDE], [ACCOUNTS[0]]);
    expect(claude.kindsWithoutAccount).toEqual(['anthropic-oauth']);
  });

  it('shows an account whose saved file can’t be used with why, its kind known or not', () => {
    const why = (state: 'unreadable' | 'unknown', reason: string, kind?: string) =>
      accountChoice(CLAUDE, { label: 'bad', state, reason, renews: false, kind });
    expect(why('unreadable', 'damaged')).toEqual({
      label: 'bad',
      kind: undefined,
      usable: false,
      why: 'Its saved file is damaged.',
      models: [],
    });
    expect(why('unreadable', 'exposed', 'anthropic-api-key')).toMatchObject({
      usable: false,
      why: expect.stringContaining('Treat the key as leaked.'),
    });
    // The harness would take the kind, and the reason is still the file's.
    expect(why('unknown', 'newer', 'anthropic-api-key').why).toContain('newer version');
    expect(why('unknown', 'read_failed').why).toContain('can’t be read just now');
    expect(kindName(undefined)).toBe('Kind not known');
  });

  it('shows an account in a state from a newer kernel, and does not offer it', () => {
    const odd = { ...ACCOUNTS[0], state: 'suspended' } as unknown as AccountView;
    expect(accountChoice(CLAUDE, odd)).toMatchObject({ usable: false, why: 'State “suspended”.' });
  });
});
