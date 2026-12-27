#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

if command -v npins >/dev/null; then
    npins update "$@"
else
    nix shell nixpkgs#npins -c npins update "$@"
fi
for arg in "$@"; do
    case "$arg" in -n|--dry-run) exit 0 ;; esac
done

revision=$(jq -er '.pins["termfilechooser-rs"].revision' npins/sources.json)
if ! grep -Fq "termfilechooser-rs?branch=main#$revision" daemon/Cargo.lock; then
    cargo update --manifest-path daemon/Cargo.toml -p termfilechooser-backend --precise "$revision"
fi
