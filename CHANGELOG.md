# Changelog

All notable changes to Ekorre are documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- **Update check:** While connected, Ekorre looks for a newer release once a day, only through your proxy. The tray menu and **Settings**, **About** link to the download. You install it yourself, and you can turn the check off.
- The squirrel lowers its mask as Ekorre connects, puts it on when the connection is ready and lifts it off when you disconnect. It shakes its head once if the connection is blocked.
- A light moves around the pin while Ekorre connects. When you switch countries, the map fades in and the pin drops into place. Status text and controls update immediately. Ekorre respects your system’s reduced motion setting.

### Fixed

- Centered the map dot inside its rings and the knobs inside the Settings switches at fractional display scales.

## [0.1.2] - 2026-12-25

### Changed

- **Windows title bar:** The brown header is now the title bar, with its own minimize and close buttons. Drag it to move the window.

### Fixed

- **Windows installer:** `Setup.exe` now installs the background service. Before, that step failed without a message, and the window could only say that the service is not running. It also works when you start it from PowerShell 7. If it fails now, the installer says so.
- **Windows uninstaller:** It keeps the files when it cannot remove the service, because Ekorre needs them to lift a block.
- **Windows icon:** Ekorre shows its squirrel in the taskbar, Alt+Tab, and the Start menu.

## [0.1.1] - 2026-12-25

### Added

- **macOS setup in the app:** Ekorre now sets up its own background service. Drag it to Applications, open it, and click **Set up Ekorre**. macOS asks for an administrator's password once. The app also updates, repairs, and removes the service, and lets other accounts on the same Mac use it.
- **Connect from a proxy:** A proxy's page now has a **Connect** button, and adding an account or a list with a country takes you back to the main view.

### Changed

- **Plainer wording:** The window says what each state means for your apps. System proxy mode reads **Partly connected**, because some apps go around it.
- **Browser extension:** It says that only this browser uses the proxy, and asks for the country before the protocol.

### Fixed

- **Wi-Fi sign-in:** The question no longer closes by itself when Ekorre tries again.
- **Accounts:** The country error goes away once you choose a country, and saving a data cap now says so.
- **macOS window:** The close, minimize, and zoom buttons no longer cover the squirrel and the Back button.
- **Windows:** Ekorre no longer lifts a block that you set yourself on WSL in the Hyper-V firewall.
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
