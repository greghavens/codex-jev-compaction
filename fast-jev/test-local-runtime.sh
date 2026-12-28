#!/usr/bin/env bash
# Linux integration test. Run with the stock Codex daemon already listening.
set -euo pipefail
bin=${1:-codex-jev}
sock=$(readlink -f "${CODEX_HOME:-$HOME/.codex}/app-server-control/app-server-control.sock")
[[ -S "$sock" ]] || { echo 'Expected a running Codex daemon' >&2; exit 1; }
tm=(tmux -L "jev-test-$$")
trap '"${tm[@]}" kill-server 2>/dev/null || true' EXIT
"${tm[@]}" new-session -d -x 125 -y 36 "$bin" --yolo resume
pid=$("${tm[@]}" display-message -p '#{pane_pid}')
for attempt in {1..100}; do
    if "${tm[@]}" capture-pane -p | grep -q 'Resume a previous session'; then
        # Match both ends of the Unix connection by socket inode.
        ss -xnp | awk -v pid="pid=$pid," -v sock="$sock" '
          $5 == sock {peer[$8]=1; found=1}
          index($0,pid) {client[$6]=1; live=1}
          END {
            if (!found || !live) exit 2
            for (id in client) if (id in peer) exit 1
          }'
        echo 'PASS: resume uses the embedded runtime while the shared daemon is active'
        exit 0
    fi
    sleep .2
done
echo 'Resume picker did not open' >&2
exit 1
