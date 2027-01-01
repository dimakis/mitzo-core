// Copying text, as today's frontend/src/lib/clipboard.ts does it: the async
// Clipboard API first, then the selection-based way for web views without it.
// The fallback runs synchronously inside the same tap when there is no API.

export async function copyToClipboard(text: string): Promise<boolean> {
  if (!navigator.clipboard?.writeText) return copyWithSelection(text);
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    // Refused (no permission, or no focus): the other way may still work, and
    // the button says so when it does not.
    return copyWithSelection(text);
  }
}

function copyWithSelection(text: string): boolean {
  if (typeof document.execCommand !== 'function') return false;
  const previous = document.activeElement;
  const area = document.createElement('textarea');
  area.value = text;
  area.readOnly = true;
  area.setAttribute('aria-hidden', 'true');
  area.style.position = 'fixed';
  area.style.opacity = '0';
  area.style.pointerEvents = 'none';
  document.body.append(area);
  try {
    area.focus({ preventScroll: true });
    area.select();
    area.setSelectionRange(0, text.length);
    // execCommand can report success while copying some other selection: trust
    // it only when this exact text is the focused, fully selected content.
    if (
      document.activeElement !== area ||
      area.selectionStart !== 0 ||
      area.selectionEnd !== text.length
    ) {
      return false;
    }
    return document.execCommand('copy');
  } catch {
    return false;
  } finally {
    area.remove();
    if (previous instanceof HTMLElement) previous.focus({ preventScroll: true });
  }
}
