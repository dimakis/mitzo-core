-- Which session works in a copy of which repository: owned (application spec,
-- section 9, slice 25; src/services/copies.rs). No event of the kernel's names
-- a session's working copy, so each is written down before the open that names
-- it is sent, and its session is added once the log has said which it is.

CREATE TABLE IF NOT EXISTS gateway.session_copies (
    -- The ID of the device's `session.open`.
    command    text        NOT NULL CHECK (char_length(command) BETWEEN 1 AND 128),
    -- The repository's name in the gateway's configuration.
    repository text        NOT NULL CHECK (char_length(repository) BETWEEN 1 AND 64),
    -- NULL until the session is known. It stays so if the kernel refused the
    -- open.
    session    text        CHECK (char_length(session) BETWEEN 1 AND 20),
    made_at    timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (command, repository)
);
