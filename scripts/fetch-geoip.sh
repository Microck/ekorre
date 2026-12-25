#!/usr/bin/env bash
# Downloads the country database that Ekorre uses to name exit countries.
#
# IP Geolocation by DB-IP (https://db-ip.com), licensed under CC BY 4.0
# (https://creativecommons.org/licenses/by/4.0/). Every package that contains the file, the About
# screen, the popup and the README must show this credit.
#
# DB-IP publishes a new file each month. Update `month` and `sha256` together, here and in section 9
# of docs/ARCHITECTURE.md.
set -euo pipefail

month=2026-12
# Of the unpacked file.
sha256=83d74f5ddede7aa8a842e4025318f5428e06db969593a9210b92c80b17c09c1d
url="https://download.db-ip.com/free/dbip-country-lite-${month}.mmdb.gz"

folder="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/data/geoip"
database="${folder}/dbip-country-lite.mmdb"

# macOS has shasum instead of sha256sum.
hash_of() {
  if command -v sha256sum >/dev/null; then
    sha256sum "$1"
  else
    shasum -a 256 "$1"
  fi | cut -d ' ' -f 1
}

if [[ -f "$database" && "$(hash_of "$database")" == "$sha256" ]]; then
  echo "Already up to date: ${database}"
else
  mkdir -p "$folder"
  # In the same folder, so that the final rename replaces the old file in one step.
  partial="$(mktemp "${folder}/download.XXXXXX")"
  trap 'rm -f "$partial"' EXIT

  echo "Downloading ${url}"
  curl --fail --silent --show-error --location --proto '=https' --retry 3 "$url" | gzip -dc >"$partial"

  actual="$(hash_of "$partial")"
  if [[ "$actual" != "$sha256" ]]; then
    echo "The downloaded file has the wrong hash, so it was not installed." >&2
    echo "  expected ${sha256}" >&2
    echo "  received ${actual}" >&2
    exit 1
  fi
  chmod 644 "$partial"
  mv "$partial" "$database"
  echo "Saved ${database}"
fi

echo "IP Geolocation by DB-IP, https://db-ip.com (CC BY 4.0)"
