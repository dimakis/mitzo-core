// The route a tapped notification may open: a path on this page's own
// origin (scheme, host and port), never another site. A notification's
// `path` comes from the gateway, but a notification is still input.

/** The URL to open for `path` on `origin`, or null if it is not a route of it. */
export function clientRoute(path: unknown, origin: string): string | null {
  if (typeof path !== 'string' || !path.startsWith('/') || path.startsWith('//')) return null;
  if (path.includes('\\')) return null;
  const lower = path.toLowerCase();
  if (lower.startsWith('/%2f') || lower.startsWith('/%5c')) return null;
  let url: URL;
  try {
    url = new URL(path, origin);
  } catch {
    return null;
  }
  return url.origin === new URL(origin).origin ? url.pathname + url.search + url.hash : null;
}
