-- The owner's agent profiles: owned (application spec, section 3.5;
-- src/profiles.rs). A profile is what an agent is told, and what a new chat
-- with it starts with.
--
-- agent_profiles: one row per profile. `retired_at` is set while it is not
-- offered for a new chat. A profile is never removed: chats and workflows
-- name its revisions.
--
-- agent_profile_revisions: one row per save, numbered from 1. Rows are only
-- added, so what a chat was opened with can always be read. `request` is the
-- ID of the device's save, and `device` the owner's name for that device.

CREATE TABLE IF NOT EXISTS gateway.agent_profiles (
    id          text        PRIMARY KEY CHECK (char_length(id) BETWEEN 1 AND 128),
    created_at  timestamptz NOT NULL DEFAULT now(),
    retired_at  timestamptz
);

CREATE TABLE IF NOT EXISTS gateway.agent_profile_revisions (
    profile     text        NOT NULL REFERENCES gateway.agent_profiles (id),
    revision    bigint      NOT NULL CHECK (revision >= 1),
    -- The definition with its chat settings, as JSON.
    definition  text        NOT NULL,
    -- It came from an exported text, and was not written here.
    imported    boolean     NOT NULL,
    request     text        NOT NULL UNIQUE CHECK (char_length(request) BETWEEN 1 AND 64),
    device      text        NOT NULL CHECK (char_length(device) BETWEEN 1 AND 80),
    saved_at    timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (profile, revision)
);

CREATE OR REPLACE FUNCTION gateway.agent_profile_revisions_stay() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'gateway.agent_profile_revisions is only added to';
END
$$;

CREATE OR REPLACE TRIGGER agent_profile_revisions_stay
    BEFORE UPDATE OR DELETE OR TRUNCATE ON gateway.agent_profile_revisions
    FOR EACH STATEMENT EXECUTE FUNCTION gateway.agent_profile_revisions_stay();
