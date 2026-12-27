<div align="center">
  <img src="assets/icons/ekorre-on.svg" width="128" height="128" alt="ekorre logo">
  <h1>ekorre</h1>
  <p>route your whole machine to any country through proxies you already own.</p>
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
    <a href="https://ekorre.micr.dev/benchmarks/">benchmarks</a> ·
    <a href="CHANGELOG.md">changelog</a>
  </p>
</div>

---

<p align="center">
  <img src=".github/assets/app-disconnected.png" width="260" alt="ekorre desktop window disconnected with squirrel mask off, traffic leaving directly">
  <img src=".github/assets/app-connected.png" width="260" alt="ekorre desktop window connected to sweden with masked squirrel, green ring, and exit IP">
  <img src=".github/assets/app-blocked.png" width="260" alt="ekorre desktop window blocking traffic with masked squirrel and red ring after proxy timeout">
</p>
<p align="center">mask off means your traffic goes out directly. mask on with a green ring means connected. a red ring means the proxy died and traffic is blocked.</p>

desktop apps ignore OS proxy settings, DNS leaks to your local network, and a dead proxy drops traffic back onto your real IP. ekorre puts a local TUN tunnel and a fail-closed firewall in front of proxies you already own, so every app exits in the country you pick and traffic stops when the proxy drops.

ekorre runs no servers and sells no proxy plans. you bring your own HTTP, HTTPS, SOCKS4a, or SOCKS5 proxies as a pasted list or a gateway account. ekorre is swedish for squirrel (mullvad is swedish for mole).

## how it works

1. **add proxies.** paste a proxy list or add a multi-country gateway account.
2. **pick a country.** ekorre checks exit IPs against a local DB-IP database and groups your proxies by country.
3. **connect.** every app on the machine goes through a local TUN tunnel to that exit, while the firewall blocks direct traffic if the proxy dies.

<p align="center">
  <img src=".github/assets/app-paste.png" width="260" alt="ekorre paste a list screen with a country picker, a default protocol, and a question about an unclear line">
  <img src=".github/assets/app-countries.png" width="260" alt="ekorre switch country screen listing recent and available exit countries">
  <img src=".github/assets/app-proxy.png" width="260" alt="ekorre proxy page with its check results and a connect to sweden button">
</p>

## browser extension

<p align="center">
  <img src=".github/assets/extension-connected.png" width="260" alt="ekorre browser extension connected to germany through the desktop app, for this browser only">
  <img src=".github/assets/extension-countries.png" width="260" alt="ekorre browser extension listing the countries of the desktop app">
</p>

when paired with the desktop app, the extension can use a different country than the rest of the machine and never sees your proxy passwords. it also works standalone with its own proxy list, where passwords are stored unencrypted in your browser profile.

there is no store listing yet. download `ekorre-extension-*-chromium-unpacked.zip` (load unpacked in developer mode) or `ekorre-extension-*-firefox.zip` (temporary add-on in `about:debugging`, cleared on restart) from the [latest release](https://github.com/Microck/ekorre/releases/latest), then run `ekorre-nmh install` to pair with the desktop service ([extension guide](https://ekorre.micr.dev/docs/guides/browser-extension/)).

## install

download from [releases](https://github.com/Microck/ekorre/releases/latest) and verify files against `SHA256SUMS.txt`.

| platform | packages |
| --- | --- |
| linux (`amd64`, `arm64`) | `.deb` (depends on `nftables`, includes systemd units) or `.tar.xz` |
| macos 12+ (`arm64`, `x64`) | `.dmg` or `.tar.gz` (signed and notarized) |
| windows 10/11 (`x64`, `arm64`) | `-Setup.exe` or `-portable.zip` (unsigned, so SmartScreen may warn) |

- **linux.** the `.deb` does not enable the service or authorize your user. after installing, run:
  ```sh
  sudo systemctl enable --now ekorre-boot-block.service ekorred.service
  sudo ekorred authorize "$USER"
  ```
- **macos.** drag the app from the `.dmg` to applications, open it, and click **set up ekorre**. macos asks for your password once. to uninstall, remove the service under settings, background service before you trash the app.
- **windows.** `-Setup.exe` installs and starts the `Ekorre` service and authorizes the installing user. for `-portable.zip`, run `install-service.ps1` from an elevated PowerShell prompt.
- **updates.** ekorre checks github for a new release once a day: through your proxy while connected, directly while disconnected, and never while it blocks your traffic. press **update** under settings, about, and it downloads the release, checks its signature, installs it and opens again. turn the daily check off on the same page. scoop and the archives don't update themselves, so update those the way you installed them.

enabling `ekorred` over SSH can lock you out because it rewrites firewall rules, routes, and DNS. stopping the daemon while connected leaves traffic blocked on purpose, so run `ekorred reset-network` (as root or administrator) when removing it.

## command line

| command | what it does |
| --- | --- |
| `ekorre import list.txt --country SE` | import one proxy per line (`--dry-run` previews without saving) |
| `ekorre account add --template ID --username NAME --country SE,DE` | add a gateway account (password via stdin or `--password-file`) |
| `ekorre probe` | test TCP, remote DNS, UDP, common ports, and exit country |
| `ekorre countries` | list available exit countries |
| `ekorre connect SE`, `ekorre disconnect` | connect or disconnect (`connect` exits `4` if traffic ends up blocked) |
| `ekorre wifi-signin` | allow direct web and DNS access temporarily for captive Wi-Fi portals |
| `ekorre usage`, `ekorre settings --cap 50GB` | check estimated usage and set a monthly data cap |

most commands accept `--json` for machine-readable output. see the [cli reference](https://ekorre.micr.dev/docs/reference/cli/) for all commands and flags.

## limits

- **not anonymous.** your proxy provider sees every destination you reach and knows who pays the bill.
- **ports and UDP.** many residential plans only open ports 80 and 443. UDP needs a SOCKS5 proxy with UDP ASSOCIATE support; on other proxies ekorre rejects UDP so browsers fall back to TCP.
- **metered bandwidth.** whole-device routing sends OS updates and background sync through the proxy, which burns metered gigabytes. set a monthly cap before connecting, or use the browser extension for light browsing.
- **boot and VMs.** macos has no protection between boot and `ekorred` starting. WSL2 is blocked only on windows 11 22H2+. other Hyper-V machines and Windows Sandbox bypass the block.

see the [threat model](https://ekorre.micr.dev/docs/concepts/threat-model/) for full firewall boundaries and password storage details.

## status

ekorre is new. it is tested on linux, macos (arm64 VM), and windows 11 (arm64 VM). Decodo is tested with a live account; the Oxylabs, Bright Data, IPRoyal, and Webshare presets come from vendor docs only.

## build from source

needs [rustup](https://rustup.rs) (`rust-toolchain.toml` pins Rust `1.100.1`), [Bun](https://bun.sh) 1.4+ for the extension, and `nftables` on linux.

```sh
scripts/fetch-geoip.sh
cargo build --workspace
(cd extension && bun install --frozen-lockfile && bun run build)
```

to test without touching host networking, run `cargo run -p ekorred --example ekorred-dev -- /tmp/ekorre-dev` and set `EKORRE_SOCKET=/tmp/ekorre-dev/ekorred.sock`. `ekorred-dev` dials real upstream proxies while replacing the firewall and TUN with no-ops, so it protects nothing. see the [quickstart](https://ekorre.micr.dev/docs/quickstart/) for full build and local setup steps.

## release checks

a release is only published if its linux build passes a network lab: dns, ipv4, ipv6 and udp routing, a dead proxy, a killed daemon, deleted firewall rules and a deleted tunnel. the [benchmarks page](https://ekorre.micr.dev/benchmarks/) shows the results. it runs on a simulated network, so it doesn't cover windows, macos, separate windows or proxy providers.

run it yourself with `scripts/test-netns.sh`.

## credits and license

[IP Geolocation by DB-IP](https://db-ip.com), licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). tunnel engine by [tun2proxy](https://github.com/tun2proxy/tun2proxy), desktop ui by [Rune](https://github.com/anomalyco/rune). typefaces are [Schibsted Grotesk](https://github.com/schibsted/schibsted-grotesk) ([`schibsted-grotesk-OFL.txt`](assets/fonts/schibsted-grotesk-OFL.txt)) and [Commit Mono](https://github.com/eigilnikolajsen/commit-mono) ([`commit-mono-OFL.txt`](assets/fonts/commit-mono-OFL.txt)) under the SIL Open Font License 1.1. flags are from [country-flag-icons](https://github.com/catamphetamine/country-flag-icons) ([MIT](assets/flags/country-flag-icons-MIT.txt)).

copyright (c) 2026 Microck. licensed under the [GNU Affero General Public License, version 3 only](LICENSE) (`AGPL-3.0-only`). third-party dependencies retain their own licenses.
