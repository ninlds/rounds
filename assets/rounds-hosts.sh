#!/bin/sh
# Blocks and opens sites for Rounds by editing one marked block in the hosts file.
# Runs as root, so it takes only hostnames, checks each one, and touches nothing outside its block.
set -u
set -f
IFS=$(printf ' \t\n.')
IFS=${IFS%.}
PATH="/usr/sbin:/usr/bin:/sbin:/bin"
LC_ALL=C
export PATH LC_ALL
umask 022

HOSTS_FILE="/etc/hosts"
LOCK_FILE="/run/rounds-hosts.lock"
HELPER_PATH="/usr/local/libexec/rounds-hosts"
[ "$(uname -s)" = Darwin ] && HELPER_PATH="/Library/PrivilegedHelperTools/dev.rounds.hosts"
SUDOERS_PATH="/etc/sudoers.d/rounds"
START_MARKER="# >>> ROUNDS-START >>>"
END_MARKER="# <<< ROUNDS-END <<<"

fail() { echo "$1" >&2; exit 1; }

is_blocked() { grep -qxF "$START_MARKER" "$HOSTS_FILE" 2>/dev/null; }

# The hosts file without our block. A start marker counts only if the next marker is an end, so a
# damaged file loses nothing.
without_block() {
    awk -v s="$START_MARKER" -v e="$END_MARKER" '
        { line[NR] = $0 }
        END {
            for (i = NR; i >= 1; i--) {
                if (line[i] == s) { closed[i] = (after == e); after = s }
                if (line[i] == e) after = e
            }
            for (i = 1; i <= NR; i++) {
                if (!skip && line[i] == s && closed[i]) { skip = found = 1; continue }
                if (skip) { if (line[i] == e) skip = 0; continue }
                out[++n] = line[i]
            }
            if (found && n > 0 && out[n] == "") n--
            for (i = 1; i <= n; i++) print out[i]
        }' "$HOSTS_FILE"
}

check_host() {
    case "$1" in
        *[!a-z0-9.-]* | "" | *..* | .* | *. | -* | *- | localhost | *.localhost | *.local | *.localdomain)
            fail "invalid host" ;;
        *.*[a-z]*) ;;
        *) fail "invalid host" ;;
    esac
    [ "${#1}" -le 253 ] || fail "invalid host"
}

# Each change runs in a subshell, so its lock and temporary file go with it.
apply() (
    [ -f "$HOSTS_FILE" ] || fail "no hosts file"
    [ "$#" -le 512 ] || fail "too many sites"
    for h in "$@"; do check_host "$h"; done
    if command -v flock >/dev/null 2>&1; then
        # Only root may open it, or anyone could hold the lock.
        umask 077
        exec 9>"$LOCK_FILE" && chmod 600 "$LOCK_FILE" && flock -w 10 9 || fail "the hosts file is busy"
        umask 022
    fi
    tmp=$(mktemp "$HOSTS_FILE.rounds.XXXXXX") || fail "can't write next to the hosts file"
    trap 'rm -f "$tmp"' EXIT
    # First a plain copy, so the owner and permissions carry over.
    cp -p "$HOSTS_FILE" "$tmp" || fail "can't copy the hosts file"
    without_block >"$tmp" || fail "can't read the hosts file"
    if [ "$#" -gt 0 ]; then
        {
            [ -s "$tmp" ] && echo
            echo "$START_MARKER"
            for h in "$@"; do printf '0.0.0.0 %s\n:: %s\n' "$h" "$h"; done
            echo "$END_MARKER"
        } >>"$tmp" || fail "can't write the hosts file"
    fi
    # A symlink or a bind mount (NixOS, containers) can't be replaced, only written through.
    if [ -L "$HOSTS_FILE" ] || ! mv -f "$tmp" "$HOSTS_FILE" 2>/dev/null; then
        cat "$tmp" >"$HOSTS_FILE" || fail "can't write the hosts file"
    fi
    if command -v resolvectl >/dev/null 2>&1; then resolvectl flush-caches >/dev/null 2>&1; fi
    if command -v nscd >/dev/null 2>&1; then nscd -i hosts >/dev/null 2>&1; fi
    if command -v dscacheutil >/dev/null 2>&1; then dscacheutil -flushcache; killall -HUP mDNSResponder; fi >/dev/null 2>&1
    exit 0
)

# Stays open for one session. When the app goes away for any reason, the sites open again.
session() {
    trap 'apply; exit 0' HUP INT TERM
    # An answer nobody is there to read must not end this before the sites are open.
    trap '' PIPE
    echo ready
    # sudo leaves the password unread when it doesn't need one. It is not a command.
    while IFS= read -r line; do [ "$line" = begin ] && break; done
    while IFS= read -r line; do
        # shellcheck disable=SC2086
        set -- $line
        case "${1:-}" in
            block) shift; result=$(apply "$@" 2>&1) && echo ok || echo "error $result" ;;
            unblock) result=$(apply 2>&1) && echo ok || echo "error $result" ;;
            *) echo "error unknown command" ;;
        esac
    done
    if is_blocked; then apply; fi
}

case "${1:-}" in
    session) session ;;
    unblock) apply ;;
    uninstall)
        if is_blocked; then apply; fi
        rm -f "$SUDOERS_PATH" "$HELPER_PATH"
        ;;
    *) fail "usage: rounds-hosts session|unblock|uninstall" ;;
esac
