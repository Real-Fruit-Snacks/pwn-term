#!/usr/bin/env bash
# Try check-website.sh on pages that are right and pages that are not.
set -euo pipefail

check="$(dirname "$0")/check-website.sh"
page=$(mktemp)
trap 'rm -f "$page"' EXIT
failed=0

# try <passes|fails> <version> <text>: a page with every link to that version, and the text.
try() {
  local base="https://github.com/Real-Fruit-Snacks/pwn-term/releases/download/$2" result=passes
  printf '%s\n' "$base/pwn-term-$2-windows-x86_64.zip" "$base/pwn-term-$2-linux-x86_64.tar.gz" \
    "$base/pwn-term-$2-source.zip" "$base/SHA256SUMS.txt" "$3" >"$page"
  bash "$check" "$2" "$page" >/dev/null || result=fails
  if [[ "$result" != "$1" ]]; then
    echo "::error::A page for $2 with \"$3\" $result."
    failed=1
  fi
}

try passes v0.2.0 "Version 0.2.0. It needs glibc 2.35 and listens on 127.0.0.1, port 80."
try passes v0.2.0 "Run cd pwn-term-v0.2.0-linux-x86_64, or build in pwn-term-v0.2.0-source."
for old in 0.1.9 v0.1.9 0.2.1 0.2.0-rc.1 0.2.0-beta 0.2.0-rc 0.2.0-test 0.2.0-1 0.1.9-windows-x86_64.zip 0.2.0-beta-source.zip \
  0.1.9-linux-x86_64.tar.gz 0.2.0-windows-rc.1 pwn-term-v0.2.0-windows-rc.1-windows-x86_64.zip \
  pwn-term-v0.1.9-source.zip pwn-term-v0.2.0-beta-source.zip releases/download/v0.2.0-source/SHA256SUMS.txt; do
  try fails v0.2.0 "Version $old."
done
for version in v0.2.0-rc.1 v0.2.0-beta v0.2.0-rc.1-test v0.2.0-1 v0.2.0-rc.1-source.2 v0.2.0-rc.1-source; do
  try passes "$version" "Version ${version#v}, the first look at 0.2.0."
  try fails "$version" "Version 0.2.0-alpha."
done
try fails v0.2.0-rc.1-test "Version 0.2.0-rc.1."
try fails v0.2.0-rc.1 "Version 0.2.0-rc.1-test."

if bash "$check" v0.2.0 /dev/null >/dev/null; then
  echo "::error::A page without links passes."
  failed=1
fi

if [[ "$failed" != 0 ]]; then exit 1; fi
echo "check-website.sh tells right pages from wrong ones."
