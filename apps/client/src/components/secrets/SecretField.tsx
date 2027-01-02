// The field a key, a token or a password is typed in: one for every form that
// takes one (docs/harnesses.md section 5.8).
//
// What is typed is never in React's state. It is in the field until the form
// takes it to send it, and then in one request (`data/secrets/send.ts`). The
// field is cleared as it is taken, when the screen goes away and when the app
// goes to the background.

import { useCallback, useEffect, useRef, useState } from 'react';
import '../../styles/secret-field.css';

export interface SecretFieldState {
  /** Whether there is anything in it. */
  filled: boolean;
  /** What is in it, which is cleared. */
  take(): string;
  clear(): void;
  attach(el: HTMLInputElement | null): void;
  typed(filled: boolean): void;
}

/** Clears the field when the page is hidden, left or brought back. */
function useClearedWhenHidden(clear: () => void) {
  useEffect(() => {
    const hidden = () => {
      if (document.visibilityState === 'hidden') clear();
    };
    document.addEventListener('visibilitychange', hidden);
    document.addEventListener('freeze', clear);
    window.addEventListener('pagehide', clear);
    // A page the browser kept comes back as it was left.
    window.addEventListener('pageshow', clear);
    return () => {
      document.removeEventListener('visibilitychange', hidden);
      document.removeEventListener('freeze', clear);
      window.removeEventListener('pagehide', clear);
      window.removeEventListener('pageshow', clear);
    };
  }, [clear]);
}

/** The state of one `SecretField`. */
export function useSecretField(): SecretFieldState {
  const [filled, setFilled] = useState(false);
  const field = useRef<HTMLInputElement | null>(null);
  const clear = useCallback(() => {
    if (field.current) field.current.value = '';
    setFilled(false);
  }, []);
  useClearedWhenHidden(clear);
  // Leaving the screen: the field is cleared before it goes, since the
  // browser may keep a removed one for a while.
  const attach = useCallback((el: HTMLInputElement | null) => {
    if (el === null && field.current) field.current.value = '';
    field.current = el;
  }, []);
  const take = () => {
    const value = field.current?.value.trim() ?? '';
    clear();
    return value;
  };
  return { filled, take, clear, attach, typed: setFilled };
}

export function SecretField({
  label,
  placeholder,
  field,
  disabled,
  className,
}: {
  label: string;
  placeholder: string;
  field: SecretFieldState;
  disabled: boolean;
  className?: string;
}) {
  return (
    <>
      <label className={className}>
        {label}
        <input
          ref={field.attach}
          type="password"
          autoComplete="off"
          autoCapitalize="none"
          autoCorrect="off"
          spellCheck={false}
          data-1p-ignore="true"
          data-lpignore="true"
          data-bwignore="true"
          placeholder={placeholder}
          disabled={disabled}
          onInput={(e) => field.typed(e.currentTarget.value.trim() !== '')}
        />
      </label>
      <p className="secret-field-note">
        It goes straight to the Mac and is never shown again. Leaving Mitzo clears this field.
      </p>
    </>
  );
}
