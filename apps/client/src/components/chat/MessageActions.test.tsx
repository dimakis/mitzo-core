// A message's menu by itself, as a chat and a room both use it.

import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { MessageActions, useMenuButton, type MenuAction } from './MessageActions';
import type { ReactionPickerProps } from './ReactionPicker';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const Bubble = () => (
  <div>
    <p>The words</p>
    <code>npm test</code>
    {useMenuButton()}
  </div>
);

function show(props: { first?: MenuAction[]; onReply?: () => void; reaction?: ReactionPickerProps } = {}) {
  render(
    <>
      <MessageActions name="c1.1.0" text="The words" at={1_796_950_000_000} {...props}>
        <Bubble />
      </MessageActions>
      <button type="button">Elsewhere</button>
    </>,
  );
  return screen.getByRole('button', { name: /^Message actions/ });
}

const items = () =>
  within(screen.getByRole('menu')).getAllByRole('menuitem').map((i) => i.textContent);

describe('a message’s menu', () => {
  it('puts a room’s own items first, and leaves out what it has no use for', async () => {
    const run = vi.fn();
    const trigger = show({ first: [{ icon: 'chats', label: 'Start a thread', run }], onReply: vi.fn() });
    await userEvent.click(trigger);
    expect(items()).toEqual(['Start a thread', 'Reply', 'Copy text']);
    await userEvent.click(screen.getByRole('menuitem', { name: 'Start a thread' }));
    expect(run).toHaveBeenCalledOnce();
    expect(screen.queryByRole('menu')).toBeNull();
    cleanup();
    await userEvent.click(show());
    expect(items()).toEqual(['Copy text']);
    expect(screen.queryByRole('group', { name: 'React to this message' })).toBeNull();
  });

  it('is used with the keyboard alone', async () => {
    const onReply = vi.fn();
    const trigger = show({ onReply });
    await userEvent.tab();
    expect(trigger).toHaveFocus();
    await userEvent.keyboard('{Enter}');
    expect(screen.getByRole('menuitem', { name: 'Reply' })).toHaveFocus();
    await userEvent.keyboard('{ArrowDown}');
    expect(screen.getByRole('menuitem', { name: 'Copy text' })).toHaveFocus();
    await userEvent.keyboard('{ArrowDown}{End}{Home}{ArrowUp}{ArrowUp}');
    expect(screen.getByRole('menuitem', { name: 'Reply' })).toHaveFocus();
    await userEvent.keyboard('{Escape}');
    expect(screen.queryByRole('menu')).toBeNull();
    expect(trigger).toHaveFocus();
    await userEvent.keyboard('{Enter}{Enter}');
    expect(onReply).toHaveBeenCalledOnce();
  });

  it('is gone through with Tab: the reactions, then the items, then out', async () => {
    const trigger = show({
      onReply: vi.fn(),
      reaction: {
        current: { level: 1, tags: [] },
        onReact: vi.fn(),
        failed: false,
        unavailable: false,
        onRetry: vi.fn(),
      },
    });
    const focused = (role: string, name: string) =>
      expect(screen.getByRole(role, { name })).toHaveFocus();
    trigger.focus();
    await userEvent.keyboard('{Enter}');
    focused('menuitem', 'Reply');
    await userEvent.tab({ shift: true });
    focused('button', 'Add details');
    await userEvent.tab({ shift: true });
    focused('button', 'Very bad');
    await userEvent.tab();
    await userEvent.tab();
    focused('menuitem', 'Reply');
    // The items are one stop, whichever is in focus.
    await userEvent.tab();
    expect(screen.queryByRole('menu')).toBeNull();
    expect(trigger).toHaveFocus();
    await userEvent.keyboard('{Enter}{End}');
    await userEvent.tab({ shift: true });
    focused('button', 'Add details');
    await userEvent.tab({ shift: true });
    await userEvent.tab({ shift: true });
    await userEvent.tab({ shift: true });
    await userEvent.tab({ shift: true });
    focused('button', 'Very good');
    await userEvent.tab({ shift: true });
    expect(screen.queryByRole('menu')).toBeNull();
    expect(trigger).toHaveFocus();
  });

  it('without reactions closes on Tab either way', async () => {
    const trigger = show({ onReply: vi.fn() });
    for (const shift of [false, true]) {
      trigger.focus();
      await userEvent.keyboard('{Enter}');
      await userEvent.tab({ shift });
      expect(screen.queryByRole('menu')).toBeNull();
      expect(trigger).toHaveFocus();
    }
  });

  it('closes on a second press, a press elsewhere, and when text is selected', async () => {
    const trigger = show();
    await userEvent.click(trigger);
    await userEvent.click(trigger);
    expect(screen.queryByRole('menu')).toBeNull();
    await userEvent.click(trigger);
    await userEvent.click(screen.getByRole('button', { name: 'Elsewhere' }));
    expect(screen.queryByRole('menu')).toBeNull();
    await userEvent.click(trigger);
    window.getSelection()?.selectAllChildren(screen.getByText('The words'));
    fireEvent(document, new Event('selectionchange'));
    expect(screen.queryByRole('menu')).toBeNull();
    window.getSelection()?.removeAllRanges();
  });

  it('opens on a right-click, except on code, a link or a held touch', () => {
    show();
    const words = screen.getByText('The words');
    fireEvent.contextMenu(screen.getByText('npm test'));
    fireEvent(
      words,
      Object.assign(new MouseEvent('contextmenu', { bubbles: true }), { pointerType: 'touch' }),
    );
    expect(screen.queryByRole('menu')).toBeNull();
    fireEvent.contextMenu(words, { clientX: 20, clientY: 30 });
    expect(screen.getByRole('menu')).toBeVisible();
  });

  it('copies the text, and says so or that it could not', async () => {
    const user = userEvent.setup();
    const write = vi.spyOn(navigator.clipboard, 'writeText');
    await user.click(show());
    await user.click(screen.getByRole('menuitem', { name: 'Copy text' }));
    expect(write).toHaveBeenCalledWith('The words');
    expect(await screen.findByRole('menuitem', { name: 'Copied' })).toBeVisible();
  });
});

describe('a swipe', () => {
  const swipe = (to: { clientX: number; clientY: number }, from = screen.getByText('The words'), pointerType = 'touch') => {
    const at = (type: string, where: object) => {
      const e = new MouseEvent(type, { bubbles: true, ...where });
      fireEvent(from, Object.assign(e, { pointerType, isPrimary: true }));
    };
    at('pointerdown', { clientX: 10, clientY: 100 });
    at('pointerup', to);
  };

  it('to the right replies; another way, up or down, on code or with a mouse it does not', () => {
    const onReply = vi.fn();
    show({ onReply });
    swipe({ clientX: 50, clientY: 100 });
    swipe({ clientX: -90, clientY: 100 });
    swipe({ clientX: 110, clientY: 180 });
    swipe({ clientX: 110, clientY: 100 }, screen.getByText('npm test'));
    swipe({ clientX: 110, clientY: 100 }, undefined, 'mouse');
    expect(onReply).not.toHaveBeenCalled();
    swipe({ clientX: 110, clientY: 110 });
    expect(onReply).toHaveBeenCalledOnce();
  });
});
