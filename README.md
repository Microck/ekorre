<div align="center">
  <img src="assets/icons/ekorre-on.svg" width="128" height="128" alt="Ekorre logo">
  <h1>Ekorre</h1>
  <p>Switch your whole machine to any country through proxies you already own, with a fail-closed kill switch.</p>
  <p>
    <a href="https://github.com/Microck/ekorre/releases/latest"><picture><source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/github/release/Microck/ekorre.svg?variant=secondary&amp;size=xs&amp;logo=false&amp;mode=dark"><img src="https://shieldcn.dev/github/release/Microck/ekorre.svg?variant=secondary&amp;size=xs&amp;logo=false&amp;mode=light" alt="release"></picture></a>
    <a href="https://github.com/Microck/ekorre/releases"><picture><source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/github/downloads/Microck/ekorre.svg?variant=secondary&amp;size=xs&amp;logo=false&amp;mode=dark"><img src="https://shieldcn.dev/github/downloads/Microck/ekorre.svg?variant=secondary&amp;size=xs&amp;logo=false&amp;mode=light" alt="total downloads"></picture></a>
    <a href="https://github.com/Microck/ekorre/actions/workflows/ci.yml"><picture><source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/github/ci/Microck/ekorre.svg?workflow=ci.yml&amp;branch=main&amp;variant=secondary&amp;size=xs&amp;logo=false&amp;mode=dark"><img src="https://shieldcn.dev/github/ci/Microck/ekorre.svg?workflow=ci.yml&amp;branch=main&amp;variant=secondary&amp;size=xs&amp;logo=false&amp;mode=light" alt="ci status"></picture></a>
    <a href="LICENSE"><picture><source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/github/license/Microck/ekorre.svg?variant=secondary&amp;size=xs&amp;logo=false&amp;mode=dark"><img src="https://shieldcn.dev/github/license/Microck/ekorre.svg?variant=secondary&amp;size=xs&amp;logo=false&amp;mode=light" alt="license"></picture></a>
  </p>
  <p>
    <a href="https://ekorre.micr.dev/">website</a> ·
    <a href="https://ekorre.micr.dev/docs/">docs</a> ·
    <a href="https://github.com/Microck/ekorre/releases/latest">releases</a> ·
    <a href="CHANGELOG.md">changelog</a>
  </p>
</div>

---

Commercial proxies let you pick almost any exit country, yet living behind one is miserable. Desktop apps routinely ignore OS proxy settings, DNS requests leak out to your local network, and a dead proxy silently drops traffic back onto your real IP.

Ekorre puts a Mullvad-style country picker on top of your own proxies. Pick a country, and a local TUN tunnel routes every app on the device through a matching exit while a firewall blocks direct traffic whenever the proxy drops. A companion browser extension pairs with the desktop app so your browser can exit in a different country without double-proxying.

Ekorre runs no servers and sells no proxy plans. Bring any HTTP, HTTPS, SOCKS4a, or SOCKS5 proxy, either as a pasted list or as a single gateway account covering multiple countries.

## Current status

| Component | Status |
| --- | --- |
| Linux daemon, systemd units, and `.deb` | Verified against a real kernel (TUN, routes, `nftables`) in rootless network namespaces, a container against a live proxy, and Debian 12 PID 1 `systemd` containers (`ekorre-*.deb` install, `ekorred.service`, `ekorre-boot-block.service`, `nft` flush recovery, `SIGKILL` restart, reboot boot-block, and `reset-network`) |
| CLI and desktop window | Tested end-to-end with the daemon on Linux; live interactive desktop window, IPC status updates, and system tray/menu bar icons also verified on macOS 27.2.1 (Apple Metal `Ekorre.app`) and Windows 11 Pro 26H2 ARM64 |
| Browser extension and native host | Tested end-to-end in Chromium 159 and Firefox 162 on Linux, and in Microsoft Edge on Windows 11 paired live through `ekorre-nmh.exe` with the `Ekorre` service; native `ekorre-nmh` install and live stdio relay also verified on macOS |
| macOS daemon, `launchd`, and `.dmg` | Verified live on a macOS 27.2.1 ARM64 VM (`Ekorre.app` + `.dmg`, `com.ekorre.daemon.plist`, `KeepAlive` respawn, `event=Woke` on pause/resume, `pf`, `utun`, split routes, `SCDynamicStore` DNS, `networksetup`, System Keychain, `SE -> DE` switch, and non-root crate tests) |
| Windows daemon and service | Verified live on a Windows 11 Pro 26H2 ARM64 VM (`install-service.ps1`, `Ekorre` service, DPAPI, WFP runtime and boot-time/persistent filters across a real power-cycle reboot, in-process COM/WMI Hyper-V firewall policy toggle against a registered VM creator, Wintun, pinned routes, WinINET, and `SE -> DE` switch). Live nested Hyper-V/WSL2 guest packets and hardware S3 sleep/wake are unavailable inside the ARM64 VM hypervisor |
| Provider templates | Built-in presets for Decodo (live-verified across HTTP, HTTPS, SOCKS5, rotating, and sticky), plus Oxylabs, Bright Data, IPRoyal, and Webshare from vendor docs (not yet live-tested) |

Download from [GitHub Releases](https://github.com/Microck/ekorre/releases/latest) (verified by `SHA256SUMS.txt`, with Homebrew and Scoop manifests attached) or build from source.

| Platform | Packages |
| --- | --- |
| Linux (`amd64`, `arm64`) | `.deb` package (depends on `nftables`, includes systemd units) or `.tar.xz` |
| macOS 12+ (`arm64`, `x64`) | `.dmg` (`Ekorre.app`) or `.tar.gz` |
| Windows 10/11 (`x64`, `arm64`) | Installer (`-Setup.exe`) or `-portable.zip` (both bundle signed `wintun.dll`) |
| Browser extension | Chromium unpacked `.zip`, Chromium Web Store `.zip`, and Firefox `.zip` |

## Quickstart

Install [rustup](https://rustup.rs), [Bun](https://bun.sh) 1.4+, and (on Linux) `nftables`. `rust-toolchain.toml` pins Rust 1.100.1, which rustup downloads on the first build.

1. Fetch the country database, then build the Rust workspace and both browser extensions:

   ```sh
   scripts/fetch-geoip.sh
   cargo build --workspace
   (cd extension && bun install --frozen-lockfile && bun run build)
   ```

2. Try Ekorre without touching your host network. `ekorred-dev` dials real upstream proxies for imports, probes, and browser leases, while replacing the firewall and TUN with no-ops (no traffic protection):

   ```sh
   cargo run -p ekorred --example ekorred-dev -- /tmp/ekorre-dev
   ```

3. In another terminal, import a proxy, connect, and launch the desktop UI:

   ```sh
   export EKORRE_SOCKET=/tmp/ekorre-dev/ekorred.sock
   echo 'socks5://user:password@203.0.113.7:1080' | target/debug/ekorre import --country SE
   target/debug/ekorre probe
   target/debug/ekorre connect SE
   target/debug/ekorre-ui
   ```

### Running the real daemon on Linux

`ekorred` rewrites firewall rules, routes, and DNS settings. Connecting over an SSH session can lock you out.

```sh
unset EKORRE_SOCKET
sudo target/debug/ekorred authorize "$USER"
sudo target/debug/ekorred --countries data/geoip/dbip-country-lite.mmdb
```

Run `ekorre` and `ekorre-ui` as above. Stopping the daemon while connected intentionally leaves traffic blocked; clear the rules with:

```sh
sudo target/debug/ekorred reset-network
```

See [packaging/README.md](packaging/README.md) for systemd, launchd, and Windows service files.

### Installing the browser extension

1. Register the native messaging host for every detected browser under your user account:

   ```sh
   target/debug/ekorre-nmh install
   ```

   This handles Chrome, Brave, Edge, and Firefox automatically. For LibreWolf or Mullvad Browser, pass `--browser <name>` to install or see why a path is unsupported.

2. Load the unpacked extension:
   - **Chrome, Brave, Edge:** open `chrome://extensions`, enable **Developer mode**, click **Load unpacked**, and select `extension/dist/chromium`.
   - **Firefox:** open `about:debugging#/runtime/this-firefox`, click **Load Temporary Add-on**, and select `extension/dist/firefox/manifest.json` (cleared on browser exit).

The extension also runs standalone with its own proxy list, though browser storage keeps standalone passwords unencrypted. When paired with the desktop app, the extension receives only a local port and a short-lived random credential per country and never touches your upstream proxy passwords.

## Commands

| Command | Purpose |
| --- | --- |
| `ekorre import list.txt --country SE` | Import one proxy per line (`--dry-run` previews without saving; max 1,000 sources) |
| `ekorre account add --template ID --username NAME --country SE,DE` | Add a multi-country gateway account (reads password from stdin or `--password-file`) |
| `ekorre templates` | List built-in provider templates |
| `ekorre sources`, `ekorre countries` | List configured proxies, accounts, and available countries |
| `ekorre probe` | Test TCP, remote DNS, UDP, common ports, and observed exit country |
| `ekorre connect SE`, `ekorre disconnect` | Connect or disconnect (`connect` exits with code 4 if traffic ends up blocked) |
| `ekorre mode system-proxy` | Route only proxy-aware apps, without a firewall kill switch |
| `ekorre wifi-signin` | Temporarily allow direct web/DNS access for captive Wi-Fi sign-in pages |
| `ekorre usage`, `ekorre settings --cap 50GB` | View estimated data usage and enforce a monthly cap |
| `ekorre config export backup.json` | Export proxies and settings without passwords (`--include-secrets` adds them) |

Pass `--json` for machine-readable output, or `ekorre <command> --help` for all flags.

## Limits and threat model

Ekorre prevents apps, DNS queries, and dead proxies from leaking your real IP. It does not make you anonymous: your proxy provider sees every destination you reach and can tie it to your billing account.

### Proxy provider constraints

- **Restricted ports.** Many residential plans open only ports 80 and 443 by default (Decodo and Oxylabs both do), so mail, SSH, and non-web apps fail unless the provider opens more ports. Run `ekorre probe` to see what a proxy blocks.
- **Blocked site categories.** Residential providers often block sensitive categories outright. Decodo [restricts](https://help.decodo.com/docs/residential-proxy-restricted-targets) banking, government, streaming, and the Apple and Google app stores, among others. Ekorre cannot bypass provider blocks.
- **UDP and QUIC.** UDP requires a SOCKS5 proxy that supports UDP ASSOCIATE. On any other proxy, Ekorre rejects UDP immediately so browsers fall back from QUIC to TCP; UDP-only calls and games will not work.
- **ICMP.** Ping does not work over HTTP or SOCKS proxies.

### Metered bandwidth

Whole-device tunneling routes OS updates, cloud sync, and background media through your proxy even while idle. On per-GB plans, set a monthly cap before connecting. Ekorre counts bytes locally as an estimate; your provider's meter determines what you pay. For light browsing on expensive plans, the browser extension uses far less data.

### Kill-switch boundaries

| Scenario | Behavior |
| --- | --- |
| System proxy mode | No firewall; apps that ignore system proxy settings connect directly |
| Local network | Allowed by default for printers and shared folders; disable with `ekorre settings --lan off` |
| macOS boot | No protection before `ekorred` starts after boot |
| WSL2 and Hyper-V guests | Bypass the standard Windows firewall; blocked only on Windows 11 22H2+ |
| Windows Sandbox | Bypasses Ekorre's block |
| Local admin / root attacker | Can alter any rule Ekorre installs |

On Linux, upstream passwords live in a root-only file (`0600`). Use full-disk encryption to protect them against physical access.

### Standalone browser limits

- Without the desktop app, Chromium cannot authenticate to SOCKS5 proxies and refuses SOCKS4 (to prevent local DNS leaks).
- Without the desktop app, Chromium caches proxy logins until restart, capping one HTTP gateway hostname at two countries per browser session (one for raw IP or HTTPS gateways).
- Private windows stay uncovered until you explicitly allow the extension in private/incognito mode.

## Tests

| Command | Coverage |
| --- | --- |
| `cargo test --workspace` | All Rust crates against real loopback sockets and mock proxy servers |
| `cd extension && bun test` | Extension parser parity, templates, routing, and auth logic |
| `scripts/test-netns.sh` | Real `ekorred` with Linux kernel TUN, routes, and `nftables` inside rootless namespaces |
| `scripts/test-e2e.sh` | Compiled CLI, Rune UI, native host, Chromium, and Firefox wired together (needs `Xvfb` and both browsers) |

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for wire protocols and system internals.

Distributed packages include the DB-IP credit, both font licenses below, and Wintun's GPL-2.0 license on Windows.

## Credits and license

[IP Geolocation by DB-IP](https://db-ip.com), licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).

Tunnel engine: [tun2proxy](https://github.com/tun2proxy/tun2proxy). Desktop UI: [Rune](https://github.com/anomalyco/rune).

Typefaces: [Schibsted Grotesk](https://github.com/schibsted/schibsted-grotesk) and [Commit Mono](https://github.com/eigilnikolajsen/commit-mono), both under the SIL Open Font License 1.1 ([`schibsted-grotesk-OFL.txt`](assets/fonts/schibsted-grotesk-OFL.txt), [`commit-mono-OFL.txt`](assets/fonts/commit-mono-OFL.txt)).

Copyright (C) 2026 Microck. Licensed under the [GNU Affero General Public License, version 3 only](LICENSE) (`AGPL-3.0-only`). Third-party dependencies retain their own licenses.
