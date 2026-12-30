-- What the tool provider keeps (application spec, section 9, slice 15).
--
-- tool_operations: one row for each operation the kernel has not yet
-- acknowledged the answer of, written in the same transaction as the
-- operation's effect (src/operations.rs). The primary key is what makes an
-- operation happen once: its effect and the record that it never happened
-- need the same row. A row with no session says that the operation never
-- arrived and never may; it is kept.
--
-- kind: owned

CREATE TABLE IF NOT EXISTS services.tool_operations (
    op          text        PRIMARY KEY,
    -- The call: the kernel's session and deadline are numbers of 64 bits
    -- without a sign, so they are kept as text.
    session     text,
    tool        text,
    deadline    text,
    -- The answer. A failure was never applied.
    ok          boolean     NOT NULL,
    content     text        NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((session IS NULL) = (tool IS NULL) AND (session IS NULL) = (deadline IS NULL)),
    CHECK (session IS NOT NULL OR NOT ok)
);

-- kernel_store: which kernel data directory the two other tables here are
-- about, as the SHA-256 digest of the first provider credential the kernel
-- took. That directory made the credential, so another one never takes it.
-- One row at most.
--
-- kind: owned

CREATE TABLE IF NOT EXISTS services.kernel_store (
    only_row          boolean     PRIMARY KEY DEFAULT true CHECK (only_row),
    credential_digest text        NOT NULL,
    recorded_at       timestamptz NOT NULL DEFAULT now()
);

-- handovers: what each session last saved to go on from (section 4.6).
--
-- kind: owned

CREATE TABLE IF NOT EXISTS services.handovers (
    session    text        PRIMARY KEY,
    revision   bigint      NOT NULL,
    text       text        NOT NULL,
    written_at timestamptz NOT NULL DEFAULT now()
);
