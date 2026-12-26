#!/usr/bin/env bash
# Fail when the website doesn't offer a release, or still mentions another one.
# Usage: check-website.sh <version, e.g. v1.2.3> <page>
set -euo pipefail

version=$1
page=$2
base="https://github.com/Real-Fruit-Snacks/pwn-term/releases/download/$version"
failed=0

# The page links straight to the files of a release.
for file in "pwn-term-$version-windows-x86_64.zip" "pwn-term-$version-linux-x86_64.tar.gz" "pwn-term-$version-source.zip" SHA256SUMS.txt; do
  if ! grep -qF "$base/$file" "$page"; then
    echo "::error::$page has no link to $version/$file."
    failed=1
  fi
done

# Every number with exactly three parts is a version of pwn-term. An IP address has four.
# The -rc.1 of a pre-release belongs to the number, the end of one of the release's files or folders does not.
number=${version#v}
while IFS=: read -r line found; do
  found=$(sed -E 's/^pwn-term-v(.*)-(windows-x86_64(\.zip)?|linux-x86_64(\.tar\.gz)?|source(\.zip)?)$/\1/; s/^pwn-term-v//' <<<"$found")
  if [[ "$found" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-.*)?$ && "$found" != "$number" && "$found" != "${number%%-*}" ]]; then
    echo "::error file=$page,line=$line::$page still mentions $found on line $line. The release is $version."
    failed=1
  fi
done < <(grep -noE '(pwn-term-v)?[0-9]+(\.[0-9]+)+(-[0-9A-Za-z._-]*[0-9A-Za-z])?' "$page")

if [[ "$failed" != 0 ]]; then exit 1; fi
echo "$page offers $version and mentions no other version."
