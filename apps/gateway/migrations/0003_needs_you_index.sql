-- The Needs-you index: derived (application spec, sections 3.3 and 3.5).
--
-- One row: the fold of the kernel's events up to `cursor`, in the form the
-- gateway's `needs_you` module writes (`format` names it). It is a pure
-- function of the kernel's log up to that cursor, so dropping it loses
-- nothing: the gateway rebuilds it from the log. It is not backed up.
--
-- The fold and its cursor are written together, in one statement, so they
-- always agree.

CREATE TABLE IF NOT EXISTS gateway.needs_you_index (
    singleton   boolean     PRIMARY KEY DEFAULT true CHECK (singleton),
    format      integer     NOT NULL,
    cursor      text        NOT NULL,
    fold        text        NOT NULL,
    written_at  timestamptz NOT NULL DEFAULT now()
);
