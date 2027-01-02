# mitzo-services

The application's services process (MVP 2 slice P1; `docs/app.md` sections
3.1, 3.4 and 3.5, the rest of section 9's slice 1). The application's server
is two processes so that code handling an agent's input holds none of the
owner's credentials: the gateway holds the owner's kernel credential and his
GitHub login; this process holds neither. Its configuration has no field
for either, and it keeps none of the environment or the open files it is
started with beyond a short list (see "Running"). It is an application
crate: nothing under `crates/` may depend on it.

## What it does

- **Its own store.** One PostgreSQL schema, `services`, owned by its own
  role `mitzo_services`, which has no right at all on the gateway's schema.
  The gateway's role reads this schema and cannot write it. The split of the
  two stores is enforced by the database, and tests that run against
  PostgreSQL in CI check each role's rights. Migrations are versioned and
  only go forward; the process refuses to start against a store whose
  recorded versions it does not know. Every connection is checked: a role
  that is not `mitzo_services`, or that has gained an administrator's right
  or a membership in another role, is refused.
- **It hosts named services**: the tool providers, the pull-request watch
  and the flow runner (decision F1). All but the tool providers follow the
  gateway's channel — the feed of content-free session state
  (`apps/gateway/src/service_feed.rs`) — reading and subscribing as
  `service:<name>` from their own stored cursors. Each has
  its own connection, so one starting or stopping does not touch another,
  and a bounded queue, so a slow one is dropped and catches up by its cursor
  instead of filling the process's memory.
- **It reports health and takes local control** on one loopback listener:
  `GET /health`, `POST /services/<name>/start`, `POST /services/<name>/stop`.
  This is the process's own control surface for its operator, not for either
  of the application's two authenticated callers: the gateway has its
  channel, and the orchestrator's interface is not built yet. It refuses a
  request that names no loopback host or carries an `Origin`, so a web page
  open on this machine cannot use it; a program running on this machine can.
  Health answers 503 while the store does not answer.
- **It runs Mitzo's own tools** (slice 15), if its configuration has a
  `provider`: it connects to the kernel as `provider:mitzo` and answers the
  calls it is sent (`src/provider.rs`). A call's effect and its answer are
  one transaction, keyed by the operation's ID (`src/operations.rs`), so a
  process killed at any moment has done both or neither, and a call made
  again has one effect. While this process, the provider or the store is
  down, the kernel denies a call as `provider_unavailable` and the turn goes
  on.
- **It reads the owner's published knowledge** (slice 17,
  `src/knowledge.rs`; `docs/app.md` section 3.7), if its configuration has
  `knowledge`. Agents read it with `knowledge_read`: a list of the documents,
  those that contain a text, or one document, always from the latest
  publication, whose source revision every answer names. It also makes the
  text a new chat is to start with from the documents `knowledge.start_with`
  names, and keeps it for the gateway to read; the gateway does not read it
  yet. See "The owner's knowledge" below.
- **It reads public web pages for agents** (slice P3, `src/web.rs`), if its
  configuration has `provider.web`. Agents read one with `web_read`, which
  asks nobody in any mode. It is a provider of its own, `provider:web`, so a
  slow page holds up no other tool, and it needs no store. See "The web"
  below.
- **It searches the web for agents** (slice P3, `src/web/search.rs`), as the
  same provider: `web_search` asks nobody either. Searches go to Brave Search,
  or to Tavily if the owner chooses it, with the owner's own key there. See
  "Searching the web" below.
- **It runs `gws` on the owner's Google Workspace for agents** (slice P3,
  `src/gws.rs`), if its configuration has `provider.gws`: to read and to
  write, in Drive, Docs, Sheets, Slides, Calendar and Gmail. The owner is
  asked before each command. It is a provider of its own too,
  `provider:gws`. See "Google Workspace" below.
- **It keeps the session inbox** (slice 18, `src/inbox.rs`; `docs/app.md`
  section 5.1): the one queue of input for existing sessions that did not
  come from the owner. A creator hands a row over under a key of its own and
  in a group, and can read it, list what is undelivered, cancel the key and
  remove the group. A row for a session that is closed, or that is not
  known, is refused; the second is not final, because a session that was just
  opened may not have been forwarded yet. What may be sent for a row, and
  when, is decided and recorded (`src/inbox/attempts.rs`), and a row that
  waits for a session is refused once the session closes. What sends them
  (`src/inbox/deliver.rs`) looks at a session when something happened to it
  or a row's time has come, and repeats no refusal on a timer. It sends one command at a time, and only while the
  gateway's channel lets it. **Nothing starts it yet**: the connections it
  sends over are not made, and nothing hands a row over.
- **It can watch pull requests on GitHub** (slice 25,
  `src/pull_requests.rs`; `docs/app.md` sections 5.1 to 5.3). The reader gets a
  repository's open ones with a conditional read, and what each is like,
  several in one query. It can send only a `GET` or a query, and it refuses a
  credential that GitHub says can write. What could not be read whole is an
  error and never an empty answer. The watch keeps the last reading of each,
  with its time, and makes one wake for each change, for the session that
  pushed the branch. See "The pull-request watch" below.
  **Nothing starts it yet**: the gateway does not say which working copies the
  sessions have, the kernel's events do not show pushes, the configuration has
  no field for the credential, and nothing delivers a wake.
- **It takes from the gateway what only the gateway knows** (slice 18,
  `src/channel.rs`; `docs/app.md` section 3.4), over one local socket on
  which it accepts no other caller: the owner's holds, his changes to what
  this process owns (each applied once and answered the same way again), and
  every session's state without content, from the kernel's log. The gateway
  passes on everything it holds each time the channel comes up. Until that
  is complete, and while the channel is down, nothing may be handed to a
  session, so a stop made while this process was down is in force first.
  Health shows the channel's state under `gateway`.
- **It holds the table of those tools** (`src/tools.rs`; `docs/app.md`
  section 3.11): each tool's name, class, description, arguments, result
  limit, and whether it is to be loaded up front. Nothing passes that last
  mark on to the harness yet, so all are. A test over the whole table
  runs in CI and prints its size. `handover_write` and `handover_read` keep
  what a session wants to know again once its context is gone, and
  `knowledge_read` reads what the owner has published.
- **Its tools read and change work items** (slice 16, `src/work.rs`):
  `work_search`, `work_read`, `work_update` and `document_read`. They ask the
  work-item service over HTTP on loopback (`src/work_service.rs`) and never
  open its store. A change names the revision it expects, so one made by
  today's app in between is never overwritten: the agent is told `conflict`.
  A change is recorded as begun before it is asked for. If its answer is
  lost, the same request is sent again until the service says what became of
  it, and until then nobody is told that it was not made. Any session can
  read and change any item; whether a change needs the owner's approval
  follows the session's mode.

**After the kernel's log is rotated** past the cursor a named service needs,
the service asks the gateway's feed for the current state of each session it
is served, and reads on from the cursor those are as of (`docs/app.md`,
section 3.4). The same goes for a service that has no cursor yet, if the log
has already been rotated when it first starts.

Nothing here sends a command to the kernel, in any name: that begins when
the inbox delivers (slice 18). Stopping this process, or any named service
in it, stops no turn.

## What it keeps

Its PostgreSQL tables (`migrations/`):

- `services.feed_cursors` (`0001_feed_cursors.sql`), **derived**: each named
  service's place on the gateway's forwarded state feed, written with what
  it learned from the events up to that cursor. A pure function of the
  forwarded events, so dropping it loses nothing while the log still holds
  its beginning.
- `services.tool_operations` (`0002_tool_operations.sql`), **owned**: the
  answer of each tool call that the kernel does not have yet, and each call
  that is known never to have arrived. A call that acts outside this store
  has its row before it is made, with the request and no answer
  (`0005_tool_calls_outside.sql`).
- `services.handovers` (the same file), **owned**: what each session last
  saved with `handover_write`.
- `services.kernel_store` (the same file), **owned**: which kernel data
  directory the last two are about, as the digest of the provider credential
  they were first used with.
- `services.inbox_groups`, `services.inbox_rows` and `services.inbox_cancels`
  (`0003_inbox.sql`), **owned**: the session inbox. Rows stay after they are
  delivered, and cancelled keys stay: they are what makes a repeated
  hand-over or cancel give the same answer. Nothing prunes them yet.
- `services.inbox_attempts` (`0006_inbox_attempts.sql`), **owned**: each
  command that was made for a row, stored before it can leave. They stay too:
  a command that had no answer is repeated exactly, and a number is never
  used twice. Losing this table while rows are undelivered could deliver one
  twice.
- `services.sessions` and `services.session_feed`
  (`0004_gateway_channel.sql`), **derived**: every session's state as the
  gateway forwarded it, and the cursor in the kernel's log it is as of.
  Dropping them loses nothing: without a cursor, the gateway sends every
  session's current state.
- `services.owner_changes` (the same file), **owned**: each change of the
  owner's that the gateway passed on, with what was answered, so that one
  sent again has no second effect. Nothing prunes them yet.
- `services.knowledge_part` (`0008_knowledge_part.sql`), **cache**: one row
  with the text a new chat is to start with and the revision it is from, or
  the code of why there is none, and when the publication was last looked
  at.

- `services.pr_repositories` and `services.pull_requests`
  (`0007_pull_requests.sql`), **cache**: the last reading of each pull request
  in the repositories that are watched, when it was read, and why it cannot be
  read now. Dropping them loses nothing: they are read again.
- `services.pull_request_owners` (the same file), **owned**: which session
  each pull request is, what that session was told of it, and the wake that
  waits. A pull request's row goes once its session was told that it ended,
  or when its repository is no longer watched.

`provision.sql` creates the role and the schema, and grants the gateway's
role read access to the tables this role later creates. Run it once, as a
PostgreSQL administrator, after the gateway's own `provision.sql`:

```sh
psql -v ON_ERROR_STOP=1 -d mitzo -f apps/services/migrations/provision.sql
```

### When the kernel's data directory or the credential changes

A new kernel data directory numbers its sessions and operations from the
start again, so a new session would be given an old one's handover. The
kernel makes the provider's credential in that directory and nowhere else.
So once the tables have been used with one credential, the tool provider does
not connect with another: health shows `kernel_store_changed`, and the kernel
denies each call as `provider_unavailable`. Stop this process, and do one of
these:

```sql
-- The data directory was replaced: the old handovers are of no use.
TRUNCATE services.kernel_store, services.tool_operations, services.handovers;

-- The same directory, with a new credential for the provider: keep them.
TRUNCATE services.kernel_store;
```

**This check does not see** a log that was replaced while the directory's
`callers.json` was kept or copied over, or a directory put back from an older
copy of itself: the credential is the same. Nothing on the provider's wire
tells either apart. After doing one of those, use the first statement.

## The owner's knowledge

`knowledge` in the configuration names a directory of publications and, in
each, the directory that holds its files. A publication is written whole
beside the earlier ones and is never changed; the link `current` is then moved
to it. Nothing in this repository writes one.

```text
<publications>/current        a link to the latest version's directory
<publications>/<version>/publication.json   {"sourceCommit", "baselineSha256", ...}
<publications>/<version>/baseline.json      {"startingCommit", "files": {path: {"sha256"}}, ...}
<publications>/<version>/<tree>/            the files
```

- **It is checked before any of it is served.** `publication.json` names the
  digest of `baseline.json`, both name one source revision, and the files are
  exactly the ones listed, each with its digest and none of them a link. Only
  `.md` files outside hidden directories can be read.
- **A publication that fails is not served, and neither is the one before
  it.** `knowledge_read` tells the agent that there is none, and a diagnostic
  on standard error (`publication_broken` or `publication_unreadable`) says
  what is wrong. Publish again, or move `current` back.
- **A new one is read at once**, without a restart. The first read after it
  checks every file. If that takes longer than half a call may, the agent is
  told to ask again (`knowledge_not_ready`), and the check goes on.
- **Every session can read all of it.** Sessions have no audience until slice
  32. Do not name a publication that holds something some session may not see.
- The checks find damage and edits. They do not say who published: whoever can
  write a publication can make its records agree with it. So the directory of
  publications, the version, and every directory and file in it must belong to
  one user, and one that its group or others can write, by its mode, is
  refused. Publish with umask 022 or stricter.
- **What a new chat is told** is the documents that `knowledge.start_with`
  names, in that order, after a line with the publication's revision
  (`src/knowledge/part.rs`). The publication is looked at every 15 seconds. If
  there is none that passes the checks, if it lacks one of the documents, or
  if the text is over 100,000 bytes, there is no text at all, and the store
  has the code of why. Without `start_with` there is none either, and that is
  not reported as a problem.

## The web

`web_read` takes a page's address and answers with its text, which begins with
the address it came from and says that it is from the web. A page over 2 MiB,
one that is not text, one with no text, and one that cannot be reached are
errors that say so, never an empty answer. A long page is read in parts.

**What it refuses, whatever the setting says**: anything but HTTPS, a port in
the address, a user name or password in it, an address written as a number, a
name that only means something on a local network (`printer`, `nas.local`),
and every address that is not public: this machine, the home network, link-local
and the other special ranges, and the public IPv6 network this machine is
itself on. A name is looked up once, each address it has is checked, and the
connection goes to the address that was checked. Each redirect is checked the
same way, five at most.

**What it sends**: one `GET` with no credential and no cookie. It cannot sign
in, send a form or change anything.

**How free it is** is the owner's choice, in the file that
`provider.web.setting_file` names:

| The file says | Agents may read |
|---|---|
| nothing: no `setting_file` is configured | Any public page (the default) |
| `{"pages": "any"}` | Any public page |
| `{"pages": "any", "never": ["example.com"]}` | Any public page but those on the sites named, and on names under them |
| `{"pages": {"only": ["docs.rs", "rust-lang.org"]}}` | Only pages on the sites named, and on names under them |
| `{"pages": "none"}` | No page |

It is read at every call, so a change holds from the next one on, without a
restart. A file that is configured and is missing, or does not fit, allows
nothing, and a diagnostic (`web_setting_unreadable`) says what is wrong. There
is no "ask me each time": a tool's class is fixed in the launch manifest, and
the kernel allows a read-only one in every mode.

**The risk that remains**: a site learns the address it is asked for, so an
agent that a page has misled could put something it knows into an address. The
list of sites under `only` is what narrows this.

### Searching the web

`web_search` takes a query of at most 400 characters and 75 words, and how many
results to give: 5, or up to 10. Each result is a title, an address and a short
text of at most 500 bytes, and the answer begins with the name of the source. It
has the same form whichever source answered. A search that found nothing says
so, and one that failed is an error that names the source and says what to do.

**Which source** is the owner's choice, in the same file as above:

| The file says | Searches go to |
|---|---|
| nothing of `search`, or no `setting_file` is configured | Brave Search (the default) |
| `"search": "brave"` | Brave Search |
| `"search": "tavily"` | Tavily |
| `"search": "none"` | Nowhere: there are no searches |

For example `{"pages": "any", "search": "tavily"}`. As with pages, a file
that is configured and is missing, or does not fit, allows no search. Only the
chosen source is ever contacted. If it fails, the other one is not asked in its
place. `pages` and `never` do not change what is found, only what can then be
read.

**The key** for each source is in a file of its own, which
`provider.web.search` names as `brave_key_file` and `tavily_key_file`. The file
must be its owner's alone (`chmod 600`). It is read at each search, so a key
can be added or replaced without a restart. Until the chosen source has one,
`web_search` says that web search is not set up yet, and `web_read` works as
before. With no file named there, agents are not offered `web_search` at all
(see "Running"). A file that is there and cannot be used is a diagnostic too
(`web_search_key_unusable`). The key goes to that source's one address, over
HTTPS, in a header. It is in no answer, error or diagnostic.

**What a search may cost**, as the sources' pages said on 2027-01-01:

| Source | Price | Limit |
|---|---|---|
| Brave Search | $5 for 1,000 searches, and $5 of credit free each month ([pricing](https://api-dashboard.search.brave.com/documentation/pricing)) | 50 in a second ([limits](https://api-dashboard.search.brave.com/documentation/guides/rate-limiting)) |
| Tavily | 1,000 credits free each month, then $0.008 for each if the owner turns on paying by use; a search here is one credit ([pricing](https://docs.tavily.com/documentation/api-credits)) | 100 in a minute on the free plan ([limits](https://docs.tavily.com/documentation/rate-limits)) |

Nothing here counts searches or stops at a sum. A limit on what is spent is
set at the source.

**The risk that remains**: the source learns what is searched for, so an agent
that a page has misled could put something it knows into a search. `"none"`
ends that.

## Google Workspace

`gws_run` runs the [`gws`](https://github.com/googleworkspace/cli) program that
is on the owner's Mac, with the sign-in it has there. An agent names the
command as a list of arguments, for example `["calendar", "+agenda", "--today"]`.
It may read and write, for any account and any address, as far as the sign-in
allows. `gws_read` reads on in a long result without running the command again.

**The kernel asks the owner before each `gws_run`, in every mode.** Allowing it
once for a whole chat needs a mark that the kernel does not have yet.

**What it refuses, whatever the owner answers**: `gws auth`, and every command
and flag that is not on the lists in `src/gws/command.rs`. None on them prints
or changes the sign-in, or reads or writes a file on the Mac, so attachments,
uploads and downloads to a file are not possible. An exported document comes
back as its text.

**The sign-in stays out of reach.** This process exports it from `gws` in
memory, renews it at Google and gives each command only the token that comes of
it, which lasts for about an hour. So no command opens the saved sign-in, which
`gws` 0.18.1 deletes if it cannot decrypt it. A program that is missing, a
locked keychain, no sign-in and one that has ended are told apart.

**A change whose answer is lost is not reported as failed.** That is one that
was cut short, or that Google answered with a failure of its own. The agent is
told that the outcome is not known, and nothing here makes the change again.

**The risks that remain**:

- A mail or a document can mislead an agent that may write. Its text is marked
  as information, which is a label and no barrier. What holds is the owner's
  answer to each command.
- After the owner signs out of `gws`, a token can still be used for up to an
  hour. Taking the access away in the Google account ends it sooner.
- A long result stays in memory for 30 minutes, for the chat that asked for it.

## The pull-request watch

- **A repository is watched exactly while the working copy of a session that is
  not closed is of it.** If the watch cannot learn which copies there are, the
  last answer stands.
- **A pull request is of the session that pushed the commit at its head.** That
  comes from the application's own record of pushes, which the kernel's relay
  makes as they pass through it (`docs/kernel.md`, section 4.7.1), and never
  from the session or its working copy, which nothing outside a sandbox reads.
  **There is no such record yet**: no session can push, and the kernel's events
  do not show one. Until they do, every pull request is nobody's and wakes
  nobody. A session that closes leaves its pull request to the open one that
  pushed the same branch last, if there is one. One whose branch is in a fork
  is nobody's.
- **What a session is told**: checks that failed or were cancelled, that all
  checks passed, a conflict with the base, an approval or a request for
  changes, a review thread somebody else began, and that it was merged or
  closed. The first failures of a commit's checks are told at once, and later
  ones together when no check is pending. Comments and new commits are not
  told.
- **One wake for each change.** What is new and was not told is one wake. Until
  it can be handed over it takes in what else is new. It is stored before it is
  handed over, and goes again unchanged until there is an answer, also after
  this process was killed.
- **How often GitHub is asked**: each repository's list once a minute, with a
  conditional read; a session's pull request also every two minutes, or every
  minute while a check is pending; any other every ten minutes. When GitHub sets
  a limit, nothing is asked until it ends, and the list says so and until when.
- **When GitHub cannot be read**, the last reading stays, with the time it is
  from and the reason.

## Running

```text
mitzo-services serve --config FILE
mitzo-services check --config FILE
mitzo-services tools [--config FILE]
```

`tools` prints the tool table as `kerneld.json` takes it, for `mitzo_tools` in
each entry of `launcher.harnesses`. With `--config` it has only the tools that
`FILE` sets up: no `knowledge_read` without `knowledge`, no `web_read` without
`provider.web`, no `web_search` without a key file under `provider.web.search`,
neither `gws_run` nor `gws_read` without `provider.gws`, and none of those for
work items without `provider.work_items`. So an agent is not told of a tool that
could only say that it is not set up. `providers` in `kerneld.json` must name each provider
in the table: the kernel refuses a table with one that is not named there.
Print it again after an update that changes a tool, or a change to what
`FILE` sets up, and make no other edit by hand. Any change to it, a
description included, changes the launch manifest's digest.

`check` prints the tools that `FILE` sets up, the knowledge's revision, how
much of it new chats start with, whether a setting says how free the web is,
which source searches go to, and that the `gws` program is there. It fails if
the publication that `knowledge` names does not pass its checks, if the
documents of `knowledge.start_with` make no text (one is missing, or they are
too long), if the web setting cannot be read, if `FILE` names a key file for
searching and the chosen source's key cannot be read, or if there is no such
program. It does not run `gws`, so it does not say whether the owner is signed
in. `serve` starts all the same and says so when it matters, so run
`check` before a start with a new configuration. It reads files only: it does
not say whether the store, the kernel or the work-item service answers.

`FILE` (see the `config` module's docs for the full shape) names the
loopback listener, the PostgreSQL connection (as `mitzo_services`, over a
local socket or a literal loopback address), the gateway's feed socket, and
each named service with its credential file (the credential the gateway's
`service_feed` configuration names for it). To run the tools it also names
the kernel's client socket and the file with the credential that
`mitzo-kerneld credential add provider:mitzo` made. For the work-item tools,
`provider.work_items` names that service's loopback URL and the file with
this process's own credential there; without it those tools answer
`unavailable`. To read the web, `provider.web` names the file with the
credential that `mitzo-kerneld credential add provider:web` made and, if the
owner wants one, the setting's file, and under `search` the files with the keys
for the search sources. To use Google Workspace, `provider.gws`
names the file with the credential that `mitzo-kerneld credential add
provider:gws` made and the absolute path of the `gws` program, in which the
owner is signed in (`gws auth login`). If `gws` came from npm it is a script, so
`node` has to be on this process's `PATH`. For the gateway's channel
it names, under `gateway`, the socket to listen on (in a directory only its
owner can open) and the file with the credential the gateway shows there;
`gateway.json`'s `services` names the same two. SIGTERM, which launchd sends,
and SIGINT stop every named service and then the process, also while it is
still starting.

`serve` runs itself again before it opens anything, under the same process
ID, with only `HOME`, `LANG`, `LC_ALL`, `LC_CTYPE`, `LOGNAME`, `PATH`,
`RUST_BACKTRACE`, `TMPDIR`, `TZ` and `USER` from its environment, and with
only its standard streams open. macOS adds one variable of its own,
`__CF_USER_TEXT_ENCODING`, which is accepted there with the kind of value
macOS gives it and no other. A `GH_TOKEN` in the shell that starts it
does not reach it. This guards against a mistake, not a hostile program: it
runs as the owner's operating-system account, and what that account can open
(files, the keychain) it can open.

## Tests

`cargo test -p mitzo-services` runs the configuration, migration-shape,
feed-session and control-surface tests against an in-process transport
server, runs the tools for the real daemon in this process, against a stub of
the work-item service, a stub of the internet and a stub of `gws`, and starts
the built program to check what it inherits; no model is called, no page is
read, nothing is searched for and no Google sign-in is opened. The PostgreSQL
store and the role rights run
with `MITZO_SERVICES_TEST_DATABASE` set to a connection string whose role
may create roles and schemas:

```sh
cargo test -p mitzo-services --locked -- --ignored
```

CI runs them against its PostgreSQL service on every build.
