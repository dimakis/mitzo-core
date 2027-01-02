// Whether the owner is moving through a list, from today's
// hooks/useListBrowsing.ts: until a full second after the last scroll, touch or
// key in it. The list keeps its order meanwhile, so no row moves under a tap.

import { useEffect, useState, type RefObject } from 'react';

const SETTLE_MS = 1000;

export function useBrowsing(list: RefObject<HTMLElement | null>): boolean {
  const [browsing, setBrowsing] = useState(false);
  useEffect(() => {
    const el = list.current;
    if (!el) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let pressed = false;
    // The focus counts when keys moved it there, or in a field: not after a tap.
    let keys = false;
    const focused = () =>
      el.contains(document.activeElement) &&
      (keys || document.activeElement instanceof HTMLInputElement);
    const hold = () => {
      clearTimeout(timer);
      setBrowsing(true);
    };
    const release = () => {
      clearTimeout(timer);
      timer = setTimeout(() => {
        if (!pressed && !focused()) setBrowsing(false);
      }, SETTLE_MS);
    };
    const moved = () => {
      hold();
      release();
    };
    const press = () => {
      pressed = true;
      keys = false;
      hold();
    };
    const lift = () => {
      if (!pressed) return;
      pressed = false;
      release();
    };
    const key = (e: KeyboardEvent) => {
      if (e.key !== 'Tab' && !el.contains(document.activeElement)) return;
      keys = true;
      if (el.contains(document.activeElement)) moved();
    };
    const focus = () => (focused() ? hold() : release());
    const leave = () => {
      pressed = false;
      keys = false;
      release();
    };

    const heard = new AbortController();
    const on = { signal: heard.signal, passive: true };
    el.addEventListener('scroll', moved, on);
    el.addEventListener('wheel', moved, on);
    // A finger that scrolls cancels its pointer but still touches the list.
    el.addEventListener('pointerdown', press, on);
    el.addEventListener('touchstart', press, on);
    document.addEventListener('pointerup', lift, on);
    document.addEventListener('touchend', lift, on);
    document.addEventListener('touchcancel', lift, on);
    document.addEventListener('keydown', key, on);
    document.addEventListener('focusin', focus, on);
    document.addEventListener('focusout', release, on);
    window.addEventListener('blur', leave, on);
    return () => {
      clearTimeout(timer);
      heard.abort();
    };
  }, [list]);
  return browsing;
}
