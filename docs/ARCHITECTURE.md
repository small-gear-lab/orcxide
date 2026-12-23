# Architecture

What is decided. Built so far: the daemon with its terminal sessions and the repositories, and the UI as its client. The CLI, and the
rest of the state in the daemon, are not.

## Processes

One program, `orcxide`, in three roles:

| Role | Started as | Holds |
| --- | --- | --- |
| Daemon | `orcxide daemon`, started by the others when none runs | PTYs, processes, the state of each screen; later worktrees, agent status, automations |
| UI | `orcxide` | windows, layout on screen, its own emulator for each terminal it shows |
| CLI | `orcxide <command>` | nothing: one request, one answer |

The UI, the CLI and later the remote and mobile servers reach the same state through the daemon. Closing the window
ends the UI only.

## Protocol

- A Unix socket, `$XDG_RUNTIME_DIR/orcxide/daemon.sock`, in a directory only the user can read.
- Frames: a length (`u32`, big endian), a kind (one byte), then the payload. Control messages are JSON; the bytes of a
  terminal are sent as they are, after the number of the session.
- A connection starts with a version number on both sides. A client does not talk to a daemon with another version of
  the protocol.
- The daemon forwards the bytes that a PTY writes, and each client feeds them to its own emulator, so that scrolling,
  selection and search need no round trip. To a client that attaches later, the daemon first sends what rebuilds its
  screen, history and modes from its own emulator.

## One daemon

The daemon takes an exclusive lock on `daemon.lock`, next to the socket, and holds it while it lives. Only the holder
of the lock removes or creates the socket. The kernel drops the lock when the process ends, however it ends, so nobody
has to guess from a process id or a timeout whether a daemon is alive.

## Crates

| Crate | Contents | May depend on |
| --- | --- | --- |
| `orcxide-terminal` | a process in a PTY and the state of its screen | |
| `orcxide-core` | repositories and worktrees | |
| `orcxide-protocol` | messages and frames, for daemon and clients | |
| `orcxide-daemon` | the daemon | core, terminal, protocol |
| `orcxide` | the program: the UI and the CLI | all |

A crate is added when there is something to put in it. Only `orcxide` depends on GPUI.
