-- The gateway's channel (application spec, section 3.4; src/channel.rs):
-- what the gateway forwarded of each session, how far into the kernel's log
-- that is, and the owner's changes that were answered.
--
-- sessions: every session there is, as the kernel's log had it at the
-- cursor in session_feed. Only what a delivery needs; no content.
--
-- kind: derived

CREATE TABLE IF NOT EXISTS services.sessions (
    -- The kernel's session and revision are numbers of 64 bits without a
    -- sign, so they are kept as text.
    session       text    PRIMARY KEY,
    -- The two states as the kernel's client wire has them.
    state         text    NOT NULL,
    revision      text    NOT NULL,
    instance      bigint  NOT NULL,
    turn          text,
    turn_state    text,
    steer_pending boolean NOT NULL,
    CHECK ((turn IS NULL) = (turn_state IS NULL))
);

-- session_feed: the cursor, in one row. Without it the gateway sends every
-- session's state, so dropping both tables loses nothing. A migration that
-- adds to what is learned from the feed deletes the row, for the same
-- reason.
--
-- kind: derived

CREATE TABLE IF NOT EXISTS services.session_feed (
    one        boolean     PRIMARY KEY DEFAULT true CHECK (one),
    cursor     text        NOT NULL,
    applied_at timestamptz NOT NULL DEFAULT now()
);

-- owner_changes: each change of the owner's that was answered, written with
-- its effect. The gateway sends a change until it has the answer, so one
-- that arrives again is answered from here and not applied again.
--
-- kind: owned

CREATE TABLE IF NOT EXISTS services.owner_changes (
    -- The ID of the device's request.
    id         text        PRIMARY KEY,
    -- Both as they are on the channel (src/channel/wire.rs).
    change     text        NOT NULL,
    answer     text        NOT NULL,
    applied_at timestamptz NOT NULL DEFAULT now()
);
