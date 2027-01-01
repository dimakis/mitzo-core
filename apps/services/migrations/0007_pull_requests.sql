-- The pull-request watch (application spec, section 9, slice 25;
-- src/pull_requests/watch.rs).
--
-- pr_repositories: each repository that is watched, when its pull requests
-- were last read, and why they cannot be read now, if so. A row that was
-- never read says so: it does not say that there are no pull requests.
--
-- kind: cache

CREATE TABLE IF NOT EXISTS services.pr_repositories (
    repository   text        PRIMARY KEY,
    checked_at   timestamptz,
    -- The last failure, since when there is one, and when GitHub is asked
    -- again. All or none.
    failure_code text,
    failure      text,
    failed_since timestamptz,
    retry_at     timestamptz,
    CHECK ((failure_code IS NULL) = (failure IS NULL)
        AND (failure_code IS NULL) = (failed_since IS NULL)
        AND (failure_code IS NULL) = (retry_at IS NULL))
);

-- pull_requests: the last reading of each pull request of those
-- repositories that is open, or whose end its session was not told yet.
--
-- kind: cache

CREATE TABLE IF NOT EXISTS services.pull_requests (
    repository text        NOT NULL,
    number     bigint      NOT NULL,
    -- As JSON (src/pull_requests/reading.rs), and when it was read.
    reading    text,
    read_at    timestamptz,
    -- Why it could not be read after that.
    failure    text,
    PRIMARY KEY (repository, number),
    CHECK ((reading IS NULL) = (read_at IS NULL)),
    CHECK (reading IS NOT NULL OR failure IS NOT NULL)
);

-- pull_request_owners: which session each pull request is, what that session
-- was told of it, and the wake that waits. A row goes once the end of the
-- pull request was told, or when its repository is no longer watched.
--
-- kind: owned

CREATE TABLE IF NOT EXISTS services.pull_request_owners (
    repository text        NOT NULL,
    number     bigint      NOT NULL,
    -- The kernel's session is a number of 64 bits without a sign, so it is
    -- kept as text.
    session    text,
    -- The keys of what was told (src/pull_requests/news.rs), and the wake
    -- (src/pull_requests/store.rs), both as JSON.
    told       text        NOT NULL,
    wake       text,
    changed_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (repository, number)
);
