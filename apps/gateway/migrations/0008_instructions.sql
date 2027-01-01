-- What chats were told when they were opened: owned (application spec,
-- section 3.7, slice 17; src/instructions.rs).
--
-- The kernel records the digest of what a session is told, and holds no
-- text. This is the text each digest stands for, and what each of its parts
-- is from, in order: [{"kind": "knowledge", "revision": "..."}, ...]. It is
-- the only record of that, so rows are added and never changed or removed: a
-- chat can be opened again only with its text. The two texts that are part
-- of the build (none, and the working-copy line alone) have no row.

CREATE TABLE IF NOT EXISTS gateway.instructions (
    digest  text        PRIMARY KEY CHECK (digest ~ '^sha256:[0-9a-f]{64}$'),
    text    text        NOT NULL,
    parts   text        NOT NULL,
    made_at timestamptz NOT NULL DEFAULT now()
);

CREATE OR REPLACE FUNCTION gateway.instructions_stay() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'gateway.instructions is only added to';
END
$$;

CREATE OR REPLACE TRIGGER instructions_stay
    BEFORE UPDATE OR DELETE OR TRUNCATE ON gateway.instructions
    FOR EACH STATEMENT EXECUTE FUNCTION gateway.instructions_stay();
