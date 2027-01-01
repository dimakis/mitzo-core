// A new chat's empty state, from today's components/ChatWelcome.tsx: the
// wordmark, which falls in pieces when the first message is sent, and falls
// and returns on a double tap. Decoration only: it holds no text and nothing
// waits for it. Without motion, or before the picture is read, it just goes.

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { LOGO, PIECE, piece, place } from './waterfall';

const DOUBLE_TAP_MS = 350;

/** The squares of the wordmark that have something in them. */
function squares(logo: HTMLImageElement): { x: number; y: number }[] {
  const canvas = document.createElement('canvas');
  Object.assign(canvas, LOGO);
  const context = canvas.getContext('2d');
  if (!context) return [];
  context.drawImage(logo, 0, 0, LOGO.width, LOGO.height);
  const { data } = context.getImageData(0, 0, LOGO.width, LOGO.height);
  const seen = new Set<number>();
  for (let i = 3; i < data.length; i += 4) {
    if (data[i] <= 4) continue;
    const at = (i - 3) / 4;
    const x = at % LOGO.width;
    const y = Math.floor(at / LOGO.width);
    seen.add((y - (y % PIECE)) * LOGO.width + x - (x % PIECE));
  }
  return [...seen].map((at) => ({ x: at % LOGO.width, y: Math.floor(at / LOGO.width) }));
}

/** The wordmark in the theme's accent, to cut the pieces from. */
function stampOf(logo: HTMLImageElement, color: string): HTMLCanvasElement | null {
  const canvas = document.createElement('canvas');
  Object.assign(canvas, LOGO);
  const context = canvas.getContext('2d');
  if (!context) return null;
  context.drawImage(logo, 0, 0, LOGO.width, LOGO.height);
  context.globalCompositeOperation = 'source-in';
  context.fillStyle = color;
  context.fillRect(0, 0, LOGO.width, LOGO.height);
  return canvas;
}

/** A duration token (styles/tokens.css), in milliseconds. */
function duration(name: string): number {
  const value = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
  return parseFloat(value) * (value.endsWith('ms') ? 1 : 1000);
}

const still = () => window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? true;

export function ChatWelcome({ active }: { active: boolean }) {
  const root = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const logo = useRef<HTMLImageElement | null>(null);
  const frame = useRef(0);
  const lastTap = useRef(-Infinity);
  const [shown, setShown] = useState(active);
  const [falling, setFalling] = useState(false);

  useEffect(() => {
    const image = new Image();
    image.onload = () => {
      logo.current = image;
    };
    image.src = '/mitzo-wordmark.png';
    return () => {
      image.onload = null;
      cancelAnimationFrame(frame.current);
    };
  }, []);

  // It covers the messages and the composer's status, down to the field.
  useLayoutEffect(() => {
    const el = root.current;
    const chat = el?.closest('.workspace-chat');
    const area = chat?.querySelector('.chat-messages');
    const row = chat?.querySelector('.chat-input-row');
    if (!active || !el || !chat || !area || !row) return;
    const measure = () => {
      const from = chat.getBoundingClientRect();
      const box = area.getBoundingClientRect();
      el.style.top = `${box.top - from.top}px`;
      el.style.left = `${box.left - from.left}px`;
      el.style.width = `${box.width}px`;
      el.style.height = `${Math.max(0, row.getBoundingClientRect().top - box.top)}px`;
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    observer.observe(chat);
    observer.observe(area);
    return () => observer.disconnect();
  }, [active]);

  /** Lets the wordmark fall; `back` brings it back after a pause. */
  const fall = useCallback((back: boolean) => {
    cancelAnimationFrame(frame.current);
    const end = () => {
      setFalling(false);
      setShown(back);
    };
    const el = root.current;
    const layer = canvas.current;
    const image = logo.current;
    if (!el || !layer || !image || still()) return end();
    const width = el.clientWidth;
    const height = el.clientHeight;
    const context = layer.getContext('2d');
    const stamp = stampOf(image, getComputedStyle(el).color);
    const [down, pause, up] = ['', '-pause', '-return'].map((part) =>
      duration(`--motion-duration-waterfall${part}`),
    );
    if (!context || !stamp || !width || !height || !(down > 0 && pause > 0 && up > 0)) return end();

    const own = el.getBoundingClientRect();
    const row = el.closest('.workspace-chat')?.querySelector('.chat-input-row');
    const sides = row?.getBoundingClientRect() ?? own;
    const left = Math.max(0, sides.left - own.left) + 16;
    const right = Math.min(width, sides.right - own.left) - 16;
    const ratio = Math.min(window.devicePixelRatio || 1, 2);
    layer.width = width * ratio;
    layer.height = height * ratio;
    context.scale(ratio, ratio);
    const pieces = squares(image).map(({ x, y }) => piece(x, y));
    const draw = (time: number) => {
      context.clearRect(0, 0, width, height);
      for (const p of pieces) {
        const at = place(p, time, width, height, left, right);
        if (!at.alpha) continue;
        context.globalAlpha = at.alpha * 0.65;
        context.drawImage(stamp, p.x, p.y, PIECE, PIECE, at.x, at.y, PIECE, PIECE);
      }
    };
    const started = performance.now();
    const tick = (now: number) => {
      const t = now - started;
      if (t >= (back ? down + pause + up : down)) {
        context.clearRect(0, 0, width, height);
        return end();
      }
      if (t < down) draw(Math.max(0, t / down));
      else if (t < down + pause) context.clearRect(0, 0, width, height);
      else draw(1 - (t - down - pause) / up);
      frame.current = requestAnimationFrame(tick);
    };
    setShown(true);
    setFalling(true);
    frame.current = requestAnimationFrame(tick);
  }, []);

  const was = useRef(active);
  useEffect(() => {
    if (was.current === active) return;
    was.current = active;
    if (!active) return fall(false);
    cancelAnimationFrame(frame.current);
    setFalling(false);
    setShown(true);
  }, [active, fall]);

  const replay = () => {
    if (!falling) fall(true);
  };
  return (
    <div ref={root} className="chat-welcome" hidden={!shown} aria-hidden={!active || undefined}>
      <canvas ref={canvas} hidden={!falling} aria-hidden="true" />
      <button
        type="button"
        className="chat-welcome-logo"
        hidden={falling}
        aria-label="Replay Mitzo waterfall"
        onDoubleClick={replay}
        // From the keyboard: one press, which has no double click.
        onClick={(e) => e.detail === 0 && replay()}
        onPointerUp={(e) => {
          if (e.pointerType !== 'touch') return;
          const twice = e.timeStamp - lastTap.current < DOUBLE_TAP_MS;
          lastTap.current = twice ? -Infinity : e.timeStamp;
          if (twice) replay();
        }}
      >
        <span aria-hidden="true" />
      </button>
    </div>
  );
}
