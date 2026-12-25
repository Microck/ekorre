#!/usr/bin/env bash
# Runs the compiled programs of Ekorre together, against real proxy servers on this computer.
#
#   desktop   ekorre, ekorre-ui and ekorre-nmh with ekorred-dev, through five kinds of proxy
#   chromium  the built extension in Chromium, through ekorre-nmh and ekorred-dev
#   firefox   the same in Firefox
#
# Name some of them to run only those. `SHOTS=<folder>` keeps pictures of the window and the popup.
# `CHROMIUM` and `FIREFOX` name other browsers.
#
# ekorred-dev is the whole daemon on a platform that changes nothing, so this needs no privileges.
# scripts/test-netns.sh covers the firewall, the routes and the tunnel. Every program gets a home
# folder and a socket of its own, and none of them touches the ones of the person who runs this.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
parts=("$@")
if ((${#parts[@]} == 0)); then
  parts=(desktop chromium firefox)
fi

# NixOS keeps libraries out of the default path, and may not have Firefox.
window_libraries="${LD_LIBRARY_PATH:-}"
if [[ -e /etc/NIXOS ]]; then
  while read -r package; do
    window_libraries+="${window_libraries:+:}${package}/lib"
  done < <(nix build --no-link --print-out-paths \
    nixpkgs#libxcb nixpkgs#libx11 nixpkgs#libxkbcommon nixpkgs#wayland nixpkgs#fontconfig.lib)
  if [[ -z "${FIREFOX:-}" ]] && ! command -v firefox >/dev/null; then
    FIREFOX="$(nix build --no-link --print-out-paths nixpkgs#firefox-unwrapped)/bin/firefox"
  fi
fi
export CHROMIUM="${CHROMIUM:-chromium}" FIREFOX="${FIREFOX:-firefox}"
for tool in bun Xvfb "$CHROMIUM" "$FIREFOX"; do
  if ! command -v "$tool" >/dev/null; then
    echo "test-e2e: install ${tool}" >&2
    exit 1
  fi
done

cargo build --locked --quiet -p ekorre-cli -p ekorre-ui -p ekorre-nmh
cargo build --locked --quiet -p ekorred --example ekorred-dev --example e2e-lab
(cd extension && bun run --silent build)
EKORRE_PROGRAMS="$(realpath "${CARGO_TARGET_DIR:-target}")/debug"
export EKORRE_PROGRAMS
if [[ -n "${SHOTS:-}" ]]; then
  mkdir -p "$SHOTS"
  SHOTS="$(realpath "$SHOTS")"
  export SHOTS
fi

lab="$(mktemp -d)"
stop() {
  # shellcheck disable=SC2046  # one process ID for each word
  kill $(jobs -p) 2>/dev/null || true
  wait
  rm -rf "$lab"
}
trap stop EXIT

desktop() {
  local display
  mkfifo "$lab/display"
  # Opened for both directions, so that neither side waits for the other.
  exec 3<>"$lab/display"
  Xvfb -displayfd 3 -screen 0 1024x768x24 -nolisten tcp 2>"$lab/xvfb.log" &
  local server=$!
  read -r -t 20 display <&3
  mkdir "$lab/desktop"
  local result=0
  DISPLAY=":${display}" LD_LIBRARY_PATH="$window_libraries" \
    "$EKORRE_PROGRAMS/examples/e2e-lab" "$EKORRE_PROGRAMS" "$lab/desktop" || result=$?
  kill "$server"
  return "$result"
}
chromium() { bun run extension/test/browser/chromium.ts; }
firefox() { bun run extension/test/browser/firefox.ts; }

# They share nothing, so they run side by side.
declare -A jobs_by_part
for part in "${parts[@]}"; do
  case "$part" in
    desktop | chromium | firefox) ;;
    *)
      echo "test-e2e: there is no part ${part}" >&2
      exit 2
      ;;
  esac
  "$part" >"$lab/${part}.log" 2>&1 &
  jobs_by_part[$part]=$!
done

failed=()
for part in "${parts[@]}"; do
  wait "${jobs_by_part[$part]}" || failed+=("$part")
  echo "== ${part}"
  cat "$lab/${part}.log"
done
if ((${#failed[@]} > 0)); then
  echo "test-e2e: failed: ${failed[*]}" >&2
  exit 1
fi
echo "test-e2e: all checks passed"
