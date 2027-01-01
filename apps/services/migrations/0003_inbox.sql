-- The session inbox (application spec, section 5.1; src/inbox.rs): every
-- input to an existing session that is not the owner's, until it is
-- delivered and after.
--
-- Every write takes one lock first (src/inbox/tables.rs), so each sees all
-- of those before it. The rules rest on that and not on the constraints
-- here, which only stop a row that no rule makes.
--
-- inbox_groups: the groups each creator hands rows over in, and the
-- generation each is at. A group is never deleted: the generation is what
-- refuses a hand-over that comes after the group was removed.
--
-- kind: owned

CREATE TABLE IF NOT EXISTS services.inbox_groups (
    creator    text        NOT NULL,
    name       text        NOT NULL,
    generation bigint      NOT NULL CHECK (generation > 0),
    made_at    timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (creator, name)
);

-- inbox_rows: one row for each hand-over that was accepted. It stays after
-- it is delivered, so the same hand-over made again finds it.
--
-- kind: owned

CREATE TABLE IF NOT EXISTS services.inbox_rows (
    -- 128 random bits: the command IDs made from it must not repeat, also
    -- not after this table was lost and the kernel's log was not.
    id                text        PRIMARY KEY,
    -- The order of the rows.
    seq               bigint      GENERATED ALWAYS AS IDENTITY UNIQUE,
    creator           text        NOT NULL,
    key               text        NOT NULL,
    group_name        text        NOT NULL,
    generation        bigint      NOT NULL,
    -- The kernel's session is a number of 64 bits without a sign, so it is
    -- kept as text.
    session           text        NOT NULL,
    text              text        NOT NULL,
    -- The tool operation the text comes from, for a row from an agent.
    operation         text,
    may_steer         boolean     NOT NULL,
    -- Milliseconds since the Unix epoch.
    not_before        bigint,
    undelivered_limit bigint,
    state             text        NOT NULL CHECK (state IN
                          ('pending', 'unanswered', 'delivered', 'refused', 'cancelled')),
    -- The kernel's reason.
    refusal           text,
    -- What the row became in its session, and its ID once that is known.
    input_kind        text        CHECK (input_kind IN ('turn', 'steer')),
    input             text,
    -- What was answered of this row when its group was removed.
    removal_answer    text        CHECK (removal_answer IN ('prevented', 'delivered', 'unknown')),
    accepted_at       timestamptz NOT NULL DEFAULT now(),
    UNIQUE (creator, key),
    FOREIGN KEY (creator, group_name) REFERENCES services.inbox_groups (creator, name),
    CHECK ((refusal IS NOT NULL) = (state = 'refused')),
    CHECK ((input_kind IS NOT NULL) = (state = 'delivered')),
    CHECK (input IS NULL OR input_kind IS NOT NULL)
);

CREATE INDEX IF NOT EXISTS inbox_rows_by_group
    ON services.inbox_rows (creator, group_name, seq);

-- What a limit counts. Rows are kept after they end, so most of a group's
-- rows are not in it.
CREATE INDEX IF NOT EXISTS inbox_rows_undelivered
    ON services.inbox_rows (creator, group_name, seq)
    WHERE state IN ('pending', 'unanswered');

-- inbox_cancels: each key that was cancelled, whether or not it has a row,
-- and what was answered.
--
-- kind: owned

CREATE TABLE IF NOT EXISTS services.inbox_cancels (
    creator      text        NOT NULL,
    key          text        NOT NULL,
    answer       text        NOT NULL CHECK (answer IN ('prevented', 'delivered', 'unknown')),
    cancelled_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (creator, key)
);
