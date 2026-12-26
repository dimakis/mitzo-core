-- The services process's first table (application spec, section 3.5).
--
-- Each named service's place on the gateway's forwarded state feed: the
-- last cursor it applied, written together with what it learned from it.
-- This is **derived**: a pure function of the forwarded events up to that
-- cursor, so dropping it loses nothing. A named service starts from `start`
-- and rebuilds its view; the cursor itself is only where to resume, so it
-- does not need rebuilding. It is not backed up.
--
-- kind: derived

CREATE TABLE IF NOT EXISTS services.feed_cursors (
    service    text        PRIMARY KEY CHECK (char_length(service) BETWEEN 1 AND 63),
    cursor     text        NOT NULL,
    applied_at timestamptz NOT NULL DEFAULT now()
);
