#!/usr/bin/env bash
# Bundles release binaries, service definitions, GeoIP data, and required license notices into
# dist archives, and/or zips the built browser extensions.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "${ROOT}/Cargo.toml" | head -n 1)"
PLATFORM=""
OUT_DIR="${ROOT}/dist-release"
EXTENSIONS_ONLY=0
PROFILE_DIR="${ROOT}/target/release"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --platform)
      PLATFORM="$2"
      shift 2
      ;;
    --version)
      VERSION="$2"
      shift 2
      ;;
    --out)
      OUT_DIR="$2"
      shift 2
      ;;
    --profile-dir)
      PROFILE_DIR="$2"
      shift 2
      ;;
    --extensions-only)
      EXTENSIONS_ONLY=1
      shift
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

mkdir -p "$OUT_DIR"

zip_dir() {
  local src="$1"
  local dest="$2"
  rm -f "$dest"
  if command -v zip >/dev/null 2>&1; then
    (cd "$src" && zip -q -r "$dest" .)
  else
    python3 -c '
import os, sys, zipfile
src, dest = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(dest, "w", zipfile.ZIP_DEFLATED) as zf:
    for root, _, files in os.walk(src):
        for name in sorted(files):
            full = os.path.join(root, name)
            zf.write(full, os.path.relpath(full, src))
' "$src" "$dest"
  fi
}

if [[ "$EXTENSIONS_ONLY" -eq 1 ]]; then
  out_abs="$(cd "$OUT_DIR" && pwd)"
  for browser in chromium firefox; do
    src="${ROOT}/extension/dist/${browser}"
    if [[ ! -f "${src}/manifest.json" ]]; then
      echo "Missing built extension at ${src}; run (cd extension && bun run build) first." >&2
      exit 1
    fi
    if [[ "$browser" == "chromium" ]]; then
      dest_unpacked="${out_abs}/ekorre-extension-${VERSION}-chromium-unpacked.zip"
      zip_dir "$src" "$dest_unpacked"
      echo "Packaged ${dest_unpacked}"

      # Chrome Web Store rejects manifests containing a "key" field.
      cws_stage="$(mktemp -d)"
      cp -R "${src}/." "$cws_stage/"
      python3 - "$cws_stage/manifest.json" <<'PY'
import json, sys
path = sys.argv[1]
data = json.load(open(path, "r", encoding="utf-8"))
data.pop("key", None)
with open(path, "w", encoding="utf-8") as f:
    json.dump(data, f, indent=2)
    f.write("\n")
PY
      dest_cws="${out_abs}/ekorre-extension-${VERSION}-chromium-cws.zip"
      zip_dir "$cws_stage" "$dest_cws"
      rm -rf "$cws_stage"
      echo "Packaged ${dest_cws}"
    else
      dest="${out_abs}/ekorre-extension-${VERSION}-firefox.zip"
      zip_dir "$src" "$dest"
      echo "Packaged ${dest}"
    fi
  done
  exit 0
fi

if [[ -z "$PLATFORM" ]]; then
  os="$(uname -s | tr '[:upper:]' '[:lower:]')"
  arch="$(uname -m)"
  case "$arch" in
    aarch64|arm64) arch="arm64" ;;
    x86_64|amd64) arch="x86_64" ;;
  esac
  case "$os" in
    darwin) os="macos" ;;
  esac
  PLATFORM="${os}-${arch}"
fi

stage_parent="$(mktemp -d)"
trap 'rm -rf "$stage_parent"' EXIT

name="ekorre-${VERSION}-${PLATFORM}"
stage="${stage_parent}/${name}"
mkdir -p "${stage}/bin" "${stage}/licenses" "${stage}/packaging"

for bin in ekorred ekorre ekorre-nmh ekorre-ui; do
  if [[ ! -x "${PROFILE_DIR}/${bin}" ]]; then
    echo "Missing binary: ${PROFILE_DIR}/${bin}" >&2
    exit 1
  fi
  cp "${PROFILE_DIR}/${bin}" "${stage}/bin/"
done

geoip="${ROOT}/data/geoip/dbip-country-lite.mmdb"
if [[ ! -f "$geoip" ]]; then
  echo "Missing GeoIP database: ${geoip}; run scripts/fetch-geoip.sh first." >&2
  exit 1
fi
cp "$geoip" "${stage}/dbip-country-lite.mmdb"

case "$PLATFORM" in
  linux-*)
    cp "${ROOT}/packaging/linux/ekorred.service" "${stage}/packaging/"
    cp "${ROOT}/packaging/linux/ekorre-boot-block.service" "${stage}/packaging/"
    ;;
  macos-*)
    cp "${ROOT}/packaging/macos/com.ekorre.daemon.plist" "${stage}/packaging/"
    ;;
  *)
    echo "Unsupported Unix platform label: ${PLATFORM}" >&2
    exit 1
    ;;
esac

cp "${ROOT}/LICENSE" "${ROOT}/NOTICE.txt" "${ROOT}/README.md" "${stage}/"
cp "${ROOT}/packaging/README.md" "${stage}/packaging/README.md"
cp "${ROOT}/assets/fonts/schibsted-grotesk-OFL.txt" "${stage}/licenses/"
cp "${ROOT}/assets/fonts/commit-mono-OFL.txt" "${stage}/licenses/"
cp "${ROOT}/assets/flags/country-flag-icons-MIT.txt" "${stage}/licenses/"

archive="$(cd "$OUT_DIR" && pwd)/${name}.tar.gz"
tar -C "$stage_parent" -czf "$archive" "$name"
echo "Packaged ${archive}"
