// The Inbox's search and filters, from today's pages/UnifiedInboxView.tsx, over
// the items that wait now. They are kept in the page's address, as today, so
// they are still there on the way back from a chat.

import { useEffect, useRef, useState } from 'react';
import type { NeedsYouItem } from '../../data/gateway';
import { itemSentence, kindTitle } from '../../data/needs-you/describe';
import { Icon } from '../chat/Icon';

/** An item, and the name of where it waits. */
export interface Placed {
  item: NeedsYouItem;
  place: string;
}

const KEYS = ['source', 'type', 'status', 'age'] as const;
type Key = (typeof KEYS)[number];

/** Whether an item holds up an agent, in words. */
export const GROUPS: Record<NeedsYouItem['group'], string> = {
  blocking: 'Blocking an agent',
  decision: 'Nothing blocked',
};
const AGES: Record<string, string> = { today: 'Today', week: 'Last week', month: 'Last month' };

/** Where an item waits, as the address names it: its session, or Mitzo itself. */
const sourceOf = (item: NeedsYouItem) => item.session ?? 'mitzo';

/** The earliest an item of `age` can be from. */
function earliest(age: string, now: number): number {
  if (age === 'today') return new Date(now).setHours(0, 0, 0, 0);
  return now - (age === 'week' ? 7 : 30) * 86_400_000;
}

/** The items the address asks for, in their order; all of them when it asks for none. */
export function narrow(all: Placed[], params: URLSearchParams, now: number): Placed[] {
  const words = (params.get('q') ?? '').trim().toLowerCase();
  const [source, type, status, age] = KEYS.map((key) => params.get(key));
  return all.filter(
    ({ item, place }) =>
      (!words ||
        [itemSentence(item), kindTitle(item.kind), place].some((t) =>
          t.toLowerCase().includes(words),
        )) &&
      (!source || sourceOf(item) === source) &&
      (!type || item.kind === type) &&
      (!status || item.group === status) &&
      (!age || (Object.hasOwn(AGES, age) && item.since >= earliest(age, now))),
  );
}

export function Filters({
  all,
  params,
  change,
}: {
  all: Placed[];
  params: URLSearchParams;
  change: (key: Key | 'q', value: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const words = params.get('q') ?? '';
  // The box holds what is typed and the address follows it: the router renders
  // an address late, and a box that showed it would lose letters.
  const box = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (box.current && box.current !== document.activeElement) box.current.value = words;
  }, [words]);

  const options: Record<Key, { label: string; none: string; values: Map<string, string> }> = {
    source: {
      label: 'Source',
      none: 'All sources',
      values: new Map(all.map(({ item, place }) => [sourceOf(item), place])),
    },
    type: {
      label: 'Type',
      none: 'All types',
      values: new Map(all.map(({ item }) => [item.kind, kindTitle(item.kind)])),
    },
    status: { label: 'Status', none: 'Any status', values: new Map(Object.entries(GROUPS)) },
    age: { label: 'Date', none: 'Any time', values: new Map(Object.entries(AGES)) },
  };
  const applied = KEYS.flatMap((key) => {
    const value = params.get(key);
    if (!value) return [];
    // What it names may have been resolved since; it still narrows the list.
    const { label, values } = options[key];
    if (!values.has(value)) values.set(value, `${label}: nothing waiting`);
    return [{ key, name: values.get(value) }];
  });

  return (
    <>
      <input
        ref={box}
        type="search"
        className="inbox-search"
        aria-label="Search your inbox"
        placeholder="Search your inbox"
        defaultValue={words}
        onChange={(e) => change('q', e.target.value)}
      />
      <div className="inbox-filters">
        <button type="button" aria-expanded={open} onClick={() => setOpen(!open)}>
          <Icon name="settings" />
          Filters
        </button>
        {applied.map(({ key, name }) => (
          <button
            key={key}
            type="button"
            aria-label={`Remove filter: ${name}`}
            onClick={() => change(key, '')}
          >
            {name} <Icon name="close" size={16} />
          </button>
        ))}
      </div>
      {open && (
        <div className="inbox-refinements">
          {KEYS.map((key) => {
            const { label, none, values } = options[key];
            return (
              <label key={key}>
                {label}
                <select value={params.get(key) ?? ''} onChange={(e) => change(key, e.target.value)}>
                  <option value="">{none}</option>
                  {[...values].map(([value, name]) => (
                    <option key={value} value={value}>
                      {name}
                    </option>
                  ))}
                </select>
              </label>
            );
          })}
        </div>
      )}
    </>
  );
}
