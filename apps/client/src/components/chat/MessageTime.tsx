// When a message was written: the short date beside it, and the exact one as
// its title and at the top of its menu.

export const fullDate = (at: number) =>
  new Date(at).toLocaleString(undefined, {
    weekday: 'long',
    day: 'numeric',
    month: 'long',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    timeZoneName: 'short',
  });

/** The short date is always shown; the exact one is its title. */
export function MessageTime({ at, user }: { at: number; user?: boolean }) {
  if (!at) return null;
  const date = new Date(at);
  return (
    <time
      className={`msg-timestamp${user ? ' msg-timestamp--user' : ''}`}
      dateTime={date.toISOString()}
      title={fullDate(at)}
    >
      {date.toLocaleString(undefined, {
        day: 'numeric',
        month: 'short',
        year: 'numeric',
        hour: '2-digit',
        minute: '2-digit',
      })}
    </time>
  );
}
