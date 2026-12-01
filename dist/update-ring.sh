#!/usr/bin/env bash
# Build & install bringd + bring CLI and safely restart the systemd user service;
# also bring-moon (the desktop Moon) when it is installed on this computer.
#
# Usage:
#   ./dist/update-ring.sh [--pull] [--force] [--no-wait] [--no-backup] [--no-moon]
#
#   Waits (checking every 30 s) while uploads are in progress.
#   --pull       Run `git pull --ff-only` in the repository before building.
#   --force      Restart bringd even if uploads are currently in progress.
#   --no-wait    Stop instead of waiting while uploads are in progress.
#   --no-backup  Skip the copy of ring.db made before the restart (the new
#                bringd may migrate it; the 3 newest copies are kept).
#   --no-moon    Leave bring-moon alone even if it is installed.

set -euo pipefail

PULL=0
FORCE=0
NO_WAIT=0
BACKUP=1
MOON=1

for arg in "$@"; do
    case "$arg" in
        --pull)  PULL=1 ;;
        --force) FORCE=1 ;;
        --no-wait) NO_WAIT=1 ;;
        --no-backup) BACKUP=0 ;;
        --no-moon) MOON=0 ;;
        -h|--help)
            sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "Unknown option: $arg (use --help)" >&2
            exit 2
            ;;
    esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
UNIT_SRC="$REPO_ROOT/dist/systemd/bringd.service"
UNIT_DST="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/bringd.service"

check_uploads() {
    [ "$FORCE" -eq 1 ] && return 0
    command -v bring >/dev/null 2>&1 || return 0
    local status_out uploads waited=0
    while :; do
        status_out="$(bring status 2>/dev/null || true)"
        uploads="$(printf '%s\n' "$status_out" | awk '/^Uploads[[:space:]]+/ { print $2; exit }')"
        if [ -n "${uploads:-}" ] && [ "$uploads" -gt 0 ] 2>/dev/null; then
            if [ "$NO_WAIT" -eq 1 ]; then
                echo "bringd has $uploads upload(s) in progress; refusing to restart (or use --force)." >&2
                return 1
            fi
            echo "bringd has $uploads upload(s) in progress; waiting (${waited}s, Ctrl+C to stop, --force to skip)..." >&2
            sleep 30
            waited=$((waited + 30))
        else
            return 0
        fi
    done
}

if [ "$PULL" -eq 1 ]; then
    echo "==> Pulling latest changes..."
    git -C "$REPO_ROOT" pull --ff-only
fi

check_uploads

echo "==> Installing bringd and bring-cli..."
cargo install --path "$REPO_ROOT/crates/bringd" --locked
cargo install --path "$REPO_ROOT/crates/bring-cli" --locked

if [ ! -f "$UNIT_DST" ] || ! cmp -s "$UNIT_SRC" "$UNIT_DST"; then
    echo "==> Updating $UNIT_DST..."
    install -Dm644 "$UNIT_SRC" "$UNIT_DST"
    systemctl --user daemon-reload
fi

check_uploads

# Where bringd keeps ring.db: `data_dir` from its config, else the default.
ring_db() {
    local cfg="${XDG_CONFIG_HOME:-$HOME/.config}/bring/bringd.toml" dir=""
    if [ -f "$cfg" ]; then
        dir="$(sed -nE 's/^[[:space:]]*data_dir[[:space:]]*=[[:space:]]*"([^"]*)".*/\1/p' "$cfg" | head -n1)"
    fi
    dir="${dir:-${XDG_DATA_HOME:-$HOME/.local/share}/bring}"
    case "$dir" in "~"|"~/"*) dir="$HOME${dir#\~}" ;; esac
    printf '%s/ring.db\n' "$dir"
}

# A consistent copy of ring.db before the new bringd opens (and maybe
# migrates) it. A plain `cp` of a database in use can copy a torn file, so:
# SQLite's own backup while bringd runs, or, without sqlite3, a copy of the
# files while bringd is stopped.
backup_db() {
    [ "$BACKUP" -eq 1 ] || return 0
    local db out
    db="$(ring_db)"
    [ -f "$db" ] || { echo "==> No $db yet; nothing to back up."; return 0; }
    out="$db.bak-$(date +%Y%m%d-%H%M%S)"
    echo "==> Backing up $db -> $out..."
    if command -v sqlite3 >/dev/null 2>&1; then
        sqlite3 "$db" ".timeout 10000" ".backup '$out'"
    else
        # Started again by the restart below.
        systemctl --user stop bringd.service 2>/dev/null || true
        cp -p "$db" "$out"
        for ext in -wal -shm; do
            if [ -f "$db$ext" ]; then cp -p "$db$ext" "$out$ext"; fi
        done
    fi
    # Keep the newest three.
    ls -1t "$db".bak-* 2>/dev/null | grep -vE -- '-(wal|shm)$' | tail -n +4 | while read -r old; do
        rm -f -- "$old" "$old-wal" "$old-shm"
    done || true
}
backup_db

echo "==> Restarting bringd.service..."
if systemctl --user is-enabled bringd.service >/dev/null 2>&1; then
    systemctl --user restart bringd.service
else
    systemctl --user enable --now bringd.service
fi

# Wait briefly for control socket readiness.
for _ in 1 2 3 4 5 6 7 8 9 10; do
    if bring status >/dev/null 2>&1; then
        break
    fi
    sleep 0.2
done

echo "==> Status:"
bring status
echo
bring devices

# The desktop Moon, when this computer has one: the same binary version as
# the Ring (its page and engine change with it), restarted if it runs.
MOON_UNIT="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/bring-moon.service"
if [ "$MOON" -eq 1 ] && { [ -x "$HOME/.cargo/bin/bring-moon" ] || [ -f "$MOON_UNIT" ]; }; then
    echo
    echo "==> Installing bring-moon..."
    cargo install --path "$REPO_ROOT/crates/bring-moon" --locked
    moon_db="${XDG_DATA_HOME:-$HOME/.local/share}/bring-moon/moon.db"
    if [ "$BACKUP" -eq 1 ] && [ -f "$moon_db" ] && command -v sqlite3 >/dev/null 2>&1; then
        echo "==> Backing up $moon_db..."
        sqlite3 "$moon_db" ".timeout 10000" ".backup '$moon_db.bak-$(date +%Y%m%d-%H%M%S)'"
        ls -1t "$moon_db".bak-* 2>/dev/null | tail -n +4 | xargs -r rm -f -- || true
    fi
    if systemctl --user is-active bring-moon.service >/dev/null 2>&1; then
        # An upload cut short resumes where it stopped.
        echo "==> Restarting bring-moon.service..."
        systemctl --user restart bring-moon.service
    else
        echo "==> bring-moon is not running as a service; restart it yourself if it runs."
    fi
fi
