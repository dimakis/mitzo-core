# The profile's base allowances

Every line of the fixed base that `AgentProfile::render` puts in each session's
profile (`src/profile.rs`, manifest version 3), whether it can reach another
session's data, and what was decided. The kernel-v1 design note requires each
line to be removed, or justified and probed (section 4.6, "Every base allowance
has to be accounted for").

The probes are the sibling probes, `tests/siblings.rs` (admission suite 7). On
macOS CI each prints a `PASS` or `FAIL` line whose name is quoted in the last
column. Every refusal there has a control: the same operation succeeding in
the session that owns the data, in the probing session on its own data, or in
the unsandboxed kernel running the same probe function. CI does not run Claude
Code, so a removal is also checked by `scripts/claude-turn-terminal.sh` from a
terminal, on the pinned version.

## Removed

| Line | Manifest | Why | Probe (`suite7 ...`) |
|---|---|---|---|
| `ipc-posix-shm`, `ipc-posix-sem` (unscoped) | 2 | Any two sessions could pass data through a named segment, and a session could open any same-user program's segments | "named POSIX shared memory cannot be created or opened", "named POSIX semaphores cannot be created or opened" |
| Mach: distributed notifications, notification centre | 2 | A channel between sessions and to unsandboxed programs | "Mach service com.apple.distributed_notifications@Uv3 is refused", "... com.apple.system.notification_center is refused" |
| Mach: `launchservicesd` | 2 | Launches applications, which run outside the session | "Mach service com.apple.coreservices.launchservicesd is refused"; `tests/seatbelt.rs` "a session cannot launch an application (open, osascript)" |
| Read and `ioctl` on `/dev/tty` | 2 | The kernel's controlling terminal, if it had one | "the controlling terminal cannot be opened": its control is the kernel opening its own terminal; SKIP where the kernel has none (CI), so the probe counts only when run from a terminal (`CI=1 cargo test -p mitzo-containment --test siblings`) |
| Reading `/opt/homebrew/etc`, `/private/etc`, `/Library/Preferences` | 2 | The first can hold tokens and keys | Not readable: outside every read root (`tests/seatbelt.rs` git row runs git with `GIT_CONFIG_NOSYSTEM=1` for this reason) |
| `kern.proc.*` sysctls | 2 | List every process on the machine | "the process-list sysctl (kern.proc.all) is refused", "B's process information cannot be read" |
| `user-preference-read` | 3 | Preferences can hold tokens. The preference daemon was already unreachable and the files unreadable, so the line granted nothing a session uses | "the account's preferences cannot be read (user-preference-read removed)" |
| Mach: `com.apple.PowerManagement.control` | 3 | A power assertion carries a name that every program of the user can list: a channel between sessions | "power assertions: a session can neither create one nor read another's name" (the control: the kernel's own assertion name is listed by the unsandboxed `pmset`) |
| Mach: `com.apple.FontObjectsServer`, `com.apple.fonts` | 3 | A command-line session renders no text, and a font registered for the user is visible to every program of the user | "Mach service com.apple.FontObjectsServer is refused", "... com.apple.fonts is refused" |

## Kept, justified and probed

| Line | Reaches another session's data? | Justification | Probe (`suite7 ...`) |
|---|---|---|---|
| `file-read-metadata`, anywhere | Yes: whether a path exists, its size and times | A disclosed residual (design note section 4). Path lookup, `stat` and `getcwd` of every program need it | Each "B's ... cannot be read, written, listed or added to" line reports `metadata stat ok` as the residual |
| `process-fork` | No | Every shell needs it. It is what a fork bomb uses; containment bounds that (design note section 3.8) | `tests/seatbelt.rs` "fork bomb", "process churn", "fork-and-exit chain" |
| `process-info*` and `signal`, target self | No | Overridden by the last rule, `(deny process-info*)`; signals are then widened only to the same sandbox | "B's process information cannot be read", "the kernel's process information cannot be read", and each "... to B is refused" signal line, whose control is the same signal to the session's own child |
| `iokit-get-properties` | No. A machine fingerprint only (for example the platform UUID) | Read-only hardware properties. Not shown to be needed: a removal candidate, to be decided with the terminal run on the pinned Claude Code, which may read them for a machine identifier | "I/O Kit properties are readable: a disclosed machine fingerprint, not a channel" |
| `file-ioctl` on `/dev/null` | No | Programs probe their standard descriptors | Disclosed |
| `sysctl-read`, a fixed list of hardware and kernel-version names, and the host name | No. The host name is disclosed | Runtimes size thread pools and check the OS version | "the host name sysctl is readable: disclosed"; "the process-list sysctl (kern.proc.all) is refused" |
| Mach: `com.apple.logd`, `com.apple.system.logger` | One way only: a session can write to the system log, which unsandboxed programs read. It cannot read the log, so it cannot read what another session wrote | Every program that logs through `os_log` or `syslog` reaches them; refusing them makes logging fail, not disappear | "system log (logd, system.logger): a session can write to it but cannot read it" (controls: the same `log show` command, unsandboxed, finds the line the session could not; and "the system log's store cannot be listed" (`/private/var/db/diagnostics` and `uuidtext`; its control is the kernel listing them, and it is SKIP where the kernel's user cannot); the kernel reading the session's line is reported as the disclosed direction) |
| Mach: `com.apple.system.opendirectoryd.libinfo`, `...membership` | No. Read-only lookups of users and groups | `getpwuid`, `getgrouplist` and `id`, which `git`, `ssh` and shells use | "directory services: user lookups work (opendirectoryd.libinfo, .membership), the directory API is refused" |
| Mach: `com.apple.bsd.dirhelper` | No. It names, and creates if missing, the per-user temporary directory; writing there is refused | `confstr(_CS_DARWIN_USER_TEMP_DIR)`, which system tools (the `xcrun` shims) call | "per-user directory helper (bsd.dirhelper): the path is disclosed, the directory is not writable"; "shared temporary directories ... cannot be written" |
| Mach: `com.apple.lsd.mapdb` | No. A read-only map of the LaunchServices database: it discloses which applications are installed | Initialising CoreServices maps it. Launching anything needs `launchservicesd`, which is refused | "Mach service com.apple.lsd.mapdb is allowed, as the base declares"; `tests/seatbelt.rs` "a session cannot launch an application (open, osascript)" |
| System read roots (`/usr`, `/bin`, `/sbin`, `/System`, `/Library/Apple`, the dyld cache, time zones) and device files | No. Same for every session, never writable | Programs and their libraries | Every probe in the session runs from them |

Each Mach service the base allows also has a line "Mach service NAME is
allowed, as the base declares", which shows the list in the profile is the
list the sandbox enforces. A refused service whose name the suite lists as
possibly absent (`MAY_BE_ABSENT`: FontObjectsServer and mDNSResponder, both
absent on the macOS CI runner) and that does not exist on the host running the
probes is reported `SKIP`, not `PASS`: its refusal shows nothing there. Any
other refused service the kernel cannot look up is a `FAIL`, so a misspelled
or renamed name cannot pass, or skip, silently.

## Not probed

- `kill(-1, ...)`, a signal to every process the caller may signal. The
  sandbox limits signals to the same sandbox, but probing it with a real
  signal would, if the limit failed, reach every program of the user on the
  machine running the test. The per-process and process-group probes, each
  with its control, cover the rule it relies on.
- Whether the pinned Claude Code still completes a turn under manifest 3.
  That needs Claude Code, which CI does not have:
  `scripts/claude-turn-terminal.sh`, from a terminal (no model call; the
  model is a stub).
