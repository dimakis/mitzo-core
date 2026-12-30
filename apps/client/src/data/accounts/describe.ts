// Words for usage: the kernel counts model requests, for each chat and for
// the day.

import type { DayUsage } from './store';

export const requests = (n: number) => `${n.toLocaleString()} model request${n === 1 ? '' : 's'}`;

/** The day's cap in one sentence. */
export const capText = (day: DayUsage) =>
  day.cap === undefined ? 'No daily cap.' : `Daily cap: ${requests(day.cap)}.`;

/** Whether the kernel refuses the day's next request for its cap (note row B1). */
export const capReached = (day: DayUsage) => day.cap !== undefined && day.count >= day.cap;
