-- Every try to add an API key from a signed-in device: owned
-- (docs/harnesses.md, section 5.8, "Every try is recorded, without the
-- value"). The key itself, a part of it, its length or a digest of it is
-- never here.
--
-- A row is written before the key is sent to the kernel, with the answer
-- `asked`, and gets its answer after. One that stays `asked` lost it (the
-- gateway stopped meanwhile), so the key may have been saved. `label` and
-- `kind` are absent when what was typed there is not one: it could be the
-- key. `login_id` is not a reference: the record outlives the login.
--
-- account_key_seen: which of them the owner has been told of on a device.

CREATE TABLE IF NOT EXISTS gateway.account_key_tries (
    id        bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    tried_at  timestamptz NOT NULL DEFAULT now(),
    login_id  bigint      NOT NULL,
    device    text        NOT NULL CHECK (char_length(device) BETWEEN 1 AND 80),
    label     text        CHECK (char_length(label) BETWEEN 1 AND 64),
    kind      text        CHECK (char_length(kind) BETWEEN 1 AND 64),
    answer    text        NOT NULL CHECK (char_length(answer) BETWEEN 1 AND 64)
);

CREATE TABLE IF NOT EXISTS gateway.account_key_seen (
    login_id  bigint NOT NULL REFERENCES gateway.device_logins (id) ON DELETE CASCADE,
    try_id    bigint NOT NULL REFERENCES gateway.account_key_tries (id) ON DELETE CASCADE,
    PRIMARY KEY (login_id, try_id)
);
