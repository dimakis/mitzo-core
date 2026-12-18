-- Which finished Needs-you items the owner has dismissed: owned
-- (application spec, sections 3.5 and 4.2: "The only thing stored for it is
-- which finished items the owner has dismissed").
--
-- One row per item, by its stable ID. `seq` orders them, and is this
-- source's cursor in the list a device reads. Only an item that offers "Not
-- needed" can be dismissed; the gateway checks that before it writes.

CREATE TABLE IF NOT EXISTS gateway.needs_you_dismissed (
    seq           bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    item          text        NOT NULL UNIQUE CHECK (char_length(item) BETWEEN 1 AND 400),
    dismissed_at  timestamptz NOT NULL DEFAULT now()
);
