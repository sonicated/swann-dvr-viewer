#!/usr/bin/env bash
# Fails if captures, footage, credentials or env files are tracked/staged.
# Usage: scripts/check-no-sensitive-files.sh [--staged]   (default: all tracked + staged files)
set -euo pipefail
if [ "${1:-}" = "--staged" ]; then
  files=$(git diff --cached --name-only --diff-filter=ACMR)
else
  files=$( { git ls-files; git diff --cached --name-only --diff-filter=ACMR; } | sort -u)
fi
bad=$(printf '%s\n' "$files" | grep -Ei '(^|/)captures/|\.(pcap|pcapng|har|dav|h264|h265|mp4|avi|mkv)$|(^|/)\.env($|\.)|\.local\.toml$' || true)
if [ -n "$bad" ]; then
  echo "ERROR: sensitive/private files must not be committed:" >&2
  echo "$bad" >&2
  exit 1
fi
echo "ok: no sensitive files tracked"
