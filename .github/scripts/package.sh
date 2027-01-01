#!/bin/sh
# Makes the files of a release: package.sh BINARIES OUTPUT
#
# BINARIES has one `powercrew-<target>/powercrew` for each target. OUTPUT gets one archive for each, with the program
# and every licence notice that has to go with it, and the checksums. Needs cargo-about in PATH and GNU tar.
set -eu

mkdir -p "$2"
binaries=$(cd "$1" && pwd)
output=$(cd "$2" && pwd)
cd "$(dirname "$0")/../.."
inside=$(mktemp -d)
trap 'rm -rf "$inside"' EXIT

cp LICENSE NOTICE THIRD_PARTY_NOTICES.md "$inside"
cargo about generate --locked --fail --output-file "$inside/CRATE_LICENSES.txt" about.hbs
# The standard library is inside every Rust program too, and the compiler brings its notices.
cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" "$inside/RUST_LIBRARY_LICENSES.html"
chmod 644 "$inside"/*

time=$(git log -1 --format=%ct)
for folder in "$binaries"/powercrew-*; do
    cp "$folder/powercrew" "$inside/powercrew"
    chmod 755 "$inside/powercrew"
    tar --owner=0 --group=0 --numeric-owner --mtime="@$time" -czf "$output/${folder##*/}.tar.gz" -C "$inside" \
        powercrew LICENSE NOTICE THIRD_PARTY_NOTICES.md CRATE_LICENSES.txt RUST_LIBRARY_LICENSES.html
done
cd "$output"
sha256sum powercrew-*.tar.gz >SHA256SUMS
