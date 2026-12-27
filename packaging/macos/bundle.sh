#!/usr/bin/env bash
# Builds Ekorre.app, ekorre-<version>-macos-<arch>.dmg, and ekorre-<version>-macos-<arch>.tar.gz,
# signing and notarizing when credentials are present.
#
#   packaging/macos/bundle.sh <version> <arm64|x64> [profile_dir] [out_dir]
#
# Signing uses the environment the release workflow sets: MACOS_CERTIFICATE (base64 .p12),
# MACOS_CERTIFICATE_PASSWORD, APPLE_API_KEY (.p8 contents), APPLE_API_KEY_ID, APPLE_API_ISSUER.
# Without them the bundle is ad-hoc signed.
set -euo pipefail

version="$1"
arch="$2"
case "$arch" in
  arm64) target="aarch64-apple-darwin" ;;
  x64) target="x86_64-apple-darwin" ;;
  *) echo "Unsupported macOS architecture: $arch" >&2; exit 1 ;;
esac

root="$(cd "$(dirname "$0")/../.." && pwd)"
profile_dir="${3:-}"
if [[ -z "$profile_dir" ]]; then
  if [[ -x "${root}/target/${target}/release/ekorre-ui" ]]; then
    profile_dir="${root}/target/${target}/release"
  else
    profile_dir="${root}/target/release"
  fi
fi
out_dir="${4:-${root}/dist/macos}"

for bin in ekorred ekorre ekorre-nmh ekorre-ui; do
  if [[ ! -x "${profile_dir}/${bin}" ]]; then
    echo "Missing binary: ${profile_dir}/${bin}" >&2
    exit 1
  fi
done

geoip="${root}/data/geoip/dbip-country-lite.mmdb"
if [[ ! -f "$geoip" ]]; then
  echo "Missing GeoIP database: ${geoip}; run scripts/fetch-geoip.sh first." >&2
  exit 1
fi

temp="$(mktemp -d)"
cleanup() {
  if [[ -n "${keychain:-}" ]]; then
    security delete-keychain "$keychain" 2>/dev/null || true
    if [[ ${#previous[@]} -gt 0 ]]; then
      security list-keychains -d user -s "${previous[@]}" 2>/dev/null || true
    fi
  fi
  rm -rf "$temp"
}
trap cleanup EXIT

mkdir -p "$out_dir"
app="${temp}/Ekorre.app"
mkdir -p "${app}/Contents/MacOS" "${app}/Contents/Resources/licenses" "${app}/Contents/Resources/packaging"

for bin in ekorred ekorre ekorre-nmh ekorre-ui; do
  cp "${profile_dir}/${bin}" "${app}/Contents/MacOS/${bin}"
  chmod 0755 "${app}/Contents/MacOS/${bin}"
done

sed "s/VERSION/${version}/g" "${root}/packaging/macos/Info.plist" > "${app}/Contents/Info.plist"
cp "$geoip" "${app}/Contents/Resources/dbip-country-lite.mmdb"
cp "${root}/packaging/macos/com.ekorre.daemon.plist" "${app}/Contents/Resources/packaging/com.ekorre.daemon.plist"
cp "${root}/packaging/README.md" "${app}/Contents/Resources/packaging/README.md"
cp "${root}/LICENSE" "${app}/Contents/Resources/LICENSE"
cp "${root}/NOTICE.txt" "${app}/Contents/Resources/NOTICE.txt"
cp "${root}/README.md" "${app}/Contents/Resources/README.md"
cp "${root}/assets/fonts/schibsted-grotesk-OFL.txt" "${app}/Contents/Resources/licenses/"
cp "${root}/assets/fonts/commit-mono-OFL.txt" "${app}/Contents/Resources/licenses/"
cp "${root}/assets/flags/country-flag-icons-MIT.txt" "${app}/Contents/Resources/licenses/"

# Build Ekorre.icns from the 512 px master PNG.
iconset="${temp}/Ekorre.iconset"
mkdir -p "$iconset"
src_icon="${root}/assets/icons/app/ekorre-512.png"
for size in 16 32 128 256; do
  sips -z "$size" "$size" "$src_icon" --out "${iconset}/icon_${size}x${size}.png" >/dev/null
  sips -z "$((size * 2))" "$((size * 2))" "$src_icon" --out "${iconset}/icon_${size}x${size}@2x.png" >/dev/null
done
cp "$src_icon" "${iconset}/icon_512x512.png"
iconutil -c icns "$iconset" -o "${app}/Contents/Resources/Ekorre.icns"

previous=()
identity=""
# The tarball needs copies signed outside the app: codesign ties a main program in a bundle to it.
loose="${temp}/loose"
mkdir -p "$loose"
cp "${app}/Contents/MacOS/"* "$loose/"
if [[ -n "${MACOS_CERTIFICATE:-}" ]]; then
  keychain="${temp}/signing.keychain-db"
  while IFS= read -r line; do
    line="${line#*\"}"
    previous+=("${line%\"*}")
  done < <(security list-keychains -d user)
  password="$(openssl rand -hex 16)"
  security create-keychain -p "$password" "$keychain"
  security set-keychain-settings -lut 3600 "$keychain"
  security unlock-keychain -p "$password" "$keychain"
  echo "$MACOS_CERTIFICATE" | base64 --decode > "${temp}/certificate.p12"
  security import "${temp}/certificate.p12" -k "$keychain" -P "$MACOS_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
  security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$keychain" >/dev/null
  security list-keychains -d user -s "$keychain" "${previous[@]}"
  identity="$(security find-identity -v -p codesigning "$keychain" | awk -F'"' '/Developer ID Application/ {print $2; exit}')"
  for bin in ekorred ekorre ekorre-nmh ekorre-ui; do
    codesign --force --options runtime --timestamp \
      --entitlements "${root}/packaging/macos/entitlements.plist" \
      --sign "$identity" "${loose}/${bin}"
    cp "${loose}/${bin}" "${app}/Contents/MacOS/${bin}"
  done
  codesign --force --options runtime --timestamp \
    --entitlements "${root}/packaging/macos/entitlements.plist" \
    --sign "$identity" "$app"
else
  for bin in ekorred ekorre ekorre-nmh ekorre-ui; do
    codesign --force --sign - "${loose}/${bin}"
    cp "${loose}/${bin}" "${app}/Contents/MacOS/${bin}"
  done
  codesign --force --sign - "$app"
fi
codesign --verify --deep --strict "$app"

# Package DMG with Ekorre.app and /Applications symlink.
dmg_stage="${temp}/dmg"
mkdir -p "$dmg_stage"
cp -R "$app" "${dmg_stage}/Ekorre.app"
ln -s /Applications "${dmg_stage}/Applications"
dmg="${out_dir}/ekorre-${version}-macos-${arch}.dmg"
rm -f "$dmg"
# On the machines of GitHub it sometimes ends with "Resource busy", and works a moment later.
for attempt in 1 2 3 4; do
  hdiutil create -volname "Ekorre" -srcfolder "$dmg_stage" -ov -format ULMO "$dmg" >/dev/null && break
  [[ "$attempt" == 4 ]] && exit 1
  sleep 10
done

if [[ -n "$identity" ]]; then
  codesign --force --timestamp --sign "$identity" "$dmg"
fi
if [[ -n "$identity" && -n "${APPLE_API_KEY:-}" ]]; then
  key="${temp}/notary.p8"
  (umask 077 && printf '%s' "$APPLE_API_KEY" > "$key")
  xcrun notarytool submit "$dmg" --key "$key" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER" --wait --timeout 30m
  xcrun stapler staple "$dmg"
  xcrun stapler validate "$dmg"
  # Apple takes no .tar.gz, and loose programs cannot carry a ticket: Gatekeeper looks theirs up online.
  ditto -c -k "$loose" "${temp}/loose.zip"
  xcrun notarytool submit "${temp}/loose.zip" --key "$key" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER" --wait --timeout 30m \
    | tee "${temp}/loose.log"
  # notarytool exits with 0 even when Apple rejects the upload.
  grep -q "status: Accepted" "${temp}/loose.log"
fi
echo "Packaged ${dmg}"

# Also emit the CLI/daemon tarball alongside the DMG.
"${root}/scripts/package-release.sh" --platform "macos-${arch}" --version "$version" --profile-dir "$loose" --out "$out_dir"
