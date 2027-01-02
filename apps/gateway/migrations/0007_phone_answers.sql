-- The digests of a device's two notification secrets (docs/app.md, section
-- 4.3, "Answering from a notification"). The phone makes the secrets and
-- keeps them; only their SHA-256 comes here, with its push registration. One
-- secret reads an approval that is waiting, the other approves it once or
-- rejects it. Both go with the row, and so with the device's login. A phone
-- that has not registered any has neither.

ALTER TABLE gateway.push_devices ADD COLUMN IF NOT EXISTS reads_sha256 bytea;
ALTER TABLE gateway.push_devices ADD COLUMN IF NOT EXISTS answers_sha256 bytea;

-- Applied again at every start: the constraint is replaced by itself.
ALTER TABLE gateway.push_devices DROP CONSTRAINT IF EXISTS push_devices_secrets;
ALTER TABLE gateway.push_devices ADD CONSTRAINT push_devices_secrets CHECK (
    (reads_sha256 IS NULL AND answers_sha256 IS NULL)
    OR (reads_sha256 IS NOT NULL AND answers_sha256 IS NOT NULL
        AND octet_length(reads_sha256) = 32 AND octet_length(answers_sha256) = 32
        AND reads_sha256 <> answers_sha256)
);

CREATE UNIQUE INDEX IF NOT EXISTS push_devices_reads
    ON gateway.push_devices (reads_sha256);
CREATE UNIQUE INDEX IF NOT EXISTS push_devices_answers
    ON gateway.push_devices (answers_sha256);
