#!/usr/bin/env bash
# Fail when a Linux program needs a newer glibc than the one its users are promised.
# Usage: check-glibc.sh <program> <newest glibc allowed, e.g. 2.35>
set -euo pipefail

program=$1
allowed=$2

versions=$(readelf --version-info --wide "$program")
# GLIBC_ABI_* markers have no version number. The first one arrived with glibc 2.36.
needed=$(grep -o 'GLIBC_[0-9A-Z][0-9A-Za-z._]*' <<< "$versions" |
  sed 's/^GLIBC_ABI_.*/GLIBC_2.36/; s/^GLIBC_//' | sort -Vu | tail -n 1) || true

if [[ ! "$needed" =~ ^[0-9]+(\.[0-9]+)+$ ]]; then
  echo "::error::$program names no glibc version, so the check can't tell where it runs."
  exit 1
fi
if [[ "$(printf '%s\n' "$needed" "$allowed" | sort -V | tail -n 1)" != "$allowed" ]]; then
  echo "::error::$program needs glibc $needed. It must start on glibc $allowed."
  exit 1
fi
echo "$program needs glibc $needed or newer ($allowed is allowed)."
