// The line between two panels, from today's components/ResizeDivider.tsx:
// dragged, moved with the arrow keys, or put back with a double click.

import { useRef } from 'react';

const STEP = 10;

export function ResizeDivider({
  label,
  value,
  min,
  max,
  onChange,
  onReset,
}: {
  label: string;
  value: number;
  min: number;
  max: number;
  onChange: (value: number) => void;
  onReset: () => void;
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
      className="resize-divider"
      aria-label={label}
      aria-orientation="vertical"
      aria-valuemin={Math.round(min)}
      aria-valuemax={Math.round(max)}
      aria-valuenow={Math.round(value)}
      aria-valuetext={`${Math.round(value)}px`}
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
        if (start?.id === e.pointerId) change(start.value + e.clientX - start.x);
      }}
      onPointerUp={drop}
      onPointerCancel={drop}
      onLostPointerCapture={drop}
      onDoubleClick={onReset}
      onKeyDown={(e) => {
        const next = {
          ArrowLeft: value - STEP,
          ArrowRight: value + STEP,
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
