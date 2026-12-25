#!/usr/bin/env bash
# Put the built programs, their licences and the source into the release archives.
# Usage: package-release.sh <version, e.g. v0.2.0> <folder with pwn-term and pwn-term.exe> <output folder>
# Needs THIRD-PARTY-LICENSES.txt in the current folder, the root of the repository.
set -euo pipefail

name="pwn-term-$1"
built=$(realpath "$2")
mkdir -p "$3"
out=$(realpath "$3")
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

for platform in linux windows; do
  mkdir "$stage/$platform"
  install -m 644 LICENSE README.md THIRD-PARTY-LICENSES.txt assets/fonts/OFL.txt "$stage/$platform/"
done

mv "$stage/linux" "$stage/$name-linux-x86_64"
install -m 755 "$built/pwn-term" "$stage/$name-linux-x86_64/pwn-term"
tar --owner=0 --group=0 --numeric-owner -C "$stage" -czf "$out/$name-linux-x86_64.tar.gz" "$name-linux-x86_64"

cp "$built/pwn-term.exe" "$stage/windows/"
(cd "$stage/windows" && zip -q -X "$out/$name-windows-x86_64.zip" -- *)

git archive --format=zip --prefix="$name-source/" -o "$out/$name-source.zip" HEAD

cd "$out"
sha256sum -- *.tar.gz *.zip > SHA256SUMS.txt
cat SHA256SUMS.txt
