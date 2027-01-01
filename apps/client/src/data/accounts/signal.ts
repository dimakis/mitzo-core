// "There may be a new account": said by the device's event stream when
// another device added a key, or may have (the gateway's `accounts` event),
// and whenever the stream connects, since an event sent while it was not
// connected is not sent again. The kernel's log says nothing of an account.

const listeners = new Set<() => void>();

/** Tells every listener to read again. */
export function accountsMayHaveChanged(): void {
  for (const l of [...listeners]) l();
}

/** Calls `listener` each time, until the function it returns is called. */
export function onAccountsChange(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
