#!/bin/sh
# Managed by orcxide: changes are written over. `hook from AGENT EVENT`, as the hooks and plugins of orcxide run it,
# says the event to the terminal of the connection, in a title that is not shown.
[ "$1 $2" = "hook from" ] && [ -n "$SSH_TTY" ] && [ -w "$SSH_TTY" ] || exit 0
# The agent of a terminal that runs another one inside is the only one that is heard.
[ -z "$ORCXIDE_AGENT" ] || [ "$ORCXIDE_AGENT" = "$3" ] || exit 0
umask 077
t=$(mktemp "${TMPDIR:-/tmp}/orcxide-hook.XXXXXX") || exit 0
trap 'rm -f "$t" "$t.said"' EXIT
if [ -n "$JCODE_HOOK_PAYLOAD" ]; then printf %s "$JCODE_HOOK_PAYLOAD"; else cat; fi > "$t"
# Too long for a title: only what names the conversation and the tool.
if [ "$(($(wc -c < "$t")))" -gt 48000 ]; then
  s=
  for k in session_id sessionId conversation_id conversationId transcript_path session_file hook_event_name tool_name; do
    v=$(sed -n 's/.*"'"$k"'"[[:space:]]*:[[:space:]]*"\([^"\\]*\)".*/\1/p' "$t" | tail -n 1)
    [ -z "$v" ] || s="$s${s:+,}\"$k\":\"$v\""
  done
  printf '{%s}' "$s" > "$t"
fi
{ printf '\033]0;orcxide-hook:%s:%s:' "$3" "$4"; base64 < "$t" | tr -d '\n'; printf '\007'; } > "$t.said"
# Written at once, so that what the agent draws does not come in between.
cat "$t.said" > "$SSH_TTY"
