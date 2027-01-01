-- The owner's changes to what the services process owns, such as the
-- cancelling of an inbox row: owned (application spec, section 3.4;
-- src/services/changes.rs). Each is under the ID of the device's request, and
-- is sent to services until `answer` is recorded. An answered one is kept for
-- a week, so a device that sends its request again is told the same.

CREATE TABLE IF NOT EXISTS gateway.service_changes (
    id          text        PRIMARY KEY CHECK (char_length(id) BETWEEN 1 AND 128),
    -- The order they were made in, which is the order they are sent in.
    seq         bigint      GENERATED ALWAYS AS IDENTITY UNIQUE,
    -- Both as they are on the channel (apps/services/src/channel/wire.rs).
    change      text        NOT NULL,
    answer      text,
    made_at     timestamptz NOT NULL DEFAULT now(),
    answered_at timestamptz,
    CHECK ((answer IS NULL) = (answered_at IS NULL))
);

CREATE INDEX IF NOT EXISTS service_changes_pending
    ON gateway.service_changes (seq) WHERE answer IS NULL;
