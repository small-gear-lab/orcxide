# Keeps an agent waiting for the setup of its workspace. It and what it says follow Orca
# (https://github.com/stablyai/orca), commit ac959917b: src/shared/agent-launch/startup/setup-agent-sequencing.ts
# Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
#
# Run as `bash -c "$(cat setup-wait.sh)" orcxide <marker> <program> <arguments>`.
# A shell stays where the agent does not start.
marker=$1; shift
deadline=$((SECONDS + 7200))
echo 'Waiting for setup to finish before starting agent...' >&2
while :; do
  if [ -f "$marker" ]; then
    status=$(cat "$marker")
    if [ "$status" = 0 ]; then echo 'Setup finished; starting agent.' >&2; exec "$@"; fi
    echo "Setup failed (exit ${status:-1}); skipping agent startup. See the Setup terminal for details." >&2
    exec "${SHELL:-sh}"
  fi
  if [ "$SECONDS" -ge "$deadline" ]; then
    echo 'Timed out waiting for setup before starting agent.' >&2
    exec "${SHELL:-sh}"
  fi
  sleep 1
done
