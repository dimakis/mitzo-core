// The four reactions above a message's menu, from today's
// components/MessageReactionPicker.tsx. Tags and a why are a second step,
// once there is a reaction. It is not part of the menu's items: it has a text
// field.

import { useEffect, useRef, useState } from 'react';
import { REACTIONS, TAGS, WHY_MAX, type Level, type Reaction, type Tag } from '../../data/chat/reactions';

export interface ReactionPickerProps {
  current?: Reaction;
  /** Null takes the reaction away. */
  onReact(reaction: Reaction | null): void;
  /** The last change could not be saved, and the one before it is back. */
  failed: boolean;
  /** The chat's reactions could not be read. */
  unavailable: boolean;
  onRetry(): void;
}

/** The tags, and on a negative reaction the why. Saved together. */
function Details({ current, onSave }: { current: Reaction; onSave(r: Reaction): void }) {
  const [tags, setTags] = useState<Tag[]>(current.tags);
  const [why, setWhy] = useState(current.why ?? '');
  const negative = current.level < 0;
  return (
    <div className="message-reaction-details">
      <div className="message-reaction-tags" role="group" aria-label="Optional tags">
        {TAGS.map(([tag, label]) => {
          const on = tags.includes(tag);
          return (
            <button
              key={tag}
              type="button"
              aria-pressed={on}
              className="message-reaction-tag"
              onClick={() => setTags(on ? tags.filter((t) => t !== tag) : [...tags, tag])}
            >
              {label}
            </button>
          );
        })}
      </div>
      {negative && (
        <input
          className="message-reaction-why"
          type="text"
          maxLength={WHY_MAX}
          value={why}
          placeholder="Why? (optional)"
          aria-label="Why (optional, one line)"
          onChange={(e) => setWhy(e.target.value)}
        />
      )}
      <button
        type="button"
        className="message-reaction-save"
        onClick={() => {
          const said = why.trim();
          onSave({ level: current.level, tags, ...(negative && said ? { why: said } : {}) });
        }}
      >
        Save details
      </button>
    </div>
  );
}

export function ReactionPicker({ current, onReact, failed, unavailable, onRetry }: ReactionPickerProps) {
  /** The reaction whose details are open: another one's are its own. */
  const [detailsOf, setDetailsOf] = useState<Level | null>(null);
  const picker = useRef<HTMLDivElement>(null);
  const focusOn = useRef<string | null>(null);
  // What had the focus is gone: it goes on to what took its place.
  useEffect(() => {
    if (focusOn.current) picker.current?.querySelector<HTMLElement>(focusOn.current)?.focus();
    focusOn.current = null;
  }, [detailsOf]);

  if (unavailable) {
    return (
      <div className="message-reaction-picker" role="group" aria-label="Reactions">
        <p className="message-reaction-status" role="alert">
          Reactions unavailable.
        </p>
        <button type="button" className="message-reaction-link" onClick={onRetry}>
          Retry
        </button>
      </div>
    );
  }
  const editing = current !== undefined && detailsOf === current.level;
  return (
    <div ref={picker} className="message-reaction-picker" role="group" aria-label="React to this message">
      <div className="message-reaction-levels">
        {REACTIONS.map(({ level, emoji, label }) => {
          const active = current?.level === level;
          return (
            <button
              key={level}
              type="button"
              aria-pressed={active}
              aria-label={label}
              title={label}
              className="message-reaction-level"
              onClick={() => {
                setDetailsOf(active ? null : level);
                onReact(active ? null : { level, tags: [] });
              }}
            >
              {emoji}
            </button>
          );
        })}
      </div>
      {failed && (
        <p className="message-reaction-status" role="alert">
          Reaction not saved. Try again.
        </p>
      )}
      {current && !editing && (
        <button
          type="button"
          className="message-reaction-link"
          onClick={() => {
            focusOn.current = '.message-reaction-tag';
            setDetailsOf(current.level);
          }}
        >
          {current.tags.length > 0 || current.why ? 'Edit details' : 'Add details'}
        </button>
      )}
      {editing && (
        <Details
          key={current.level}
          current={current}
          onSave={(reaction) => {
            focusOn.current = '.message-reaction-level[aria-pressed="true"]';
            setDetailsOf(null);
            onReact(reaction);
          }}
        />
      )}
    </div>
  );
}
