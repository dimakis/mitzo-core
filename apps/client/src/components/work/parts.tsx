// Pieces the Work screens share. No data access here beyond the controller.

import type { ReactNode } from 'react';
import { describeRefusal } from '../../data/refusals';
import type { Refusal } from '../../data/gateway';

/** A refusal in words, with its next step. */
export function RefusalLine({ refusal, children }: { refusal: Refusal; children?: ReactNode }) {
  const { text, next } = describeRefusal(refusal);
  const detail = 'detail' in refusal && refusal.detail ? refusal.detail : null;
  return (
    <div className="work-notice" role="alert">
      <p>
        {text} <span className="refusal-next">{next}</span>
      </p>
      {detail && <p className="work-detail">{detail}</p>}
      {children}
    </div>
  );
}

export function levelLabel(level: string | null): string {
  return level === 'outcome'
    ? 'Outcome'
    : level === 'feature'
      ? 'Feature'
      : level === 'slice'
        ? 'Slice'
        : 'Unclassified';
}

export function when(iso: string | null | undefined): string {
  if (!iso) return 'unknown';
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString();
}

export function bytes(n: number): string {
  return n < 1024 ? `${n} B` : n < 1024 * 1024 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1048576).toFixed(1)} MB`;
}
