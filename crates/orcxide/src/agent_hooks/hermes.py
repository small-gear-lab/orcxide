# Managed by orcxide: changes are written over. Tells orcxide what Hermes does.
# The events follow Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
#   src/main/hermes/hermes-managed-plugin-source.ts
# Copyright (c) 2026 Lovecast Inc. MIT License.
import os
import subprocess

EVENTS = (
    "on_session_start",
    "pre_llm_call",
    "post_llm_call",
    "pre_tool_call",
    "post_tool_call",
    "pre_approval_request",
    "post_approval_response",
    "on_session_end",
    "on_session_finalize",
    "on_session_reset",
)


def _say(event):
    def hook(*args, **kwargs):
        program = os.environ.get("ORCXIDE_CLI")
        if not program or not os.environ.get("ORCXIDE_STATUS"):
            return None
        try:
            subprocess.run(
                [program, "hook", "from", "hermes", event],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=5,
                check=False,
            )
        except Exception:
            # The agent goes on when orcxide cannot be told.
            pass
        return None

    return hook


def register(ctx):
    for event in EVENTS:
        ctx.register_hook(event, _say(event))
