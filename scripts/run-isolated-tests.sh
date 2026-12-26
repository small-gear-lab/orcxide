#!/bin/sh
# Run a test binary with a home, a runtime directory and a shell that are not those of whoever runs it, so that
# no test reaches their daemon, list of repositories, settings or shell. `cargo run` is left as it is.
#
#   scripts/run-isolated-tests.sh PROGRAM [ARGS...]     cargo calls it so: .cargo/config.toml

# A test binary has a hash of 16 digits after its name, and the doctests are called rust_out.
hex='[0-9a-f][0-9a-f][0-9a-f][0-9a-f]'
case ${1##*/} in
*-$hex$hex$hex$hex | rust_out) ;;
*) exec "$@" ;;
esac

root=$(mktemp -d "${TMPDIR:-/tmp}/orcxide-test.XXXXXX") || exit 1
# A browser that a test started stays running after it: it is meant to be found again. Stop what still names the
# directory, or each run leaves one behind.
sweep() {
    pkill -KILL -f -- "$root/"
    rm -rf "$root"
}
trap sweep EXIT
trap 'exit 130' HUP INT TERM
mkdir -m 700 "$root/home" "$root/run" || exit 1

# What would point back to the places, the desktop or the accounts of the user.
for name in $(env | sed -n 's/^\(ORCXIDE_[A-Z_]*\)=.*/\1/p'); do
    unset "$name"
done
unset XDG_CONFIG_HOME XDG_DATA_HOME XDG_STATE_HOME XDG_CACHE_HOME CODEX_HOME CLAUDE_CONFIG_DIR \
    GIT_DIR GIT_CONFIG_GLOBAL ZDOTDIR BASH_ENV ENV SSH_AUTH_SOCK DBUS_SESSION_BUS_ADDRESS \
    WAYLAND_DISPLAY DISPLAY SWAYSOCK HYPRLAND_INSTANCE_SIGNATURE \
    GH_TOKEN GITHUB_TOKEN LINEAR_API_KEY JIRA_API_TOKEN

HOME=$root/home XDG_RUNTIME_DIR=$root/run SHELL=/bin/sh GIT_CONFIG_NOSYSTEM=1 "$@"
