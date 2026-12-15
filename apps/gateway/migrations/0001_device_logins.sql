-- The gateway's one table: the owner's devices and their logins.
--
-- This is all the gateway stores (application spec, section 3.5: "Devices
-- and their logins", owned). Sessions, turns, operations, approvals and
-- content live only in the kernel's log.
--
-- A row is one device's login. The token is never stored: only its SHA-256.
-- An expired row refuses its device and changes nothing else. The schema
-- `gateway` and the role that owns it are made once by `provision.sql`.

CREATE TABLE IF NOT EXISTS gateway.device_logins (
    id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    device        text        NOT NULL CHECK (char_length(device) BETWEEN 1 AND 80),
    token_sha256  bytea       NOT NULL UNIQUE CHECK (octet_length(token_sha256) = 32),
    signed_in_at  timestamptz NOT NULL DEFAULT now(),
    expires_at    timestamptz NOT NULL,
    CHECK (expires_at > signed_in_at)
);
