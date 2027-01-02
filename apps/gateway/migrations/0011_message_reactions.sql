-- The owner's reactions to agents' messages: owned (application spec,
-- section 3.4; src/reactions.rs). They are his notes on the work, for him to
-- read back. Nothing sends them to the kernel, to services or to an agent.
--
-- message_reactions: one row per change, under the ID of the device's
-- request, and rows are only added. The newest row of a message is its
-- reaction; a row with no level is its removal. A message is named by what
-- the kernel never changes: its session, its turn's ID and the position of
-- its event in the log, which neither a restart, a rotation of the log nor a
-- compaction of the context moves. A turn's ID is random, so a message of
-- another log never has an old one's name.

CREATE TABLE IF NOT EXISTS gateway.message_reactions (
    seq         bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    id          text        NOT NULL UNIQUE CHECK (char_length(id) BETWEEN 1 AND 100),
    session     bigint      NOT NULL CHECK (session >= 0),
    turn        text        NOT NULL,
    -- The event's cursor, as on the client wire.
    at          text        NOT NULL,
    -- 2 very good, 1 good, -1 not liked, -2 very bad; null removes it.
    level       smallint    CHECK (level IN (2, 1, -1, -2)),
    tags        text[]      NOT NULL,
    why         text        CHECK (char_length(why) BETWEEN 1 AND 280),
    -- What the gateway knew of the message, for reading reactions later:
    -- the kernel's clock when it was written, in milliseconds since the
    -- Unix epoch, and the account and the model that wrote it, if known.
    message_at  bigint      NOT NULL,
    account     text,
    model       text,
    reacted_at  timestamptz NOT NULL DEFAULT now(),
    CHECK (level IS NOT NULL OR (why IS NULL AND cardinality(tags) = 0)),
    CHECK (why IS NULL OR level < 0)
);

CREATE INDEX IF NOT EXISTS message_reactions_message
    ON gateway.message_reactions (session, turn, at, seq);

CREATE OR REPLACE FUNCTION gateway.message_reactions_stay() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'gateway.message_reactions is only added to';
END
$$;

CREATE OR REPLACE TRIGGER message_reactions_stay
    BEFORE UPDATE OR DELETE OR TRUNCATE ON gateway.message_reactions
    FOR EACH STATEMENT EXECUTE FUNCTION gateway.message_reactions_stay();

-- chat_models: the model each chat was opened with, noted as its open passes
-- through the gateway. The kernel's events do not say it, and a chat keeps
-- its model for life. A chat opened by another tool, or before this table,
-- has no row.
CREATE TABLE IF NOT EXISTS gateway.chat_models (
    session     bigint      PRIMARY KEY CHECK (session >= 0),
    model       text        NOT NULL
);
