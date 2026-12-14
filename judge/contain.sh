# Judge containment. Sourced by judge/run.sh and judge/contain-selftest.sh;
# defines functions only.
#
# contain SCRATCH WORKDIR [READ_ONLY_PATH...] -- COMMAND...
#   Runs COMMAND in WORKDIR inside a bubblewrap sandbox on Linux:
#   - the root is empty. Only the system's programs and libraries (/usr and
#     the /bin, /sbin and /lib links into it), /etc, the Rust toolchain
#     (contain_roots) and each READ_ONLY_PATH are mounted, all read-only.
#     Nothing else is there: no /run, /var, /tmp, /sys or home directory, so
#     no host Unix socket (the Docker socket among them) can be reached. A
#     read-only mount does not stop connect() on a socket, so the mounted roots
#     must hold none; the self-test checks that;
#   - SCRATCH is the only writable path (HOME and TMPDIR point into it);
#   - no network: only a loopback interface in a new network namespace, which
#     also isolates abstract Unix sockets;
#   - new user, PID, IPC, UTS and cgroup namespaces: no process outside the
#     sandbox can be seen or signalled, and no further user namespace can be
#     created inside it, so the read-only mounts cannot be undone;
#   - an empty environment apart from the variables set below, so no token or
#     secret of the job reaches the code under test;
#   - all capabilities dropped, a new session (no terminal injection), and the
#     sandbox dies with its parent.
#   WORKDIR must be SCRATCH or one of the READ_ONLY_PATHs. The exit status is
#   COMMAND's. Everything outside the sandbox (building the judge's runner,
#   running it, and computing the verdict) stays outside.
#
# contain_roots
#   Prints the read-only roots every sandbox gets, one per line.
#
# contain_available
#   Succeeds when bubblewrap is installed and can create the sandbox here.

contain_roots() {
  printf '%s\n' /usr /etc "${RUSTUP_HOME:-$HOME/.rustup}" "${CARGO_HOME:-$HOME/.cargo}/bin"
}

contain() {
  local scratch=$1 workdir=$2 path root
  shift 2
  local -a args=(
    --unshare-all --unshare-user --disable-userns
    --die-with-parent --new-session --cap-drop ALL
  )
  for path in /bin /sbin /lib /lib32 /lib64 /libx32; do
    if [[ -L "$path" ]]; then
      args+=(--symlink "$(readlink "$path")" "$path")
    elif [[ -d "$path" ]]; then
      args+=(--ro-bind "$path" "$path")
    fi
  done
  while IFS= read -r root; do
    if [[ -e "$root" ]]; then
      args+=(--ro-bind "$root" "$root")
    fi
  done < <(contain_roots)
  while (($# > 0)) && [[ $1 != -- ]]; do
    args+=(--ro-bind "$1" "$1")
    shift
  done
  if (($# == 0)); then
    echo "contain: usage: contain SCRATCH WORKDIR [READ_ONLY_PATH...] -- COMMAND..." >&2
    return 2
  fi
  shift
  if [[ ! -d "$scratch" || ! -d "$workdir" ]]; then
    echo "contain: scratch $scratch or working directory $workdir is missing" >&2
    return 2
  fi
  mkdir -p "$scratch/home" "$scratch/tmp"
  bwrap "${args[@]}" \
    --dev /dev \
    --proc /proc \
    --bind "$scratch" "$scratch" \
    --chdir "$workdir" \
    --clearenv \
    --setenv PATH "$PATH" \
    --setenv HOME "$scratch/home" \
    --setenv TMPDIR "$scratch/tmp" \
    --setenv LANG C.UTF-8 \
    --setenv RUSTUP_HOME "${RUSTUP_HOME:-$HOME/.rustup}" \
    --setenv RUSTUP_AUTO_INSTALL 0 \
    --setenv CARGO_HOME "$scratch/cargo-home" \
    --setenv CARGO_TARGET_DIR "$scratch/target" \
    --setenv CARGO_NET_OFFLINE true \
    -- "$@"
}

contain_available() {
  local probe rc=0
  command -v bwrap >/dev/null 2>&1 || return 1
  probe=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/judge-contain-probe.XXXXXX") || return 1
  contain "$probe" "$probe" -- true >/dev/null 2>&1 || rc=$?
  rm -rf "$probe"
  return "$rc"
}
