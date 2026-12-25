# Changelog

All notable changes to Ekorre are documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Fixed

- **macOS `.tar.gz`:** The programs in it are now signed and notarized, like the ones in the `.dmg`.

## [0.1.0] - 2026-12-25

### Added

- **Core and inventory (`ekorre-core`):** Strict configuration schema, parser for five proxy line formats with ambiguity resolution, DB-IP Country Lite GeoIP lookup, data-usage cap accounting, and generic multi-country provider templates (per-scheme endpoints, optional credentials, port-based sticky sessions, and built-in presets for Decodo, Oxylabs, Bright Data, IPRoyal, and Webshare).
- **Privileged daemon and data plane (`ekorre-net`, `ekorred`):** Fail-closed local TUN tunnel via `tun2proxy` with virtual DNS, authenticated loopback proxy server, upstream HTTP/HTTPS/SOCKS4a/SOCKS5 connector, exit-IP verification, captive-portal Wi-Fi sign-in window, and metered byte tracking.
- **Platform firewalls and secret stores:**
  - **Linux:** Direct `nft -f -` firewall loader (avoiding the `nftables` 1.0.6 `-j` stdin-pipe bug), netlink split routing, `systemd-resolved` / `/etc/resolv.conf` management, `nft monitor` reload recovery, systemd units (`ekorred.service`, `ekorre-boot-block.service`), GNOME/KDE system-proxy support, and root-only (`0600`) secret storage.
  - **macOS:** `pf` anchor (`dev.micr.ekorre`), `utun` split routes with `WASCLONED` host-route replacement, `SCDynamicStore` DNS with `PrimaryService` fallback during country switches, `networksetup` system-proxy support, `launchd` plist, and System Keychain secret storage.
  - **Windows:** Windows Service (`ekorred.exe service`) and ACL-hardening installer (`packaging/windows/install-service.ps1`), WFP runtime and boot-time/persistent filters, in-process COM/WMI Hyper-V firewall guard (`ROOT\StandardCimv2`), Wintun `ekorre0` tunnel with `CreateIpForwardEntry2` host-route pinning, WinINET per-user system-proxy support, named pipe SDDL access control, and DPAPI (`CRYPTPROTECT_UI_FORBIDDEN`) secret storage.
- **Desktop app (`ekorre-ui`), CLI (`ekorre`), and native host (`ekorre-nmh`):** Mullvad-inspired desktop window and dynamic tray built with Rune, full scriptable CLI with JSON output, and cross-platform native messaging installer/relay.
- **Browser extension (`extension/`):** Manifest V3 builds for Chromium and Firefox supporting paired country leases (via `ekorre-nmh`) and standalone proxy routing without exposing desktop passwords to the browser.
- **Documentation and release packaging:** Static Fumadocs documentation site (`docs-site/`, deployed to `https://ekorre.micr.dev`), GitHub Actions CI, multi-OS release workflow (Linux `.deb` and `.tar.xz`, macOS `.app`/`.dmg` and `.tar.gz`, Windows NSIS `-Setup.exe` and `-portable.zip`, Homebrew cask and Scoop manifest templates, Chromium unpacked/CWS and Firefox extension zips), and `NOTICE.txt` attribution bundle.

### Notes

- `decodo-residential` is verified against a live account; Oxylabs, Bright Data, IPRoyal, and Webshare presets are verified against vendor documentation only.
