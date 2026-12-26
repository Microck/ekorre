#!/usr/bin/env bash
# Packages Ekorre for Linux as both a .tar.xz archive and a .deb package.
#   packaging/linux/package.sh <version> <amd64|arm64> [profile_dir] [out_dir]
set -euo pipefail

version="$1"
label="$2"
root="$(cd "$(dirname "$0")/../.." && pwd)"
profile_dir="${3:-${root}/target/release}"
out_dir="${4:-${root}/dist/linux}"
app_id="dev.micr.ekorre"

case "$label" in
  amd64) deb_arch="amd64"; xz_filter="--x86" ;;
  arm64) deb_arch="arm64"; xz_filter="--arm64" ;;
  *) echo "Unsupported Linux architecture label: $label" >&2; exit 1 ;;
esac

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

name="ekorre-${version}-linux-${label}"
temp="$(mktemp -d)"
trap 'rm -rf "$temp"' EXIT
mkdir -p "$out_dir"

# 1. Portable .tar.xz layout
stage="${temp}/${name}"
mkdir -p "${stage}/bin" "${stage}/packaging" "${stage}/licenses" \
  "${stage}/share/applications" "${stage}/share/metainfo" \
  "${stage}/share/icons/hicolor/256x256/apps"

for bin in ekorred ekorre ekorre-nmh ekorre-ui; do
  install -Dm755 "${profile_dir}/${bin}" "${stage}/bin/${bin}"
done
install -Dm644 "$geoip" "${stage}/dbip-country-lite.mmdb"
install -Dm644 "${root}/packaging/linux/ekorred.service" "${stage}/packaging/ekorred.service"
install -Dm644 "${root}/packaging/linux/ekorre-boot-block.service" "${stage}/packaging/ekorre-boot-block.service"
install -Dm644 "${root}/packaging/README.md" "${stage}/packaging/README.md"
install -Dm644 "${root}/packaging/linux/${app_id}.desktop" "${stage}/share/applications/${app_id}.desktop"
install -Dm644 "${root}/packaging/linux/${app_id}.metainfo.xml" "${stage}/share/metainfo/${app_id}.metainfo.xml"
install -Dm644 "${root}/assets/icons/app/ekorre-256.png" "${stage}/share/icons/hicolor/256x256/apps/${app_id}.png"
install -Dm644 "${root}/LICENSE" "${stage}/LICENSE"
install -Dm644 "${root}/NOTICE.txt" "${stage}/NOTICE.txt"
install -Dm644 "${root}/README.md" "${stage}/README.md"
install -Dm644 "${root}/assets/fonts/schibsted-grotesk-OFL.txt" "${stage}/licenses/schibsted-grotesk-OFL.txt"
install -Dm644 "${root}/assets/fonts/commit-mono-OFL.txt" "${stage}/licenses/commit-mono-OFL.txt"
install -Dm644 "${root}/assets/flags/country-flag-icons-MIT.txt" "${stage}/licenses/country-flag-icons-MIT.txt"

if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "${stage}/share/applications/${app_id}.desktop"
fi
if command -v appstreamcli >/dev/null 2>&1; then
  appstreamcli validate --no-net "${stage}/share/metainfo/${app_id}.metainfo.xml"
fi

tar -cf - -C "$temp" "$name" | xz -T1 "$xz_filter" --lzma2=preset=9e,dict=16MiB > "${out_dir}/${name}.tar.xz"
echo "Packaged ${out_dir}/${name}.tar.xz"

# 2. Debian .deb package
if command -v dpkg-deb >/dev/null 2>&1; then
  deb="${temp}/deb"
  mkdir -p "${deb}/DEBIAN"
  for bin in ekorred ekorre ekorre-nmh ekorre-ui; do
    install -Dm755 "${profile_dir}/${bin}" "${deb}/usr/bin/${bin}"
  done
  install -Dm644 "$geoip" "${deb}/usr/share/ekorre/dbip-country-lite.mmdb"
  install -Dm644 "${root}/packaging/linux/ekorred.service" "${deb}/usr/lib/systemd/system/ekorred.service"
  install -Dm644 "${root}/packaging/linux/ekorre-boot-block.service" "${deb}/usr/lib/systemd/system/ekorre-boot-block.service"
  install -Dm644 "${root}/packaging/linux/${app_id}.desktop" "${deb}/usr/share/applications/${app_id}.desktop"
  install -Dm644 "${root}/packaging/linux/${app_id}.metainfo.xml" "${deb}/usr/share/metainfo/${app_id}.metainfo.xml"
  install -Dm644 "${root}/assets/icons/app/ekorre-256.png" "${deb}/usr/share/icons/hicolor/256x256/apps/${app_id}.png"
  install -Dm644 "${root}/LICENSE" "${deb}/usr/share/doc/ekorre/LICENSE"
  install -Dm644 "${root}/NOTICE.txt" "${deb}/usr/share/doc/ekorre/NOTICE.txt"
  install -Dm644 "${root}/packaging/README.md" "${deb}/usr/share/doc/ekorre/packaging-README.md"
  install -Dm644 "${root}/assets/fonts/schibsted-grotesk-OFL.txt" "${deb}/usr/share/doc/ekorre/schibsted-grotesk-OFL.txt"
  install -Dm644 "${root}/assets/fonts/commit-mono-OFL.txt" "${deb}/usr/share/doc/ekorre/commit-mono-OFL.txt"
  install -Dm644 "${root}/assets/flags/country-flag-icons-MIT.txt" "${deb}/usr/share/doc/ekorre/country-flag-icons-MIT.txt"

  installed_kb="$(du -sk "$deb" | awk '{print $1}')"
  cat > "${deb}/DEBIAN/control" <<EOF
Package: ekorre
Version: ${version}
Section: net
Priority: optional
Architecture: ${deb_arch}
Installed-Size: ${installed_kb}
Depends: nftables, ca-certificates
Maintainer: Microck <microck@micr.dev>
Homepage: https://ekorre.micr.dev
Description: Route your whole computer through proxies you already own
 Ekorre puts a country picker and fail-closed firewall kill switch on top of
 your own HTTP, HTTPS, SOCKS4a, and SOCKS5 proxies.
EOF

  cat > "${deb}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
  systemctl daemon-reload || true
fi
EOF
  chmod 0755 "${deb}/DEBIAN/postinst"

  cat > "${deb}/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
  systemctl daemon-reload || true
fi
EOF
  chmod 0755 "${deb}/DEBIAN/postrm"

  dpkg-deb --root-owner-group --build "$deb" "${out_dir}/${name}.deb" >/dev/null
  echo "Packaged ${out_dir}/${name}.deb"
fi
