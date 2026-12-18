#!/usr/bin/env bash
# Prepares a GitHub-hosted Ubuntu runner for the judge's sandbox
# (judge/contain.sh). Run before any candidate code, from the trusted checkout
# in the Judge workflow and from the repository in CI, so CI exercises exactly
# what the Judge runs. Usage: prepare-judge-sandbox.sh
#
# - Installs bubblewrap.
# - Allows unprivileged user namespaces, which Ubuntu's AppArmor policy refuses
#   by default; the runner is ephemeral, and the sandbox forbids creating
#   another user namespace inside it.
# - Stops Docker and removes its socket nodes. The sandbox mounts no /run or
#   /var, so the socket is unreachable from it anyway; this is defence in
#   depth, since the runner user may use Docker as root. Docker is
#   socket-activated, and stopping the units can leave the socket file behind
#   with nothing listening, so the check is on the units and on whether
#   anything answers, not on the file.
set -euo pipefail

sudo apt-get update -q
sudo apt-get install -y -q --no-install-recommends bubblewrap
sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0

units=(docker.socket docker.service containerd.service)
sudo systemctl stop "${units[@]}" 2>/dev/null || true
for unit in "${units[@]}"; do
  if systemctl is-active --quiet "$unit"; then
    echo "::error::$unit is still active after stopping it" >&2
    exit 1
  fi
done
sudo rm -f /run/docker.sock /var/run/docker.sock
for sock in /run/docker.sock /var/run/docker.sock; do
  if [[ -e "$sock" ]] || curl --silent --max-time 3 --unix-socket "$sock" http://localhost/_ping >/dev/null 2>&1; then
    echo "::error::$sock is still present or answering after stopping Docker" >&2
    exit 1
  fi
done
echo "judge sandbox: bubblewrap installed, user namespaces allowed, Docker stopped"
