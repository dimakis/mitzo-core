# Judge containment. Sourced by judge/run.sh and judge/contain-selftest.sh;
# defines functions only.
#
# contain SCRATCH WORKDIR [READ_ONLY_PATH...] -- COMMAND...
#   Runs COMMAND in WORKDIR inside a bubblewrap sandbox on Linux:
#   - the root is a fresh tmpfs, remounted read-only once the mounts below are
#     in place, so neither it nor the parent directories bubblewrap creates for
#     the mounts can be written. Only the system's programs, libraries and
#     headers (contain_usr, and the /bin, /sbin and /lib links into /usr), the
#     few /etc entries
#     a build needs (contain_etc), the Rust toolchain (contain_roots) and each
#     READ_ONLY_PATH are mounted, all read-only. Nothing else is there: no
#     /run, /var, /tmp, /sys, /home or the rest of /etc, so no host Unix
#     socket (the Docker socket among them) can be reached. A read-only mount
#     does not stop connect() on a socket or a write to a FIFO, so the mounted
#     roots must hold neither; the self-test checks that;
#   - SCRATCH is the only writable directory (HOME and TMPDIR point into it).
#     The other writable mounts are explicit and bounded: /proc (the
#     sandbox's own processes; /proc/sys is read-only) and /dev/pts (a private
#     pseudo-terminal instance). /dev itself, /dev/shm included, is read-only;
#   - no network: only a loopback interface in a new network namespace, which
#     also isolates abstract Unix sockets;
#   - new user, PID, IPC, UTS and cgroup namespaces: no process outside the
#     sandbox can be seen, signalled or traced, every process in it dies with
#     it, and no further user namespace can be created inside it, so the
#     read-only mounts cannot be undone;
#   - an empty environment apart from the variables set below, so no token or
#     secret of the job reaches the code under test, not even through another
#     sandbox process's /proc/PID/environ; no file descriptor but standard
#     input, output and error is inherited;
#   - all capabilities dropped, no_new_privs (a setuid program gains nothing),
#     a new session (no terminal injection), and the sandbox dies with its
#     parent.
#   WORKDIR must be SCRATCH or one of the READ_ONLY_PATHs. The exit status is
#   COMMAND's. RUSTUP_TOOLCHAIN is passed in when CONTAIN_TOOLCHAIN is set.
#   Everything outside the sandbox (building the judge's runner, running it,
#   and computing the verdict) stays outside.
#
# contain_roots
#   Prints the read-only roots every sandbox gets, one per line.
#
# contain_available
#   Succeeds when bubblewrap is installed and can create the sandbox here.

contain_roots() {
  contain_usr
  printf '%s\n' "${RUSTUP_HOME:-$HOME/.rustup}" "${CARGO_HOME:-$HOME/.cargo}/bin"
  contain_etc
}

# The parts of /usr a build needs: programs, libraries (the C toolchain and
# Python's among them) and headers. Not /usr/share or /usr/local, which on a
# hosted runner hold large unrelated tool installations.
contain_usr() {
  local dir
  for dir in bin sbin lib lib32 lib64 libx32 libexec include; do
    if [[ -d /usr/$dir && ! -L /usr/$dir ]]; then
      printf '/usr/%s\n' "$dir"
    fi
  done
}

# The /etc entries a build needs: the C toolchain's alternatives links (cc is
# /etc/alternatives/cc on Ubuntu), the dynamic loader's configuration, and the
# user and group names. Nothing else of /etc is visible.
contain_etc() {
  local entry
  for entry in alternatives ld.so.cache ld.so.conf ld.so.conf.d passwd group nsswitch.conf; do
    printf '/etc/%s\n' "$entry"
  done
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
  local -a env=(
    --clearenv
    --setenv PATH "$PATH"
    --setenv HOME "$scratch/home"
    --setenv TMPDIR "$scratch/tmp"
    --setenv LANG C.UTF-8
    --setenv RUSTUP_HOME "${RUSTUP_HOME:-$HOME/.rustup}"
    --setenv RUSTUP_AUTO_INSTALL 0
    --setenv CARGO_HOME "$scratch/cargo-home"
    --setenv CARGO_TARGET_DIR "$scratch/target"
    --setenv CARGO_NET_OFFLINE true
  )
  if [[ -n "${CONTAIN_TOOLCHAIN:-}" ]]; then
    env+=(--setenv RUSTUP_TOOLCHAIN "$CONTAIN_TOOLCHAIN")
  fi
  # bubblewrap passes on every open file descriptor, so all but 0, 1 and 2
  # are closed first. It is also started with an empty environment: its own
  # processes, its init process (PID 1 in the sandbox) among them, keep their
  # original environment block, which /proc/PID/environ shows, even after
  # --clearenv. The sandbox's environment comes only from --setenv below.
  python3 -I -c '
import os, shutil, sys
os.closerange(3, os.sysconf("SC_OPEN_MAX"))
path = shutil.which("bwrap")
if path is None:
    sys.exit("contain: bwrap is not installed")
os.execve(path, ["bwrap"] + sys.argv[1:], {})
' "${args[@]}" \
    --dev /dev \
    --remount-ro /dev \
    --proc /proc \
    --bind "$scratch" "$scratch" \
    --remount-ro / \
    --chdir "$workdir" \
    "${env[@]}" \
    -- "$@"
}

contain_available() {
  local probe rc=0
  command -v bwrap >/dev/null 2>&1 || return 1
  command -v python3 >/dev/null 2>&1 || return 1
  probe=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/judge-contain-probe.XXXXXX") || return 1
  contain "$probe" "$probe" -- true >/dev/null 2>&1 || rc=$?
  rm -rf "$probe"
  return "$rc"
}
