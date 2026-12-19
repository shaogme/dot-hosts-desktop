#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
dry=0
for arg in "$@"; do
  case "$arg" in -n|--dry-run) dry=1 ;; esac
done
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
base=https://persistent.oaistatic.com/codex-app-prod/linux
fingerprint=3BFA0E4AE8B8CC16A2D9BA684A3B4A566C4660E4
download() {
  curl --proto '=https' --proto-redir '=https' --connect-timeout 15 -fsSL "$1" -o "$tmp/$2"
}
unavailable() {
  echo 'Warning: ChatGPT release unavailable, keeping current pin.' >&2
  exit 0
}
download "$base/install-arch.sh" installer || unavailable
# Treat the installer strictly as data. A key rotation needs manual review.
versions=$(sed -nE 's/^versions=\(([0-9. ]+)\)$/\1/p' "$tmp/installer")
[[ -n $versions ]] || unavailable
if command -v jq >/dev/null; then
  current=$(jq -r '.pins.chatgpt.url // empty' npins/sources.json)
else
  current=$(python3 -c 'import json; print(json.load(open("npins/sources.json"))["pins"].get("chatgpt", {}).get("url", ""))')
fi
for version in $versions; do
  [[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || exit 1
  repo="$base/arch/$version"
  file="chatgpt-bin-$version-1-x86_64.pkg.tar.zst"
  url="$repo/x86_64/$file"
  if [[ $url == "$current" ]]; then
    echo "ChatGPT $version $url (unchanged)"
    exit 0
  fi
  if [[ $current =~ /arch/([0-9.]+)/ ]]; then
    previous=${BASH_REMATCH[1]}
    [[ $(printf '%s\n' "$version" "$previous" | sort -V | tail -1) == "$version" ]] || continue
  fi
  status=$(curl --proto '=https' -sI --connect-timeout 15 -o /dev/null -w '%{http_code}' "$url") || continue
  [[ $status == 200 || $status == 302 ]] || continue
  download "$repo/repository-signing-key.gpg" key || continue
  download "$url.sig" package.sig || continue
  download "$repo/x86_64/openai-chatgpt.db" db || continue
  download "$repo/x86_64/openai-chatgpt.db.sig" db.sig || continue
  echo "ChatGPT $version $url"
  if ((dry)); then exit 0; fi

  gpg_cmd=(gpg)
  command -v gpg >/dev/null || gpg_cmd=(nix shell nixpkgs#gnupg -c gpg)
  export GNUPGHOME="$tmp/gnupg"
  mkdir -m700 "$GNUPGHOME"
  verify() { "${gpg_cmd[@]}" --batch --no-auto-key-retrieve --no-auto-key-import "$@"; }
  actual=$(verify --with-colons --show-keys "$tmp/key" |
    awk -F: '$1=="pub"{primary=1} $1=="fpr" && primary{print $10;primary=0}')
  [[ $actual == "$fingerprint" ]] || { echo 'Unexpected ChatGPT signing key' >&2; exit 1; }
  verify --import "$tmp/key"
  verify --verify "$tmp/db.sig" "$tmp/db"
  expected=$(tar -xOf "$tmp/db" "chatgpt-bin-$version-1/desc" |
    awk '/^%SHA256SUM%$/{getline; print}')
  [[ $expected =~ ^[a-f0-9]{64}$ ]] || exit 1

  # Stage the new pin, then verify the exact bytes returned by npins.
  pins=(npins)
  command -v npins >/dev/null || pins=(nix shell nixpkgs#npins -c npins)
  stage() { "${pins[@]}" -d "$tmp/npins" "$@"; }
  cp -R npins "$tmp/"
  # Keep this pin frozen because its hash was authenticated against signed metadata.
  stage add url --frozen --name chatgpt "$url" || unavailable
  archive=$(stage get-path chatgpt) || unavailable
  printf '%s  %s\n' "$expected" "$archive" | sha256sum -c -
  verify --verify "$tmp/package.sig" "$archive"
  mv "$tmp/npins/sources.json" npins/sources.json
  exit 0
done
unavailable
