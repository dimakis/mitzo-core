# Judge containment. Sourced by judge/run.sh and judge/contain-selftest.sh;
# defines functions only.
#
# contain SCRATCH WORKDIR COMMAND...
#   Runs COMMAND in WORKDIR inside a bubblewrap sandbox on Linux:
#   - the whole filesystem is visible read-only, so the judge's tree, its
#     runner and anything the verdict is computed from cannot be changed;
#   - SCRATCH is the only writable path (HOME and TMPDIR point into it);
#   - no network: only a loopback interface in a new network namespace;
#   - new user, PID, IPC, UTS and cgroup namespaces: no process outside the
#     sandbox can be seen or signalled, and no further user namespace can be
#     created inside it, so the read-only mounts cannot be undone;
#   - an empty environment apart from the variables set below, so no token or
#     secret of the job reaches the code under test;
#   - all capabilities dropped, a new session (no terminal injection), and the
#     sandbox dies with its parent.
#   The exit status is COMMAND's. Everything outside the sandbox (building the
#   judge's runner, running it, and computing the verdict) stays outside.
#
# contain_available
#   Succeeds when bubblewrap is installed and can create the sandbox here.

contain_available() {
  command -v bwrap >/dev/null 2>&1 || return 1
  bwrap --unshare-all --unshare-user --disable-userns --die-with-parent \
    --ro-bind / / --dev /dev --proc /proc true >/dev/null 2>&1
}

contain() {
  local scratch=$1 workdir=$2
  shift 2
  if [[ ! -d "$scratch" || ! -d "$workdir" ]]; then
    echo "contain: scratch $scratch or working directory $workdir is missing" >&2
    return 2
  fi
  mkdir -p "$scratch/home" "$scratch/tmp"
  bwrap \
    --unshare-all --unshare-user --disable-userns \
    --die-with-parent --new-session --cap-drop ALL \
    --ro-bind / / \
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
