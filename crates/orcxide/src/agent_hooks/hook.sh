#!/bin/sh
# Managed by orcxide: changes are written over. It tells orcxide what the agent that runs it does, and does nothing
# outside of a terminal of orcxide.
# What some agents wait for comes first, so that they have it also when nothing else is done.
case "$1:$2" in
  gemini:* | copilot:* | cursor:*) printf '{}\n' ;;
  antigravity:Stop) printf '{"decision":""}\n' ;;
  antigravity:PreToolUse) ;;
  antigravity:*) printf '{}\n' ;;
esac
# A terminal whose agent was given hooks for the run has its status from those.
if [ -n "$ORCXIDE_STATUS" ] && [ -z "$ORCXIDE_HOOKS_GIVEN" ] && [ -x "$ORCXIDE_CLI" ]; then
  # An agent may take a failure of a hook as a refusal.
  "$ORCXIDE_CLI" hook from "$1" "$2" >/dev/null 2>&1
else
  cat >/dev/null 2>&1
fi
exit 0
