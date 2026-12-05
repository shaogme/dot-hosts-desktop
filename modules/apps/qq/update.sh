#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
NPINS_DIR="$SCRIPT_DIR/npins"
RELEASES_API="https://api.github.com/repos/shaogme/qq-linux-pkgs/releases/latest"

run_npins() {
    if command -v npins &>/dev/null; then
        npins "$@"
    elif command -v nix &>/dev/null; then
        nix shell nixpkgs#npins -c npins "$@"
    else
        echo "Error: npins or nix command not found." >&2
        exit 1
    fi
}

DRY_RUN=0
for arg in "$@"; do
    if [[ "$arg" == "-n" || "$arg" == "--dry-run" ]]; then
        DRY_RUN=1
    fi
done

CURL_ARGS=(-fsSL)
if [ -n "${GITHUB_TOKEN:-}" ]; then
    CURL_ARGS+=(-H "Authorization: Bearer $GITHUB_TOKEN")
fi

RELEASE_JSON=$(curl "${CURL_ARGS[@]}" "$RELEASES_API" || true)
if [ -z "$RELEASE_JSON" ]; then
    echo "Warning: [qq] Failed to fetch GitHub latest release, skipping."
    exit 0
fi

if command -v jq &>/dev/null; then
    LATEST_TAG=$(jq -r '.tag_name // empty' <<<"$RELEASE_JSON")
    NEW_URL_X86=$(jq -r '[.assets[]? | select(.name | test("^QQ_[0-9.]+_x86_64_deb\\.deb$")) | .browser_download_url] | first // empty' <<<"$RELEASE_JSON")
    NEW_URL_ARM=$(jq -r '[.assets[]? | select(.name | test("^QQ_[0-9.]+_arm64_deb\\.deb$")) | .browser_download_url] | first // empty' <<<"$RELEASE_JSON")
elif command -v python3 &>/dev/null; then
    PARSED=$(python3 -c '
import json, re, sys
try:
    release = json.loads(sys.argv[1])
    tag = release.get("tag_name", "")
    urls = {"x86": "", "arm": ""}
    for asset in release.get("assets", []):
        name = asset.get("name", "")
        if re.fullmatch(r"QQ_[0-9.]+_x86_64_deb\.deb", name):
            urls["x86"] = asset.get("browser_download_url", "")
        elif re.fullmatch(r"QQ_[0-9.]+_arm64_deb\.deb", name):
            urls["arm"] = asset.get("browser_download_url", "")
    print("{}\t{}\t{}".format(tag, urls["x86"], urls["arm"]))
except Exception:
    pass
' "$RELEASE_JSON" 2>/dev/null || true)
    IFS=$'\t' read -r LATEST_TAG NEW_URL_X86 NEW_URL_ARM <<<"$PARSED"
else
    echo "Error: jq or python3 is required to parse GitHub release metadata." >&2
    exit 1
fi

if [ -z "$NEW_URL_X86" ] || [ -z "$NEW_URL_ARM" ]; then
    echo "Warning: [qq] Could not find x86_64 and arm64 deb packages in the latest release, skipping."
    exit 0
fi

CURRENT_URL_X86=""
CURRENT_URL_ARM=""
if [ -f "$NPINS_DIR/sources.json" ]; then
    if command -v jq &>/dev/null; then
        CURRENT_URL_X86=$(jq -r '.pins["qq-x86_64"].url // empty' "$NPINS_DIR/sources.json" 2>/dev/null || true)
        CURRENT_URL_ARM=$(jq -r '.pins["qq-aarch64"].url // empty' "$NPINS_DIR/sources.json" 2>/dev/null || true)
    elif command -v python3 &>/dev/null; then
        CURRENT_URLS=$(python3 - "$NPINS_DIR/sources.json" <<'PY'
import json, sys
try:
    pins = json.load(open(sys.argv[1])).get("pins", {})
    print(f"{pins.get('qq-x86_64', {}).get('url', '')}\t{pins.get('qq-aarch64', {}).get('url', '')}")
except Exception:
    pass
PY
        )
        IFS=$'\t' read -r CURRENT_URL_X86 CURRENT_URL_ARM <<<"$CURRENT_URLS"
    fi
fi

if [ "$CURRENT_URL_X86" = "$NEW_URL_X86" ] && [ "$CURRENT_URL_ARM" = "$NEW_URL_ARM" ]; then
    echo "[qq] Up to date: ${LATEST_TAG:-latest} (x86_64 & aarch64)"
    exit 0
fi

echo "[qq] New release detected: ${LATEST_TAG:-unknown}"
for url in "$NEW_URL_X86" "$NEW_URL_ARM"; do
    HTTP_CODE=$(curl -sSIL -o /dev/null -w "%{http_code}" -A "Mozilla/5.0" "$url" || true)
    if [[ "$HTTP_CODE" != "200" && "$HTTP_CODE" != "302" ]]; then
        echo "Warning: [qq] Target URL returned HTTP ${HTTP_CODE:-unknown}, skipping update: $url"
        exit 0
    fi
done

if [ "$DRY_RUN" -eq 1 ]; then
    if [ "$CURRENT_URL_X86" != "$NEW_URL_X86" ]; then
        echo "[qq] (dry-run) Would update qq-x86_64 to: $NEW_URL_X86"
    fi
    if [ "$CURRENT_URL_ARM" != "$NEW_URL_ARM" ]; then
        echo "[qq] (dry-run) Would update qq-aarch64 to: $NEW_URL_ARM"
    fi
else
    if [ "$CURRENT_URL_X86" != "$NEW_URL_X86" ]; then
        echo "[qq] Updating npins qq-x86_64 to: $NEW_URL_X86"
        run_npins -d "$NPINS_DIR" add url --name qq-x86_64 "$NEW_URL_X86"
    fi
    if [ "$CURRENT_URL_ARM" != "$NEW_URL_ARM" ]; then
        echo "[qq] Updating npins qq-aarch64 to: $NEW_URL_ARM"
        run_npins -d "$NPINS_DIR" add url --name qq-aarch64 "$NEW_URL_ARM"
    fi
fi
