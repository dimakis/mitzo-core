-- The owner's messages waiting to be sent, and the holds his stops place on
-- sessions (application spec, sections 3.4 and 3.5: both owned, in the
-- gateway's store). Applied after 0001, in the same transaction.
--
-- owner_messages: one row per message, under the ID the device gave it, so
-- a device that sends the same message again changes nothing. `body` is the
-- gateway's record of the message (its text, its state and its latest
-- command); `finished` rows (sent, or taken back) are kept for a week so a
-- late resend is answered and not sent twice.
--
-- session_holds: one row per held session, the stop that placed the hold and
-- what each of its commands was answered. A hold that could not be written
-- here is kept in the gateway's local file until it can.

CREATE TABLE IF NOT EXISTS gateway.owner_messages (
    id          text        PRIMARY KEY CHECK (char_length(id) BETWEEN 1 AND 100),
    session     bigint      NOT NULL CHECK (session >= 0),
    seq         bigint      NOT NULL,
    finished    boolean     NOT NULL,
    body        text        NOT NULL,
    updated_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS owner_messages_waiting
    ON gateway.owner_messages (seq) WHERE NOT finished;

-- stops: every stop's record by its request ID, kept after its hold lifts
-- or is replaced, so a device resending a stop is answered from the record
-- and places no hold again. Pruned a week after its last change, unless its
-- hold is still in force.
CREATE TABLE IF NOT EXISTS gateway.stops (
    id          text        PRIMARY KEY CHECK (char_length(id) BETWEEN 1 AND 128),
    session     bigint      NOT NULL CHECK (session >= 0),
    body        text        NOT NULL,
    updated_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS gateway.session_holds (
    session     bigint      PRIMARY KEY CHECK (session >= 0),
    stop        text        NOT NULL CHECK (char_length(stop) BETWEEN 1 AND 128),
    body        text        NOT NULL,
    placed_at   timestamptz NOT NULL DEFAULT now()
);
