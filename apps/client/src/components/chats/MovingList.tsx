// A list whose rows slide to a new order, from today's
// components/MotionList.tsx: the rows are measured before React moves them, the
// row at the top of the screen stays where it is, and the rest slide.

import { Component, createRef, type ReactElement } from 'react';

interface Before {
  tops: Map<string, number>;
  scroller: HTMLElement | null;
}

const order = (rows: ReactElement[]) => rows.map((r) => r.key).join(' ');

/** How long a move takes, and its curve, from the theme; null when nothing should move. */
function motion(): KeyframeAnimationOptions | null {
  if (window.matchMedia?.('(prefers-reduced-motion: reduce)').matches) return null;
  const theme = getComputedStyle(document.documentElement);
  const duration = parseFloat(theme.getPropertyValue('--motion-duration-standard'));
  if (!(duration > 0)) return null;
  return { duration, easing: theme.getPropertyValue('--motion-ease').trim() || 'ease' };
}

/** Each child's key is also its element's `data-key`. */
export class MovingList extends Component<{ children: ReactElement[] }, object, Before | null> {
  private root = createRef<HTMLDivElement>();

  private rows() {
    return [...(this.root.current?.children ?? [])] as HTMLElement[];
  }

  getSnapshotBeforeUpdate(previous: { children: ReactElement[] }): Before | null {
    if (order(previous.children) === order(this.props.children)) return null;
    return {
      tops: new Map(this.rows().map((r) => [r.dataset.key!, r.getBoundingClientRect().top])),
      scroller: this.root.current?.closest<HTMLElement>('.session-list-scroll') ?? null,
    };
  }

  componentDidUpdate(_props: unknown, _state: unknown, before: Before | null) {
    if (!before) return;
    const { tops, scroller } = before;
    const rows = this.rows();
    if (scroller && scroller.scrollTop > 0) {
      const edge = scroller.getBoundingClientRect().top;
      const heldKey = [...tops].find(([, top]) => top >= edge)?.[0];
      const held = rows.find((r) => r.dataset.key === heldKey);
      if (held) scroller.scrollTop += held.getBoundingClientRect().top - tops.get(heldKey!)!;
    }
    const how = motion();
    if (!how) return;
    // Every row is measured before the first one moves.
    const moves = rows.map((row) => ({
      row,
      by: (tops.get(row.dataset.key!) ?? NaN) - row.getBoundingClientRect().top,
    }));
    for (const { row, by } of moves) {
      if (!(Math.abs(by) >= 0.5)) continue;
      // A row that rises stays in front of those it passes.
      const zIndex = by > 0 ? '1' : '0';
      row.animate?.(
        [
          { translate: `0 ${by}px`, zIndex },
          { translate: '0 0', zIndex },
        ],
        how,
      );
    }
  }

  render() {
    return (
      <div ref={this.root} className="session-list">
        {this.props.children}
      </div>
    );
  }
}
