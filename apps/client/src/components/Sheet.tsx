// A sheet from the bottom of the screen, over the page. The browser keeps the
// focus in it, closes it on Escape and gives the focus back.

import { useEffect, useId, useRef, type ReactNode } from 'react';
import { Icon } from './chat/Icon';
import '../styles/sheet.css';

export function Sheet({
  title,
  summary,
  onClose,
  children,
}: {
  title: string;
  summary?: string;
  onClose: () => void;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const id = useId();
  useEffect(() => {
    const dialog = ref.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);
  return (
    <dialog
      ref={ref}
      className="sheet"
      aria-labelledby={id}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      // The panel fills the dialog, so a tap on the dialog itself is beside it.
      onClick={(e) => e.target === e.currentTarget && onClose()}
    >
      <div className="sheet-panel">
        <div className="sheet-heading">
          <h2 id={id}>{title}</h2>
          <button type="button" aria-label={`Close ${title}`} onClick={onClose}>
            <Icon name="close" />
          </button>
        </div>
        {summary && <p className="sheet-summary">{summary}</p>}
        {children}
        <div className="sheet-footer">
          <button type="button" onClick={onClose}>
            Done
          </button>
        </div>
      </div>
    </dialog>
  );
}
