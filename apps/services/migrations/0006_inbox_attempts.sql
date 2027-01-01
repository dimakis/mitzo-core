-- The attempts to deliver the session inbox's rows (application spec,
-- section 5.1; src/inbox/attempts.rs).
--
-- inbox_attempts: one row for each command that was made for a row of the
-- inbox, stored before it can leave. With the row's text it is the whole
-- command, so a repeat is the same command exactly. The kernel sees it under
-- an ID made from row_id and number. None is ever deleted: the numbers must
-- not repeat.
--
-- kind: owned

CREATE TABLE IF NOT EXISTS services.inbox_attempts (
    row_id      text        NOT NULL REFERENCES services.inbox_rows (id),
    number      bigint      NOT NULL CHECK (number > 0),
    -- Who sends it, and the generation of the kernel's store it is for. The
    -- kernel knows a repeat only from the same caller, and only in the same
    -- generation.
    caller      text        NOT NULL,
    generation  text        NOT NULL,
    -- What it names, which makes it refused once it has passed: the session's
    -- revision for a turn, or the turn and the instance for a steer. Numbers
    -- of 64 bits without a sign are kept as text.
    kind        text        NOT NULL CHECK (kind IN ('turn', 'steer')),
    revision    text,
    turn        text,
    instance    bigint,
    state       text        NOT NULL CHECK (state IN
                    ('stored', 'handed_over', 'admitted', 'refused', 'withdrawn')),
    refusal     text,
    stored_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (row_id, number),
    CHECK ((refusal IS NOT NULL) = (state = 'refused')),
    CHECK ((revision IS NOT NULL) = (kind = 'turn')),
    CHECK ((turn IS NOT NULL) = (kind = 'steer')),
    CHECK ((instance IS NOT NULL) = (kind = 'steer'))
);

-- A row has one attempt at a time that is stored or has no answer.
CREATE UNIQUE INDEX IF NOT EXISTS inbox_attempts_live
    ON services.inbox_attempts (row_id)
    WHERE state IN ('stored', 'handed_over');

-- withdrawn: the row was cancelled, or its group removed, after it may have
-- been delivered. If it turns out that it was not, it never will be.
ALTER TABLE services.inbox_rows
    ADD COLUMN IF NOT EXISTS withdrawn boolean NOT NULL DEFAULT false;

-- What a delivery to a session looks for.
CREATE INDEX IF NOT EXISTS inbox_rows_by_session
    ON services.inbox_rows (session, seq)
    WHERE state IN ('pending', 'unanswered');

-- The row that became a steer, when the log says what became of the steer.
CREATE INDEX IF NOT EXISTS inbox_rows_by_steer
    ON services.inbox_rows (input)
    WHERE input_kind = 'steer';
