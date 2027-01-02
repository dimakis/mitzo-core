//! # mitzo-relay: the per-session model relay
//!
//! Each agent session has no network except one relay, run by the kernel on a
//! loopback port. The relay holds the real model credential and forwards only
//! model requests to one fixed provider. The agent holds only a random,
//! per-session **stand-in** value, which is worthless anywhere except at its
//! own relay.
//!
//! This crate is the production form of the relay prototyped in kernel
//! experiment 3 (CHANNEL), which completed a real Claude Code turn under
//! macOS Seatbelt through the relay on 2026-12-07.
//!
//! ## Policy
//!
//! Every rule below is enforced in code and covered by a test against a stub
//! upstream (`tests/`). The policy is normative: a change to it is a change
//! to the kernel's model-connection contract.
//!
//! ### 1. One relay per session, on loopback, owned by the kernel
//!
//! - [`Relay::bind`] always binds `127.0.0.1` on an ephemeral port. The
//!   address is not configurable. The agent's sandbox profile allows an
//!   outbound connection to exactly this port.
//! - The agent authenticates with the session's [`StandIn`], presented as
//!   `authorization: Bearer <stand-in>` or `x-api-key: <stand-in>`. Every
//!   authentication header present must match; one is required. Comparison is
//!   constant time.
//! - The stand-in is 32 random bytes, hex encoded. It must be treated as
//!   readable by sibling processes of the same user (it sits in the agent's
//!   environment); it is protected by the network rule that stops a sibling
//!   reaching this relay, not by secrecy.
//! - The `mitzo-relay` binary exits when its control pipe (standard input,
//!   which also carried the enrolment) reaches end of file, so a relay never
//!   outlives the kernel that started it. Embedded in the kernel, a
//!   [`RelayHandle`] stops accepting when shut down or dropped.
//!
//! ### 2. The credential is enrolled with an explicit kind
//!
//! - [`Credential::enrol`] takes a [`CredentialKind`], which names the kind
//!   of account, and the kind alone fixes how the credential is sent:
//!   [`CredentialKind::AnthropicApiKey`] (`anthropic-api-key`, sent as
//!   `x-api-key`), [`CredentialKind::AnthropicOauth`] (`anthropic-oauth`, a
//!   Claude subscription's long-lived token, sent as `authorization: Bearer`
//!   with the provider's OAuth beta flag), [`CredentialKind::OpenAiApiKey`]
//!   (`openai-api-key`, sent as `authorization: Bearer`) and
//!   [`CredentialKind::GithubAppToken`] (`github-app-token`, a GitHub App
//!   installation token for the network relay, sent on git as
//!   `authorization: Basic` with user `x-access-token` and to GitHub's API
//!   as `authorization: Bearer`; no model provider accepts it). Which kinds a provider accepts is a separate check when the
//!   relay starts ([`Provider::credential_kinds`]). The relay **never infers
//!   the kind from the token's text**. The prototype did, and a mis-pasted
//!   value was sent as the wrong kind.
//! - As a consistency check only, enrolment refuses with
//!   `credential_kind_mismatch` a value whose well-known prefix contradicts
//!   the declared kind: `sk-ant-oat` declared as an Anthropic API key,
//!   `sk-ant-api` declared as OAuth, any `sk-ant-` value declared as an
//!   OpenAI key, another provider's `sk-` key declared as an Anthropic kind,
//!   a GitHub token (`ghs_`, `ghp_`, `gho_`, `ghu_`, `ghr_`, `github_pat_`)
//!   declared as any model kind, and any `sk-` value declared as a
//!   `github-app-token`. So GitHub tokens and model keys never cross. A
//!   value with no recognised prefix is accepted and sent as the declared
//!   kind.
//! - A `github-app-token` must declare its expiry; enrolment refuses one
//!   without it with `credential_expiry_required`.
//! - Fail closed: enrolment refuses an empty value, a value with whitespace,
//!   control or non-ASCII bytes, one shorter than [`credential::MIN_LEN`] or
//!   longer than [`credential::MAX_LEN`], and one whose declared expiry is
//!   within [`credential::EXPIRY_MARGIN`]. An expiry is re-checked before every
//!   forward; an expired credential is refused with 503 and no upstream call.
//!   Version 1 does no token refresh.
//! - The credential reaches the relay only over a pipe. The library reads it
//!   from a reader ([`Credential::enrol`]); the `mitzo-relay` binary reads it
//!   from its standard input and refuses to start unless that is a pipe or
//!   socket. It never takes a credential in its arguments or environment.
//!   The value is zeroed when dropped and redacted from `Debug`.
//! - Enrolment cannot tell a credential that was cut short, mistyped or
//!   revoked from a good one: the provider alone can. [`check_sign_in`] asks
//!   it, for the owner, outside any session: one request to count the tokens
//!   of a fixed word, which runs no model, to the same fixed upstream, with
//!   the credential presented as above. Only the status is used.
//!
//! ### 3. A fixed upstream over TLS, and a request allowlist
//!
//! - The upstream ([`Upstream`]) is fixed when the relay is built: one host
//!   and port over TLS with certificate verification. There is no plain-text
//!   mode. The binary's upstream is its provider's base URL (section 3b) with
//!   the `webpki-roots` trust store.
//! - Allowed for Anthropic: `POST /v1/messages`, `POST
//!   /v1/messages/count_tokens`, `GET /v1/models` and `GET /v1/models/{id}`;
//!   for OpenAI, section 3b. A query string of `[A-Za-z0-9._~=&-]`, at most
//!   256 bytes, is passed through (Claude Code sends `?beta=true`). Anything
//!   else is refused with 403.
//! - `CONNECT` is refused with 405; absolute-form and asterisk-form targets
//!   with 403. The relay is not a general proxy.
//! - Redirects are not followed: an upstream 3xx is replaced with 502 and its
//!   `location` is not passed on. Each agent request causes at most one
//!   upstream request.
//! - Agent-supplied `authorization`, `x-api-key`, `proxy-authorization`,
//!   `cookie`, forwarding and hop-by-hop headers (and any allowed header
//!   named in `connection`) are stripped. The relay sets `host`, `content-length`,
//!   `accept-encoding: identity`, `connection: close` and its own credential.
//! - Requests are strict HTTP/1.1: CRLF line endings, no obsolete line
//!   folding, no whitespace before a header colon, not both
//!   `content-length` and `transfer-encoding`, at most one `content-length`,
//!   only `chunked` transfer coding. Violations get 400. `expect:
//!   100-continue` is answered only after authentication and the allowlist
//!   pass; any other expectation gets 400.
//! - Sizes and times are bounded by [`Limits`]: request head, header count,
//!   request body (413 above it), upstream response head and total response
//!   bytes (the stream is cut at the cap), a deadline for reading the agent's
//!   request (408), an upstream connect timeout, an upstream idle timeout and
//!   an overall per-request deadline (504 if no response has started), and a
//!   cap on concurrent connections (503).
//! - Closing a connection drains unread request data for at most one second
//!   in total, so a client trickling bytes cannot hold a connection slot.
//!   Refusals sent because the relay is busy are drained by at most four
//!   threads at once; beyond that the connection is simply closed.
//!
//! ### 3a. One destination: the request body
//!
//! A path allowlist alone does not keep content to one destination. The
//! message endpoint accepts request fields that make the **provider** reach
//! other network destinations on the caller's behalf. Any process holding
//! the stand-in could use them to send data to an address of its choosing.
//! So the relay parses every message and token-count body and applies a
//! per-session [`RequestPolicy`], default deny and matched by type, not by a
//! list of known names:
//!
//! - **Body**: must be a JSON object with a string `model` and an array
//!   `messages`; content must be a string or an array of typed blocks. No
//!   object, at any depth, may repeat a key (compared after unescaping): the
//!   relay forwards the original bytes, so the copy it checked must be the
//!   only copy the provider can read. Anything else gets 400.
//! - **Model**: must be on the session's list, which may not be empty (403).
//! - **Top-level fields**: only [`policy::DEFAULT_FIELDS`] plus any the
//!   session enables. This refuses `mcp_servers` (remote MCP servers the
//!   provider connects to), `container` (provider code-execution containers
//!   and skills) and any field added later (403).
//! - **Tools**: a tool with no `type`, or `type: "custom"`, is a user-defined
//!   tool run by the client. Every other `type` is refused unless the session
//!   enables that exact string: server tools (web search, web fetch, code
//!   execution, advisor, tool search), `mcp_toolset`, Anthropic-schema client
//!   tools and toolsets, and any future type (403).
//! - **Content blocks**, wherever they appear (messages, `system`, tool
//!   results, document content): only [`policy::DEFAULT_BLOCK_TYPES`] plus
//!   enabled extras. This refuses `tool_addition` (which can define a server
//!   tool or MCP toolset inside the conversation), server-tool and MCP result
//!   blocks, and `container_upload` (403). A profile may also allow
//!   `tool_reference`, in one place and one shape: a tool result directly in
//!   a message whose content is only
//!   `{"type": "tool_reference", "tool_name": <name>}` blocks, each naming a
//!   client tool the same request defines. A reference carries no definition
//!   and no address: it loads a definition the relay has already checked, of
//!   a tool the client runs. Anywhere else, with any other member, or naming
//!   any other tool, it is refused.
//! - **Content sources**: only inline `base64`, `text` and `content`
//!   ([`policy::DEFAULT_SOURCE_TYPES`]). `url` sources, which the provider
//!   fetches, and `file` sources are refused (403).
//! - **Headers** are an allowlist in every namespace (403 for any other). The
//!   relay consumes the authentication, framing, cookie, forwarding and
//!   hop-by-hop headers ([`policy::CONSUMED_HEADERS`]) and forwards only
//!   [`policy::DEFAULT_HEADERS`] (`accept`, `anthropic-beta`,
//!   `anthropic-version`, `content-type`, `user-agent`) and what the session's
//!   profile adds. So the workspace and user-profile selectors, which change
//!   where a request runs and who pays, other providers' or gateways'
//!   headers, and any header a new harness version starts sending are
//!   refused until a profile records them. `anthropic-beta` values must each
//!   be on the session's list (default empty; 403), because betas switch on
//!   provider features such as the MCP connector.
//!
//! Sources, read on 2026-12-07 (Claude API documentation, API version
//! 2026-10-21):
//!
//! - Tool use overview and tool reference
//!   (<https://platform.claude.com/docs/en/agents-and-tools/tool-use/overview>,
//!   <https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-reference>):
//!   server tools run on the provider's infrastructure and are selected by
//!   `type`; client tools run in the application.
//! - MCP connector
//!   (<https://platform.claude.com/docs/en/agents-and-tools/mcp-connector>):
//!   `mcp_servers` entries carry a URL and token the provider connects to,
//!   enabled by `mcp-client-*` betas.
//! - Mid-conversation tool changes
//!   (<https://platform.claude.com/docs/en/build-with-claude/mid-conversation-system-messages>):
//!   a `tool_addition` block in a system message can define any tool,
//!   including a server tool or an MCP toolset, by value.
//! - Create a Message
//!   (<https://platform.claude.com/docs/en/api/messages/create>): the
//!   `organization_url_fetch_disabled` error groups "URL image and document
//!   sources, the web_fetch tool and mcp_servers" as provider URL fetches;
//!   `container` loads skills into a provider container; the
//!   `anthropic-workspace-id` and `anthropic-user-profile-id` headers.
//!
//! Not verified: whether the code-execution container has outbound network
//! access (refused regardless), and the full field set of the beta message
//! endpoint.
//!
//! **Profiles.** A session's policy is widened only by a named, versioned
//! [`Profile`] recorded from what one harness version actually sends, so a
//! session enables exactly that set and no more. A profile is a list of named
//! [`Widening`] parts, one per feature that needed something, so each beta
//! or field can be traced to the scenario that required it. A harness
//! upgrade that sends something new is refused, loudly, until a new profile
//! is recorded. [`policy::CLAUDE_CODE_2_1_322`] was captured by
//! `tests/claude_code_capture.rs` (Claude Code 2.1.322 against a local stub,
//! no model call):
//!
//! - `base` (a plain turn, a `Bash` tool call, a resumed session and
//!   `/compact`, under API-key and bearer-token logins): eight betas, the
//!   `context_management` field (only the `clear_thinking` edit was sent),
//!   the `anthropic-dangerous-direct-browser-access` header and Claude
//!   Code's client headers (`x-app`, `x-claude-code-session-id` and eight
//!   `x-stainless-*`);
//! - `sdk` (the Agent SDK's stream-json control protocol): one more beta;
//! - `subagent` (a turn that starts a subagent): the
//!   `x-claude-code-agent-id` header;
//! - `compact` (compacting with an Opus or Sonnet main model): one more
//!   beta, which Haiku's compaction does not send;
//! - `tool-search` (loading a tool on demand with Claude Code's own
//!   `ToolSearch`, then a resumed turn and `/compact`): the `tool_reference`
//!   blocks above. Claude Code runs the search; the provider's tool-search
//!   tools are server tools, and were not sent;
//! - an Opus or Sonnet main model with a tool call, and reading a local PNG
//!   (an inline `base64` image) needed nothing more.
//!
//! Claude Code sent only user-defined tools and no URL or file source. The
//! same test then ran every scenario through the relay with the profile and
//! every request was forwarded. The captured shape is recorded in
//! `tests/fixtures/claude-code-2.1.322.json`, and `tests/claude_code_profile.rs`
//! checks on every test run that the profile admits all of it and adds
//! nothing else. Not covered: Claude Code's own web tools (server tools,
//! refused unless enabled). Automatic compaction needs a launch setting that
//! the capture does not use; the admission suites' `5.compaction` covers it.
//!
//! A profile names the provider it was recorded from, and a relay for
//! another provider refuses it. [`policy::CODEX_0_171_0`], for
//! `openai-responses` (section 3b), was captured by the `relay_*` scenarios
//! of the Codex capture driver (`crates/codex-protocol/examples/capture.rs`:
//! Codex 0.171.0 against a local stub with the launch plan's features off, no
//! model call): a plain turn, a reasoning item carried into the next turn,
//! an approved command, an approved `apply_patch`, a dynamic tool, and the
//! same with code mode switched on. It has one part, `base`: the fields
//! `client_metadata` and `prompt_cache_key`, the `additional_tools` input
//! item (a developer-role item in which Codex declares its tools as
//! `namespace`, `function` and `custom` tools; no top-level `tools` was
//! sent, and switching code mode on changed nothing), and Codex's headers
//! (`originator`, `session-id`, `thread-id`, `x-client-request-id`,
//! `x-codex-beta-features`, `x-codex-turn-metadata`, `x-codex-window-id`,
//! `x-openai-internal-codex-responses-lite`). Codex sent `store: false`
//! in every request, `include: ["reasoning.encrypted_content"]` and no other
//! request. The shape, with every text string replaced, is reduced by
//! `examples/codex_profile_fixture.rs` into
//! `tests/fixtures/codex-0.171.0.json` (`scripts/capture-codex-profile.sh`
//! runs the capture and the reduction), and `tests/codex_profile.rs` checks
//! on every test run that the profile admits all of it, including every
//! recorded member of every item and part type, adds nothing else, and
//! forwards the recorded requests. Not covered: images in tool output,
//! compaction (`/v1/responses/compact` is refused) and a resumed thread.
//!
//! The `mitzo-relay` binary takes at most one `--profile`; it has no flag
//! that widens the policy by a single beta, field, type or header.
//!
//! **Refusals name the item.** A 403 for a header, beta, field, model, tool
//! type, block type, source type or value tells the agent which item was refused,
//! when it is a short plain identifier, so a failing turn can be diagnosed.
//! The item is never written to the access log.
//!
//! ### 3b. The provider and its address are start settings
//!
//! A relay serves one [`Provider`], named in its [`RequestPolicy`], at one
//! [`BaseUrl`], both fixed when it starts. Neither is ever chosen by the
//! session, and there is no fallback to another provider, address or model.
//!
//! - **Base URL**: `https://host[:port][/prefix]`, defaulting to the
//!   provider's public address. No user information, query, fragment,
//!   escapes or dot segments; the host is a DNS name or an IPv4 address.
//!   Every route is sent after the prefix, so an account's gateway can sit
//!   at a path. The kernel takes it from the account's custodian and records
//!   it with the launch.
//! - **Anthropic Messages** (`anthropic-messages`, the default) keeps every
//!   rule in sections 3 and 3a. A provider is named for its wire API, so the
//!   launch manifest can check that it equals its harness's model API.
//! - **OpenAI Chat Completions** (`openai-chat`; the provider names its
//!   wire API, and the Responses API is a separate provider): `POST
//!   /v1/chat/completions`, `GET /v1/models` and `GET /v1/models/{id}`;
//!   every other route, including `/v1/messages` and `/v1/responses`, is
//!   refused. Exactly one model, so a session uses the model it was given
//!   or fails. Only an `openai-api-key` credential, sent as `authorization:
//!   Bearer`; a relay will not start with another kind or with any beta, and
//!   an `sk-ant-` value cannot be enrolled as that kind. Headers are an allowlist
//!   ([`provider::OPENAI_HEADERS`]): `openai-organization` and
//!   `openai-project`, which choose who pays, are refused. The body is
//!   checked by type, default deny, with duplicate keys refused at any
//!   depth: only [`provider::OPENAI_FIELDS`] at the top level (so `store`,
//!   `metadata`, `web_search_options`, `service_tier` and any later field
//!   are refused); only the message fields in
//!   [`provider::OPENAI_MESSAGE_FIELDS`] and the five roles; only `function`
//!   and `custom` tools and tool calls (so `web_search`, `file_search`,
//!   `mcp` and other provider-run tools are refused); only `text` and
//!   `refusal` content parts by default. An `image_url` part, if enabled, must
//!   carry an inline `data:` URL, and a `file` part never a stored `file_id`.
//!   Refusals use OpenAI's error shape, with the outcome code in
//!   `error.code`.
//! - **OpenAI Responses** (`openai-responses`, the wire API of Codex): `POST
//!   /v1/responses`, `GET /v1/models` and `GET /v1/models/{id}`; every other
//!   route is refused, including reading, cancelling or compacting a stored
//!   response, `/v1/conversations`, `/v1/files` and `/v1/chat/completions`.
//!   Exactly one model, only an `openai-api-key` credential sent as
//!   `authorization: Bearer`, no betas, and the header allowlist
//!   ([`provider::RESPONSES_HEADERS`] plus the profile's), so
//!   `openai-organization` and `openai-project` are refused. Its own body
//!   policy, separate from Chat's, by type, default deny, with duplicate keys
//!   refused at any depth:
//!   - top-level fields: only [`provider::RESPONSES_FIELDS`] and the
//!     profile's. `previous_response_id`, `conversation`, `prompt` (stored
//!     references) and `background` are refused by name even if a policy
//!     lists them ([`provider::RESPONSES_NEVER_FIELDS`]); `store` is
//!     required and must be `false` (the provider stores a response when it
//!     is left out, and the relay forwards the original bytes, so it cannot
//!     add it), and `include` is allowed only with
//!     [`provider::RESPONSES_INCLUDE`] (`reasoning.encrypted_content`); a
//!     missing or `true` `store` or another `include` value is refused with
//!     `value_not_allowed`;
//!   - tools, wherever declared (top-level `tools`, inside a `namespace`,
//!     and in Codex's `additional_tools` item): only `function`, `custom` and
//!     `namespace`; the provider-run tools (`web_search`,
//!     `web_search_preview`, `file_search`, `code_interpreter`,
//!     `image_generation`, `computer_use`, `computer_use_preview`, and remote
//!     MCP, `mcp`) are refused by name even if a policy lists them
//!     ([`provider::RESPONSES_PROVIDER_TOOL_TYPES`]), and so is a
//!     `tool_choice` that forces any of them;
//!   - input items: only [`provider::RESPONSES_ITEM_TYPES`] and the
//!     profile's, each with only its listed members, so `item_reference` (a
//!     stored item, refused even if listed) and every provider tool's call
//!     item are refused;
//!   - content parts, in messages, reasoning and tool outputs: only text
//!     ([`provider::RESPONSES_PART_TYPES`]). `input_image` and `input_file`
//!     are refused unless enabled, and then only with inline data: a
//!     `file_id`, a `file_url` or an image URL the provider would fetch is
//!     refused with `source_type_not_allowed`.
//!
//!   Refusals use the same OpenAI error shape as Chat, with the outcome code
//!   in `error.code` and the refused item named in `error.message`.
//!
//! A provider accepts only the credential kinds it lists
//! ([`Provider::credential_kinds`]): `anthropic-messages` takes `anthropic-api-key`
//! and `anthropic-oauth`; `openai-chat` and `openai-responses` take
//! `openai-api-key`. Any other pairing refuses to start
//! (`credential_kind_not_supported`).
//!
//! ### 3c. A provider's error never carries the credential back
//!
//! The provider is sent the real credential, so its answer can quote it, and
//! an agent reads an error's text. This holds for every model provider and
//! credential kind (kernel note r24, `RELAY-key-back`); the network profiles
//! have their own rules.
//!
//! - A **401** is never passed on. The relay answers 401 itself, with a fixed
//!   text of its own (`credential_refused`) in the provider's error shape.
//! - **Any other answer that is not a success** is held until it is whole,
//!   head and body, up to 64 KiB. It passes on unchanged, byte for byte, if it
//!   is shown not to quote the credential. Otherwise the agent gets the same
//!   status with a fixed text (`answer_withheld`) and nothing else of it. That
//!   is so when it is larger than that, is cut short, has a head the relay
//!   cannot read or a body in a content or transfer coding other than
//!   `chunked`, or when its head, or its body with or without its chunks, holds
//!   any eight characters in a row of the credential after its kind's known
//!   prefix, or its last four. One that stops arriving gets the same status
//!   with `upstream_timeout` or `upstream_error`.
//! - Not caught: a quote of fewer than eight characters from the start or the
//!   middle, or a changed one, such as reversed or escaped.
//! - A success is streamed as it comes. What the host is told (section 4) is
//!   the upstream's own status, whatever the agent was shown.
//! - The relay's answer in the provider's place has no `x-should-retry`, so
//!   an agent retries, or not, by the status, as it would have.
//!
//! ### 4. Ask before each forward, report after it
//!
//! The relay keeps no budget. Its host (the kernel) does, and the relay
//! asks it before every forward over the channel in `mitzo-relay-control`
//! ([`control`]), re-exported here. See that crate for the protocol.
//!
//! - Only a request that passed every other check, including the
//!   credential's expiry, is asked about, so a refused request spends
//!   nothing. Every route asks for one request: token counts and model
//!   reads are requests run.
//! - The relay forwards only on a yes, and then reports exactly once what
//!   became of the request: completed with the upstream's status, the
//!   credential refused by the upstream (401 `credential_refused` or 403
//!   `permission_refused`), an upstream error or timeout, the caller gone,
//!   or the response cut at the size cap.
//! - A fourth refusal reason, `limit_reached` (the account has reached its
//!   usage limit, kernel note r20 §4.3), carries `reset_at`, when the limit
//!   resets in Unix seconds if the upstream said; every other refusal
//!   carries `reset_at: null`. No upstream response maps to it yet: which
//!   response means it is recorded for each request profile from a capture,
//!   and a 429 or 5xx is still not a refusal.
//! - A no is refused with its reason: 429 for `session_budget` and
//!   `daily_cap`, 503 for `gate_closed` and `capacity`.
//! - A host that does not answer in time ([`DEFAULT_ANSWER_TIMEOUT`], for a
//!   host over pipes and for the kernel) gets the request refused with 503
//!   `host_unanswered`. The time is each ask's own, however many wait;
//!   a yes that comes later is reported as not forwarded, so the host's
//!   count runs ahead of what ran, never behind. A host that has gone gets
//!   503 `host_unavailable`.
//! - The first time in a launch that the credential is found expired, the
//!   host is told, without an ask.
//! - When the relay stops it sends one final report with its own totals,
//!   and asks and reports nothing after it.
//! - The relay writes no durable record and decides nothing about how often
//!   a refusal is recorded: both are the host's.
//! - Every refusal of the relay's own carries `x-should-retry: false`, so provider SDKs that honour
//!   it do not retry a policy refusal.
//!
//! ### 5. Logs carry no secrets
//!
//! - The access log ([`AccessLog`]) records only: a timestamp, the relay's
//!   name, the method (one of the standard methods or `OTHER`), the path (the
//!   matched allowlist route, or `-` for anything else, because a refused path
//!   is agent-controlled text), the status, the request and response sizes,
//!   and a fixed outcome code ([`Outcome`]).
//! - It never records a header value, a query string, a body, the credential
//!   or the stand-in. Errors are reduced to fixed codes before logging. The
//!   library prints only one fixed diagnostic (`access_log_write_failed`).
//!   Tests scan every file the relay writes, and the binary's output, for
//!   the credential, the stand-in and header values.
//!
//! ### Out of scope
//!
//! The policy gate, the kernel event log, token refresh, and choosing or
//! loading the credential (the kernel reads it from the Keychain and hands it
//! over the pipe).

pub mod credential;
mod host;
mod http;
pub mod log;
pub mod network;
pub mod policy;
pub mod provider;
mod responses;
mod server;
pub mod standin;
mod upstream;

pub use credential::{Clock, Credential, CredentialKind, EnrolError, SystemClock};
pub use host::{DEFAULT_ANSWER_TIMEOUT, FINAL_FLUSH_TIMEOUT, FRAME_QUEUE, HostLink, PipeHost};
pub use log::{AccessLog, AccessRecord, JsonLinesLog, MemoryLog, Outcome};
pub use mitzo_relay_control as control;
pub use policy::{BodyRefusal, Profile, Refused, RequestPolicy, Route, Widening};
pub use provider::{BaseUrl, BaseUrlError, Provider};
pub use server::{Limits, Relay, RelayConfig, RelayHandle};
pub use standin::StandIn;
pub use upstream::{Upstream, check_sign_in};
