// The line between two panels, from today's components/ResizeDivider.tsx:
// dragged, moved with the arrow keys, or put back with a double click.

import { useRef } from 'react';

export function ResizeDivider({
  label,
  value,
  min,
  max,
  onChange,
  onReset,
  direction = 1,
  step = 10,
  unit = 'px',
  pixelsToValue = (pixels) => pixels,
  className = '',
}: {
  label: string;
  value: number;
  min: number;
  max: number;
  onChange: (value: number) => void;
  onReset: () => void;
  /** -1 when the panel it sizes comes after it. */
  direction?: 1 | -1;
  /** How far an arrow key moves it, in the value's unit. */
  step?: number;
  unit?: string;
  /** For a value that is not in pixels. */
  pixelsToValue?: (pixels: number) => number;
  className?: string;
}) {
  const drag = useRef<{ id: number; x: number; value: number } | null>(null);
  const change = (next: number) => onChange(Math.max(min, Math.min(max, next)));
  const drop = () => {
    drag.current = null;
  };
  return (
    <button
      type="button"
      role="separator"
      className={`resize-divider ${className}`.trim()}
      aria-label={label}
      aria-orientation="vertical"
      aria-valuemin={Math.round(min)}
      aria-valuemax={Math.round(max)}
      aria-valuenow={Math.round(value)}
      aria-valuetext={`${Math.round(value)}${unit}`}
      title={`${label}. Drag or use arrow keys; double-click to reset.`}
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        e.currentTarget.focus();
        drag.current = { id: e.pointerId, x: e.clientX, value };
        e.currentTarget.setPointerCapture?.(e.pointerId);
      }}
      onPointerMove={(e) => {
        const start = drag.current;
        if (start?.id !== e.pointerId) return;
        change(start.value + pixelsToValue(e.clientX - start.x) * direction);
      }}
      onPointerUp={drop}
      onPointerCancel={drop}
      onLostPointerCapture={drop}
      onDoubleClick={onReset}
      onKeyDown={(e) => {
        const next = {
          ArrowLeft: value - step * direction,
          ArrowRight: value + step * direction,
          Home: min,
          End: max,
        }[e.key];
        if (next === undefined) return;
        e.preventDefault();
        change(next);
      }}
    >
      <span aria-hidden="true" />
    </button>
  );
}
