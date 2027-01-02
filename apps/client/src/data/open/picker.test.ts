import { describe, expect, it } from 'vitest';
import { accountChoice, mayBeAllowed, pickerChoices, type AccountView } from './picker';
import { ACCOUNTS, CLAUDE, CODEX, TOOLS } from './test-fixtures';

describe('allowing a tool in a chat', () => {
  const withTools = { ...CLAUDE, tools: TOOLS };
  const offered = (tool: string, ...more: (typeof CLAUDE)[]) =>
    mayBeAllowed([withTools, ...more], tool);

  it('is offered for a tool that changes something and that an override settles', () => {
    expect(TOOLS.map((t) => t.name).filter((name) => offered(name))).toEqual(['gws_run', 'note_add']);
  });

  it('is not offered for a tool no manifest has, or from a kernel that does not name its tools', () => {
    expect(offered('gws_send')).toBe(false);
    expect(mayBeAllowed([CLAUDE], 'gws_run')).toBe(false);
    expect(offered('gws_run', CODEX)).toBe(true);
  });

  it('is not offered where one manifest says otherwise, or has a mark this client does not know', () => {
    const marked = (mark: string) => ({ ...CODEX, tools: [{ ...TOOLS[0], mark }] });
    expect(offered('gws_run', marked('always_asks'))).toBe(false);
    expect(offered('gws_run', marked('asks_on_sunday'))).toBe(false);
    expect(offered('gws_run', marked('none'))).toBe(true);
  });
});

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

  it('shows an account in a state from a newer kernel, and does not offer it', () => {
    const odd = { ...ACCOUNTS[0], state: 'suspended' } as unknown as AccountView;
    expect(accountChoice(CLAUDE, odd)).toMatchObject({ usable: false, why: 'State “suspended”.' });
  });
});
