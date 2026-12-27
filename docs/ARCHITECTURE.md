# Ekorre architecture

This file is the contract for every builder. If code and this file disagree, fix one of them in the same change. Evidence dates from 2026-12-24.

Ekorre turns proxies the user already owns into a country switcher that fails closed. Countries are the main object, and proxies are the inventory below them.

Every `rust` block here compiled, and every `json` block marked `wire:` parsed into the named type and serialized back unchanged. Blocks marked `rust,ignore` give signatures only.

## 1. Verified facts

| Subject | Result | Consequence |
|---|---|---|
| Licence | Enquadre uses `AGPL-3.0-only`. Its `LICENSE` is the unmodified GNU text | Ekorre uses the same file. The copyright line goes in the README, as in Enquadre |
| `tun2proxy` licence | MIT, but it depends on `socks5-impl`, which is `GPL-3.0-or-later` | Compatible with AGPL-3.0. Ekorre binaries can never move to a permissive licence while it is linked |
| Rust | Default here is 1.98.0. 1.100.1 is also installed | Pin 1.100.1 (section 3). Cargo 1.98 fails on Rune with a misleading `no matching package named rune found` |
| Other tools | Node 24.24.0, Bun 1.4.5, pnpm 12.9.0, pkg-config 0.29.2 | Bun builds and tests the extension |
| System `-dev` packages | None installed, including OpenSSL, GTK, X11 and Wayland | None needed. Every chosen crate builds without them |
| Rune | `fe9b5cfd5409a32d66958d3ecad4645197ae2c75` (branch `dev`) builds in 57 s in debug on this arm64 machine | Rune stays. A window, tray, runtime SVG, JSON theme and cross-thread update all ran under Xvfb without a GPU |
| `tun2proxy` 0.8.10 | Builds with `default-features = false`. `run()` moved traffic from a TUN to a SOCKS5 server in a network namespace, without root | Tunnel tests run on this machine with `unshare -Urn` |
| Firewall mark | A marked socket left through the physical interface. Unmarked UDP got `EPERM` and unmarked TCP got `EHOSTUNREACH` in under 0.1 ms | The Linux kill switch in section 6.5 works as designed |
| Extension | The built extension ran in Chromium 159 and Firefox 162, paired through `ekorre-nmh` with `ekorred-dev` | `scripts/test-e2e.sh` repeats it |
| DB-IP Country Lite | `https://download.db-ip.com/free/dbip-country-lite-2026-12.mmdb.gz`, 4.2 MB, read correctly by `maxminddb` 0.34.1 | Section 9 |

Not tested: sleep on physical machines, and the Oxylabs, Bright Data, IPRoyal and Webshare presets against live accounts (`decodo-residential` is live-tested across `http`, `https`, `socks5`, `rotating` and `sticky`).

## 2. Design rules

1. **The daemon alone changes networking.** The UI, CLI and native host are unprivileged clients of one typed protocol.
2. **Block first.** The firewall is in place before anything else starts, and it is the last thing removed.
3. **One connection owner.** All proxied bytes pass through `Connector`. Data caps, failover and error messages live there and nowhere else.
4. **Say only what is true.** Clients show `protection`, which the daemon derives. They never infer safety from a state name.
5. **No provider in code.** Provider formats are data. Decodo gets no special case.
6. **One shape.** There is no migration code, version negotiation or fallback path. A version mismatch is an error with a clear message.

```text
ekorre-ui ─┐
ekorre-cli ┼─ local socket (section 5) ─ ekorred ─┬─ state machine (ekorre-core)
ekorre-nmh ┘                                      ├─ PlatformNetwork: firewall, routes, DNS, TUN
    │                                             ├─ Engine: tun2proxy ─┐
stdio (section 7)                                 ├─ LoopbackServer <───┘
    │                                             │       │
extension ── proxied web traffic ─────────────────┴───────┤
                                                          └─ Connector ── user's proxy
```

### Where this design departs from the brief

| Brief | Problem | Design |
|---|---|---|
| Daemon keeps secrets in the OS keyring | On Linux the keyring (Secret Service) belongs to a user's login session. A root daemon cannot reach it, and it does not exist at boot | macOS System keychain, Windows DPAPI, and a root-only file on Linux (section 6.7) |
| One loopback endpoint, with the country in the login | Chromium's `onAuthRequired` names only the proxy host, port and realm, so the extension cannot tell which country is being asked for | One port per lease. The port identifies the country |
| Desktop proxy is a daemon job | The proxy setting is per user on Linux and Windows | The daemon applies it for the user who connected (section 6.6). That listener has no login, because desktop proxy settings cannot reliably carry one |
| Placeholders `{country}`, `{country_upper}`, `{session}`, `{port}` | IPRoyal puts the country in the password | Templates cover endpoint, username and password, and add `{username}` and `{password}` |
| Firefox manifest compatible with MV2 and MV3 | Two manifest shapes for one browser | MV3 only, Firefox 140 or later. That version also brings built-in data consent |

## 3. Workspace

```text
Cargo.toml  Cargo.lock  rust-toolchain.toml  LICENSE  .gitignore
assets/                    Phase 0B. Read-only for everyone else
crates/ekorre-core/        types, parser, templates, state machine, IPC types and client
crates/ekorre-net/         connector, loopback server, engine, platform networking
crates/ekorred/            privileged daemon
crates/ekorre-cli/         binary `ekorre`
crates/ekorre-nmh/         native messaging host and manifest installer
crates/ekorre-ui/          Rune window and tray
extension/                 TypeScript WebExtension
fixtures/                  cases shared by Rust and TypeScript tests
packaging/                 systemd units, launchd plist, Windows service script
scripts/                   fetch-geoip.sh, test-netns.sh, test-e2e.sh
```

### Ownership

| Path | Depends on | May not contain |
|---|---|---|
| Root manifests, `fixtures/`, `crates/ekorre-core` | nothing | async runtime, sockets other than the IPC client, OS calls |
| `crates/ekorre-net` | core | IPC, config files, user-facing text |
| `crates/ekorred`, `packaging/` | core, net | parsing, proxy protocols |
| `crates/ekorre-cli` | core | networking |
| `crates/ekorre-nmh` | core | networking, passwords |
| `crates/ekorre-ui` | core, Rune, Tokio for the [isolated browser relay](routing-research.md) | upstream connections or provider authentication |
| `extension/` | `fixtures/`, `provider-presets.json`, `provider-lines.json` | a second import grammar |

A builder edits only the paths it owns. Phase 1 creates the root files with every dependency below, so later phases never edit the root `Cargo.toml`. `members = ["crates/*"]` fails for everyone if a crate folder exists without a `Cargo.toml`, so write the manifest before anything else in a new crate. Regenerate `Cargo.lock` on conflict. Do not merge it by hand. Cargo 1.100 warns about dependencies that a crate declares and does not use yet. Phase 1 declares them for every crate so that `Cargo.lock` is complete, and the warnings end as each crate lands. Before a crate is done, remove what it never used.

`rust-toolchain.toml`:

```toml
[toolchain]
channel = "1.100.1"
components = ["clippy", "rustfmt"]
```

Root `Cargo.toml`:

```toml
[workspace]
resolver = "3"
members = ["crates/*"]

[workspace.package]
version = "0.1.0"
edition = "2024"
rust-version = "1.99.1"
license = "AGPL-3.0-only"
repository = "https://github.com/Microck/ekorre"
publish = false

[workspace.lints.rust]
unsafe_code = "deny"

[workspace.lints.clippy]
all = { level = "warn", priority = -1 }

[workspace.dependencies]
ekorre-core = { path = "crates/ekorre-core" }
ekorre-net = { path = "crates/ekorre-net" }

# Shared
serde = { version = "1.0.230", features = ["derive"] }
serde_json = "1.0.157"
thiserror = "2.0.24"
uuid = { version = "1.30", features = ["v4", "serde"] }
time = "0.3.55"
zeroize = { version = "1.9.2", features = ["serde"] }
percent-encoding = "2.3.2"
maxminddb = "0.34.1"
interprocess = "2.4.11"   # Without `tokio`, which would reach core and the UI. `ekorred` adds the feature.
clap = { version = "4.6.10", features = ["derive"] }
tracing = "0.1.45"
tracing-subscriber = { version = "0.3.24", features = ["env-filter"] }

# Data plane. `tun` must resolve to the version tun2proxy uses.
tokio = { version = "1.55", features = ["rt-multi-thread", "macros", "net", "io-util", "sync", "time", "signal", "process"] }
tun2proxy = { version = "=0.8.10", default-features = false }
tun = { version = "0.8.17", features = ["async"] }
socket2 = "0.6"
rustls = { version = "0.23.49", default-features = false, features = ["ring", "std", "tls12", "logging"] }
tokio-rustls = { version = "0.26.6", default-features = false, features = ["ring", "tls12", "logging"] }
rustls-platform-verifier = "0.7.1"
hickory-proto = { version = "0.26.4", default-features = false, features = ["std"] }
getrandom = "0.4.4"

# Linux. `ekorre-net` invokes the `nft` program directly, so packages must depend on `nftables`.
rtnetlink = "0.24.0"
futures-util = "0.3"
zbus = { version = "6.8", default-features = false, features = ["tokio"] }
sd-notify = "0.5.0"

# macOS
pfctl = "0.7.0"
system-configuration = "0.8.0"
security-framework = "3"

# Windows
wfp = "0.3.0"
windows = "0.62.2"
windows-sys = "0.101.0"
windows-service = "0.8.1"

# UI
rune = { git = "https://github.com/anomalyco/rune", rev = "fe9b5cfd5409a32d66958d3ecad4645197ae2c75" }

# Tests
tempfile = "3"

[profile.release]
lto = "thin"
strip = "symbols"
```

Each crate sets `[lints] workspace = true`. Platform modules that need `unsafe` allow it on that module and give a `SAFETY:` comment for each block.

## 4. `ekorre-core`

Pure logic: values in, values out. It needs no async runtime, so the UI can use it directly.

Domain types are at the crate root. `ekorre_core::ipc` holds section 5, and `ekorre_core::nmh` holds section 7. `ImportError`, `UpstreamFailure`, `BlockReason` and `ErrorReason` implement `Display`, so the UI and the CLI show the same words.

### 4.1 Values and configuration

```rust
/// ISO 3166-1 alpha-2, two upper-case letters on the wire: "SE".
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CountryCode([u8; 2]);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SourceId(pub Uuid);

/// Milliseconds since the Unix epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UnixMillis(pub u64);

/// Wiped on drop. `Debug` prints `***`. There is no `Display`; call `expose()`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(Zeroizing<String>);

/// `Https` means TLS to the proxy itself. `Socks4` sends names as SOCKS4a.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scheme { Http, Https, Socks4, Socks5 }

pub const CONFIG_VERSION: u32 = 1;
/// The most proxies and accounts in a configuration.
pub const MAX_SOURCES: usize = 1_000;

/// Written to disk. Holds no secrets; those live in the secret store under the same `SourceId`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    pub sources: Vec<ProxySource>,
    pub settings: Settings,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProxySource { Static(StaticProxy), Account(ProviderAccount) }

/// One proxy with one exit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaticProxy {
    pub id: SourceId,
    pub scheme: Scheme,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    /// Set by the user. Wins over the observed country.
    pub country: Option<CountryCode>,
}

/// One login that reaches many countries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderAccount {
    pub id: SourceId,
    #[serde(flatten)]
    pub spec: AccountSpec,
}

/// All of an account except its ID and password, so clients can validate one before saving.
/// The template is stored whole, so a later change to a preset cannot change a working account,
/// and an exported file stands alone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountSpec {
    pub template: ProviderTemplate,
    pub scheme: Scheme,
    pub username: String,
    /// Fills `{port}`. Required when the template uses it.
    pub port: Option<u16>,
    pub countries: Vec<CountryCode>,
    pub session: SessionMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode { Sticky, Rotating }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode { Tunnel, SystemProxy }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub mode: Mode,
    pub block_when_disconnected: bool,
    pub auto_connect: Option<CountryCode>,
    pub allow_lan: bool,
    /// Same country only. Never applies to a sticky account.
    pub failover: bool,
    pub monthly_cap_bytes: Option<u64>,
    pub exit_check_url: String,
}
```

Defaults: tunnel mode, `block_when_disconnected` off, no auto-connect, LAN allowed, failover on, no cap, exit check at `https://www.cloudflare.com/cdn-cgi/trace`.

`UpstreamProxy { scheme, host, port, credentials: Option<Credentials> }` is the resolved form that `ekorre-net` dials. It is not serializable, and its `Debug` hides host, username and password. An empty password in `Credentials` means that there is none.

```rust,ignore
impl Config {       // ConfigExport has the same three
    pub fn from_json(text: &str) -> Result<Self, ConfigError>; // names another version before it parses the rest
    pub fn to_json(&self) -> String;
    pub fn validate(&self) -> Result<(), ConfigError>;
}
impl Config { pub fn check_size(&self) -> Result<(), ConfigError>; } // a part of `validate`
impl Settings { pub fn can_block_while_idle(&self) -> bool; }
impl CheckUrl { pub fn parse(url: &str) -> Result<Self, CheckUrlError>; }
impl StaticProxy { pub fn resolve(&self, password: Option<&Secret>) -> UpstreamProxy; }
impl ProxySource { pub fn view(&self, last_probe: Option<ProbeReport>) -> SourceView; }
pub fn group_by_country(sources: &[ProxySource], last_probe: impl Fn(SourceId) -> Option<&ProbeReport>) -> Vec<CountryEntry>;
pub fn write_private_file(path: &Path, text: &str, replace: bool) -> io::Result<()>;
```

- `from_json` validates. Call `validate` on a configuration or export that arrives over IPC, `Settings::validate` on new settings (which validates `exit_check_url` through `CheckUrl::parse`), and `AccountSpec::validate` on a new account.
- Validation refuses another version, more than 1,000 sources, a repeated source ID, a bad host or port, an account that does not fill its template, an exit check address without `https://`, and a secret without a source.
- A configuration holds at most 1,000 proxies and accounts together. The daemon sends every list as one IPC message of at most 1 MiB, and a list that is too long would keep the user from seeing or removing anything. The number alone does not settle that, because logins can be long. So `check_size` also adds up the configuration and the last probe of each source, and refuses what would not fit. With logins of 40 characters 1,000 proxies pass.
- The daemon asks `check_size` before it saves anything, and also for a `dry_run`. `import` refuses a list of more than 1,000 lines as a whole, because its report has a row for each line.
- Errors give a line and column, or the first eight characters of a source ID. They never quote the file, because `serde_json` would quote a misplaced password.
- `CountryCode` holds only ISO 3166-1 codes and `XK` (Kosovo). The wire form is upper case. `FromStr` also takes lower case, for text that a person types.

### 4.2 Import

```rust,ignore
pub fn parse_list(text: &str, default_scheme: Scheme) -> Vec<ParsedRow>;
pub struct ParsedRow { pub line: u32, pub outcome: ParsedOutcome } // `ImportRow::from(&row)` hides the password
pub enum ParsedOutcome { Parsed(UpstreamProxy), Ambiguous { readings: Vec<UpstreamProxy> }, Invalid { reason: ImportError } }
pub fn format_endpoint(host: &str, port: u16) -> String;
```

| Input | Reading |
|---|---|
| `scheme://user:pass@host:port` | Percent-decode the login. Accept `http`, `https`, `socks4`, `socks4a`, `socks5`, `socks5h` |
| `host:port` | `default_scheme` |
| `user:pass@host:port` | Split at the last `@`, then at the first `:` of the login |
| `host:port:user:pass` | Split at the first three `:`. The password may contain `:` |

- IPv6 hosts need brackets. Skip blank lines and lines that start with `#`.
- If `host:port:user:pass` also reads as `user:pass:host:port`, because fields 2 and 4 are both valid ports, the row is `ambiguous`. The user picks. Never guess.
- A line with `@` can also read as both `user:pass@host:port` and `host:port:user:pass`, because a password may contain `@`. If both readings work, the row is `ambiguous`. If one works, use it. If neither works, report the error of the `@` form.
- A host is a bracketed IPv6 address, an IPv4 address, or a name of letters, digits, `-`, `_` and `.` in labels of 1 to 63 characters. A host whose last label is a number must be a whole IPv4 address. The result is lower case without brackets. A port is digits only, from 1 to 65535.
- The scheme ignores case, and one `/` may follow the port. Text before `://` counts as a scheme only when it is a letter followed by letters, digits, `+`, `-` or `.`.
- A bad `%` code, text that is not UTF-8 after decoding, or a control character in a login is `bad_encoding`.
- A row that repeats an earlier row in scheme, host, port, username and password is `duplicate`. Rows that differ only in the login are separate exits.
- Line numbers start at 1 and count every line. Trim each line, and skip a byte order mark at the start of the text.
- `default_scheme` comes from the client, which shows it beside the preview.
- `fixtures/import-cases.json` holds `{ "input", "default_scheme", "expected" }` cases. Rust and TypeScript both run them. `fixtures/README.md` describes the shape of every fixture file.

### 4.3 Provider templates

```rust
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderTemplate {
    pub id: String,
    pub name: String,
    pub schemes: Vec<Scheme>,
    pub rotating: EndpointTemplate,
    pub sticky: Option<EndpointTemplate>,
    /// Ports the provider documents as open by default. Empty means unknown.
    pub documented_ports: Vec<u16>,
    pub docs_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndpointTemplate {
    /// `host:port` after expansion.
    pub endpoint: String,
    /// Replaces `endpoint` where the provider gives a scheme its own host or port.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub scheme_endpoints: BTreeMap<Scheme, String>,
    /// Empty, like `password`, when the provider wants none. With both empty there is no login.
    pub username: String,
    pub password: String,
}
```

```rust,ignore
impl ProviderTemplate {
    pub fn validate(&self) -> Result<(), TemplateError>;
    pub fn uses_username(&self) -> bool;
    pub fn uses_password(&self) -> bool;
    pub fn uses_port(&self) -> bool;
    pub fn has_host(&self, host: &str) -> bool;
    pub fn picks_country_for(&self, proxy: &UpstreamProxy) -> bool;
    pub fn plain_username<'a>(&self, username: &'a str) -> &'a str;
    pub fn plain_password<'a>(&self, password: &'a str) -> &'a str;
}
pub fn random_country_notice(provider: &str) -> String;
pub fn provider_presets() -> Vec<ProviderTemplate>;
pub fn documented_ports_notice(provider: &str, ports: &[u16]) -> Option<String>;
impl SessionToken { pub fn random() -> Self; } // and FromStr
impl AccountSpec {
    pub fn validate(&self) -> Result<(), TemplateError>;
    pub fn resolve(&self, country: CountryCode, session: &SessionToken, password: &Secret)
        -> Result<UpstreamProxy, TemplateError>;
}
```

| Placeholder | Value |
|---|---|
| `{username}`, `{password}` | The account login as the user typed it |
| `{country}`, `{country_upper}` | `se`, `SE` |
| `{session}` | Eight random decimal digits. This one form satisfies every preset: Webshare wants digits, IPRoyal wants exactly eight characters |
| `{port}` | `AccountSpec::port` |

Expansion is one pass, so a brace inside a password is never read as a placeholder. When both `username` and `password` expand to empty strings, `resolve` produces `credentials: None` (for IP-whitelisted providers). `validate` rejects unknown placeholders, a stray `{` or `}`, a scheme in `scheme_endpoints` that is not in `schemes`, any listed scheme whose resolved form omits `{country}` and `{country_upper}`, `{session}` in `rotating`, any listed scheme in `sticky` that neither uses `{session}` nor has a different effective endpoint from `rotating` (for port-based sticky gateways), an empty `schemes`, and an endpoint that does not expand to `host:port`. Custom templates use the same struct and the same checks. `AccountSpec::validate` also refuses a scheme the template does not list, a missing port or sticky form that the account needs, and an empty country list. `fixtures/template-cases.json` holds cases for all of these.

**Pasted lines that ask for a country.** `crates/ekorre-core/data/provider-lines.json` lists the presets whose gateway takes a country in a pasted login: the ports, the key of a session, and the keys that a country leaves alone. A preset gets an entry only where the provider documents that this works. For Decodo that is `gate.decodo.com` on 7000, 10000 and 10001 to 49999 ([ports](https://help.decodo.com/docs/residential-proxy-endpoints-and-ports), [a country with a port](https://help.decodo.com/docs/residential-proxy-user-pass-requests)).

- `StaticProxy::resolve` writes the country into the username when it dials. The configuration keeps the pasted login, so lines that were saved earlier work the same way. Host, port, type and password never change.
- Ekorre rewrites only a username that it can read in full: a bare name without `-`, or the prefix, a name, and `-key-value` parts that the file lists. Anything else, such as a city, a continent or another host, goes out as it was pasted. `fixtures/line-cases.json` holds the cases, and `extension/` runs them too.
- Such a line serves every country. `group_by_country` lists all of them, with `on_request` for the ones that no proxy is set to. The country that the user set is only the first one to offer.
- Decodo keeps the address of a session when the country changes. So the value of a session gets the country at its end, and the daemon prefers a port that has not served another country. With one sticky port, the old address can stay until the provider ends the session.

A line on the gateway of a preset that names no country and that Ekorre cannot rewrite gets a random country (`picks_country_for`). The import form and `ekorre import --country` say so and offer an account. `plain_username` and `plain_password` take away what the template adds, so that the account form can start with the pasted login.

**Order of the proxies for a country** (`Picker::in_order`), the strongest reason first: failed in the last ten minutes, the provider picks the country, the last exit check saw another country, a port that served another country, not set to this country by the user, and last the one that worked most recently. No reason takes a proxy off the list. The exit checks are remembered until the daemon stops, and the last probe counts until then.

A sticky token lasts until the user disconnects or picks another country. Reconnecting after sleep or a dropped link reuses it.

Presets live in `crates/ekorre-core/data/provider-presets.json`. `decodo-residential` has been verified against a live residential account (`http`, `https`, `socks5`, `rotating` and `sticky`); the other four come from each vendor's documentation and have not been tried with a paid account.

<!-- wire: Vec<ProviderTemplate> -->
```json
[
  {"id":"decodo-residential","name":"Decodo residential","schemes":["http","https","socks5"],"rotating":{"endpoint":"gate.decodo.com:7000","username":"user-{username}-country-{country}","password":"{password}"},"sticky":{"endpoint":"gate.decodo.com:7000","username":"user-{username}-country-{country}-session-{session}-sessionduration-1440","password":"{password}"},"documented_ports":[80,443],"docs_url":"https://help.decodo.com/docs/residential-proxy-advanced-parameters"},
  {"id":"oxylabs-residential","name":"Oxylabs residential","schemes":["http","https","socks5"],"rotating":{"endpoint":"pr.oxylabs.io:7777","username":"customer-{username}-cc-{country_upper}","password":"{password}"},"sticky":{"endpoint":"pr.oxylabs.io:7777","username":"customer-{username}-cc-{country_upper}-sessid-{session}-sesstime-1440","password":"{password}"},"documented_ports":[80,443],"docs_url":"https://developers.oxylabs.io/products/proxies/residential-proxies/location-settings"},
  {"id":"brightdata-residential","name":"Bright Data residential","schemes":["http","https","socks5"],"rotating":{"endpoint":"brd.superproxy.io:44445","scheme_endpoints":{"socks5":"brd.superproxy.io:22228"},"username":"{username}-country-{country}","password":"{password}"},"sticky":{"endpoint":"brd.superproxy.io:44445","scheme_endpoints":{"socks5":"brd.superproxy.io:22228"},"username":"{username}-country-{country}-session-{session}","password":"{password}"},"documented_ports":[80,443,1962,1969,2000,4430,4433,4443,4444,5678,8080,8443],"docs_url":"https://docs.brightdata.com/proxy-networks/config-options"},
  {"id":"iproyal-residential","name":"IPRoyal residential","schemes":["http","https","socks5"],"rotating":{"endpoint":"geo.iproyal.com:12321","username":"{username}","password":"{password}_country-{country}"},"sticky":{"endpoint":"geo.iproyal.com:12321","username":"{username}","password":"{password}_country-{country}_session-{session}_lifetime-7d"},"documented_ports":[53,80,443,853,5228],"docs_url":"https://docs.iproyal.com/proxies/residential/proxy/location"},
  {"id":"webshare-residential","name":"Webshare residential","schemes":["http","socks5"],"rotating":{"endpoint":"p.webshare.io:80","username":"{username}-{country}-rotate","password":"{password}"},"sticky":{"endpoint":"p.webshare.io:80","username":"{username}-{country}-{session}","password":"{password}"},"documented_ports":[],"docs_url":"https://apidocs.webshare.io/proxy-connection"}
]
```

The Bright Data username is the whole `brd-customer-ID-zone-ZONE` string from its dashboard. Before connecting, clients show `documented_ports` when it is not empty, for example "Decodo lists only ports 80 and 443. Mail and some apps will not work."

### 4.4 Observations, probes and usage

```rust
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExitObservation {
    pub ip: IpAddr,
    /// From the local database. `None` when the address is not listed.
    pub country: Option<CountryCode>,
    pub verdict: CountryVerdict,
    pub observed_at: UnixMillis,
}

/// `Disputed` informs the user. It never removes a proxy or triggers failover.
/// `CountryVerdict::new(expected, observed)` gives `Unknown` when either side is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CountryVerdict { Match, Disputed, Unknown }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UpstreamFailure {
    PortRefused { port: u16 },
    TargetRefused,
    AuthRejected,
    GatewayUnresolved,
    Unreachable,
    TlsFailed,
    Timeout,
    UdpUnsupported,
    DataCapReached,
    /// `detail` never contains a host, username or password.
    Protocol { detail: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProbeReport {
    pub source: SourceId,
    /// The country asked of an account. `None` for a static proxy.
    pub country: Option<CountryCode>,
    pub tcp: Check,
    pub remote_dns: Check,
    pub udp: Check,
    pub ports: Vec<PortCheck>,
    pub exit: Option<ExitObservation>,
    pub checked_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Check { Works, Failed { failure: UpstreamFailure }, NotTested }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortCheck { pub port: u16, pub check: Check }

/// Bytes on the upstream sockets. Clients label this an estimate of the provider's bill.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub session: ByteCount,
    pub month: ByteCount,
    pub monthly_cap_bytes: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByteCount { pub up: u64, pub down: u64 }
```

The month follows UTC. The cap covers all sources and all leases together, and counts both directions (`ByteCount::billing_estimate`). `Usage::cap_reached` is the only check.

`UsageLedger` keeps the totals. `usage.json` is `MonthlyUsage`, for example `{"month":{"year":2026,"month":12},"bytes":{"up":400,"down":600}}`. The month only moves forward: a computer without a battery clock starts in the past, and a reset there would lift the cap at every boot.

### 4.5 State machine

```rust
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum TunnelState {
    /// `resume` is set during "Sign in to Wi-Fi": traffic is direct until the time given.
    Disconnected { blocking: bool, resume: Option<Resume> },
    Connecting { country: CountryCode, mode: Mode, stage: ConnectStage },
    Connected { country: CountryCode, mode: Mode, source: SourceId, exit: Option<ExitObservation>, since: UnixMillis },
    Disconnecting,
    /// Traffic is held. In tunnel mode nothing leaves the device.
    Blocked { country: CountryCode, mode: Mode, reason: BlockReason, retry_at: Option<UnixMillis> },
    /// Ekorre cannot promise protection, and the user must act.
    Error { reason: ErrorReason },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resume { pub country: CountryCode, pub at: UnixMillis }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectStage { Blocking, ResolvingGateway, StartingTunnel, CheckingExit }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BlockReason {
    UpstreamFailed { failure: UpstreamFailure },
    NoProxyForCountry,
    TunnelFailed { detail: String },
    DataCapReached,
    Offline,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ErrorReason {
    FirewallFailed { detail: String },
    ConfigUnreadable { detail: String },
    SecretStoreFailed { detail: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protection { FullDevice, ProxyAwareAppsOnly, Blocking, None }

/// `attempt` rises with every `ApplyBlock`. `step` ignores a result from an older attempt.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Connect { country: CountryCode },
    Disconnect,
    SignIn { until: UnixMillis },
    SignInExpired,
    /// `ApplyBlock` succeeded. Report `Machine::attempt` as it was when `step` returned the effect.
    FirewallReady { attempt: u64 },
    GatewayReady { attempt: u64, source: SourceId },
    TunnelReady { attempt: u64 },
    /// `None` when the proxy works but the exit-check service does not answer.
    ExitChecked { attempt: u64, exit: Option<ExitObservation> },
    UpstreamFailed { attempt: u64, failure: UpstreamFailure },
    TunnelFailed { attempt: u64, detail: String },
    FirewallFailed { detail: String },
    NoProxyLeft { attempt: u64 },
    TornDown,
    CapReached,
    CapCleared,
    Offline,
    /// The network returned, a route changed, the machine woke, or a retry is due.
    Recheck,
    /// `block_when_disconnected` or `mode` may have changed.
    SettingsChanged,
}

/// The daemon performs effects in order and reports back with an `Input`.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    ApplyBlock,
    /// Choose a source, resolve its gateway and pin the route. Skips sources that already failed
    /// in this attempt when failover allows another one.
    PrepareUpstream { attempt: u64, country: CountryCode },
    OpenTunnel { attempt: u64, mode: Mode },
    CheckExit { attempt: u64 },
    CloseTunnel,
    ApplySignIn,
    ReleaseFirewall,
}
```

```rust,ignore
impl Machine {
    pub fn new(settings: &Settings) -> Self;       // after the daemon applied the block that the settings ask for
    pub fn failed(reason: ErrorReason) -> Self;    // the config or the secret store cannot be read
    pub fn step(&mut self, input: Input, settings: &Settings, now: UnixMillis) -> Vec<Effect>;
    pub fn state(&self) -> &TunnelState;
    pub fn attempt(&self) -> u64;
}
impl TunnelState { pub fn country(&self) -> Option<CountryCode>; }
pub fn protection(state: &TunnelState) -> Protection;
```

| From | Input | To | Effects |
|---|---|---|---|
| any except `Error(ConfigUnreadable)` and `Error(SecretStoreFailed)` | `Connect` | `Connecting(Blocking)` | `ApplyBlock` |
| `Connecting(Blocking)` | `FirewallReady` | `Connecting(ResolvingGateway)` | `PrepareUpstream` |
| `Connecting(ResolvingGateway)` | `GatewayReady` | `Connecting(StartingTunnel)` | `OpenTunnel` |
| `Connecting(StartingTunnel)` | `TunnelReady` | `Connecting(CheckingExit)` | `CheckExit` |
| `Connecting(CheckingExit)` | `ExitChecked` | `Connected` | none |
| `Connected` | `ExitChecked` with an exit | `Connected` with that exit | none |
| `Connecting`, `Connected` | `UpstreamFailed` | `Connecting(ResolvingGateway)` if failover may try another source, otherwise `Blocked` | `PrepareUpstream`, or none (`retry_at` lives on `Blocked`) |
| `Connecting` | `NoProxyLeft` | `Blocked(NoProxyForCountry)`, or the last failure if there was one | none (`retry_at` set if there was one) |
| `Connecting`, `Connected` | `TunnelFailed` | `Blocked(TunnelFailed)` | none (`retry_at` set on `Blocked`) |
| `Connected`, `Blocked` | `Recheck` | `Connecting(Blocking)` | `ApplyBlock` |
| `Connecting`, `Connected`, `Blocked` | `CapReached`, `Offline` | `Blocked` | none |
| `Connecting`, `Connected` | `UpstreamFailed(DataCapReached)` | `Blocked(DataCapReached)`, without failover | none |
| `Blocked(DataCapReached)` | `CapCleared` | `Connecting(Blocking)` | `ApplyBlock` |
| any except `Disconnected` without `resume` | `Disconnect` | `Disconnecting` | `CloseTunnel` |
| `Disconnecting` | `TornDown` | `Disconnected { blocking: false }` | `ApplyBlock` if Ekorre blocks while idle, otherwise `ReleaseFirewall` |
| `Disconnected` without `resume` | `SettingsChanged`, when `blocking` differs from the settings | `Disconnected { blocking: false }` | the same |
| `Disconnected` without `resume` | `FirewallReady`, if Ekorre blocks while idle | `Disconnected { blocking: true }` | none |
| `Connecting`, `Blocked` | `SignIn` | `Disconnected { resume }` | `CloseTunnel`, `ApplySignIn` |
| `Disconnected { resume }` | `SignInExpired` | `Connecting(Blocking)` | `ApplyBlock` |
| any | `FirewallFailed` | `Error(FirewallFailed)` | none |

- Pairs not listed change nothing.
- Ekorre blocks while idle when `block_when_disconnected` is on and the mode is `Tunnel`. System-proxy mode has no firewall, so it cannot block. `TornDown` applies the block again because the firewall may still hold the sign-in policy, which lets web traffic out.
- The daemon sends `SettingsChanged` after every `set_settings`. For a new `mode` while connected it also sends `Connect` (section 6.7).
- After `Connect` with another mode, the daemon closes what the old mode opened before it carries out `OpenTunnel`.
- `OpenTunnel` does nothing when the tunnel is already open, so a new country keeps the TUN and engine.
- Apps get no route through the proxy until the state is `Connected`. The exit check calls `Connector` directly.
- A failed exit check blocks only when the proxy itself is unreachable or rejects the login. If the proxy cannot reach the check service, refuses it or gets no answer in time, connect with `exit: None`, show "Exit not checked" and try again every 60 seconds. The daemon repeats this check itself and reports `ExitChecked` with the same attempt. A `Recheck` would interrupt working traffic.
- In system-proxy mode `ApplyBlock` succeeds without a firewall, and `OpenTunnel` starts the open listener and sets the desktop proxy.
- Retry delays are 2, 5, 15, 30 and then 60 seconds. They start over after a success and after `Connect`. `AuthRejected`, `NoProxyForCountry` and `DataCapReached` do not retry by themselves.
- `protection` is `FullDevice` only for `Connected` in tunnel mode and `ProxyAwareAppsOnly` only for `Connected` in system-proxy mode. It is `Blocking` for other tunnel-mode states with the block in place and for `Disconnected { blocking: true }`. Everything else is `None`, including `Error`, `Disconnecting` and `Connecting(Blocking)`, where the state alone cannot prove that the block is in place. Build every `Status` with `Status::new(state)`.

### 4.6 GeoIP

```rust,ignore
impl GeoDb {
    pub fn open(path: &Path) -> Result<Self, GeoDbError>;
    pub fn country(&self, ip: IpAddr) -> Option<CountryCode>;
}
```

The country is at `country.iso_code`. A missing record, a record that cannot be read, and a code that is not a country (DB-IP uses `ZZ`) all give `None`.

## 5. Local IPC

| Platform | Address | Access |
|---|---|---|
| Linux | `/run/ekorre/ekorred.sock` | Socket mode 0666. The daemon reads the peer UID from the kernel and closes connections it does not allow |
| macOS | `/var/run/ekorre/ekorred.sock` | Same |
| Windows | `\\.\pipe\dev.micr.ekorre` | Pipe DACL: SYSTEM, Administrators and the installing user's SID |

- The daemon checks the peer UID before accepting requests. For an unauthorized peer, it reads up to one request line (within a 2-second limit and a separate 32-connection cap so unauthorized peers cannot starve allowed clients), replies with `forbidden` carrying that request's ID (or 0 if the peer sends nothing valid), and closes the connection. `Client::connect` returns it as `Refused`.
- At most 32 connections may be open that have not said `hello`. The daemon closes further ones at once. A connection has 10 seconds for its `hello`.
- The allowed UIDs are root, the daemon's own UID, and those in `access.json` in the state directory. The installer adds the desktop user with `ekorred authorize <user>`, which needs root. No IPC request can change the list.
- Each message is one line of JSON that ends in `\n`, at most 1 MiB. `serde_json` escapes newlines inside strings, so a line is always a whole message.
- The first request must be `hello` with the same `PROTOCOL_VERSION`. All binaries ship together, so a mismatch means a broken install and returns `protocol_mismatch`.
- Replies carry the request `id` and may arrive out of order. Events start after `subscribe`.
- No message carries a program path, shell text or firewall rule.

```rust
pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientMessage { pub id: u64, pub request: Request }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServerMessage {
    Response { id: u64, outcome: Outcome },
    Event { event: Event },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome { Ok(Response), Error(IpcError) }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Hello { protocol: u32 },
    Subscribe,
    GetStatus,
    Connect { country: CountryCode },
    Disconnect,
    /// Allows direct DNS and web traffic for 1 to 10 minutes, then reconnects.
    SignInToNetwork { minutes: u8 },
    ListCountries,
    ListSources,
    ListTemplates,
    /// With `dry_run` nothing is saved. Otherwise every `parsed` row is saved.
    Import { text: Secret, default_scheme: Scheme, country: Option<CountryCode>, dry_run: bool },
    AddAccount { account: NewAccount },
    RemoveSource { source: SourceId },
    SetCountry { source: SourceId, country: Option<CountryCode> },
    Probe { source: SourceId, country: Option<CountryCode> },
    GetUsage,
    GetSettings,
    SetSettings { settings: Settings },
    ExportConfig { include_secrets: bool },
    /// Replaces the whole configuration.
    ImportConfig { document: ConfigExport },
    /// The lease ends with `CloseLease` or when this connection closes.
    OpenLease { country: CountryCode },
    CloseLease { lease: Uuid },
    /// Asks GitHub for the newest release: through the proxy of the tunnel while connected, and
    /// directly while disconnected. Refused while Ekorre blocks traffic.
    CheckForUpdate,
    /// Fetches and checks the newest release, the same way.
    PrepareUpdate,
    /// Starts to install the version that `PrepareUpdate` got for this client. When it works, the
    /// daemon stops and a newer one takes its place. Otherwise `UpdateFailed` follows.
    InstallUpdate { version: String },
    /// Reconnect only the active source in the same country, with a new session token.
    ChangeSession { source: SourceId, country: CountryCode, mode: SessionMode, minutes: Option<u16> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Welcome { protocol: u32, daemon_version: String, installs_updates: bool },
    Done,
    Status { status: Status },
    Countries { countries: Vec<CountryEntry> },
    Sources { sources: Vec<SourceView> },
    Templates { templates: Vec<ProviderTemplate> },
    ImportReport { rows: Vec<ImportRow> },
    SourceAdded { source: SourceId },
    ProbeReport { report: ProbeReport },
    Usage { usage: Usage },
    Settings { settings: Settings },
    Config { document: ConfigExport },
    Lease { lease: Lease },
    /// Three numbers, such as "0.1.2". It can be the version that is installed.
    LatestRelease { version: String },
    /// The new desktop app, which the client puts in place before `InstallUpdate`. Only on macOS.
    UpdateReady { version: String, app: Option<PathBuf> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    StatusChanged { status: Status },
    UsageChanged { usage: Usage },
    InventoryChanged,
    SettingsChanged { settings: Settings },
    /// At most once per port in each connection.
    PortRefused { port: u16 },
    /// Another VPN is active, for example "Tailscale".
    VpnConflict { name: String },
    /// The daemon closed this lease and its port, for example because its proxy was removed or got
    /// another country. Every subscriber hears it, so a client ignores a lease that is not its own.
    LeaseEnded { lease: Uuid },
    /// The installer of an update ended, and this daemon still runs. `reason` is a whole sentence.
    UpdateFailed { reason: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Status { pub state: TunnelState, pub protection: Protection, pub session: Option<IpSession> }
pub struct IpSession { pub mode: SessionMode, pub minutes: Option<u16>, pub limits: Option<[u16; 2]> }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CountryEntry {
    /// `None` groups sources whose country is still unknown.
    pub country: Option<CountryCode>,
    pub sources: u32,
    pub disputed: bool,
    /// No proxy is set to this country, but Ekorre can ask a provider for it. Left out when `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_request: bool,
}

/// What clients may see of a source. Never a password.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceView {
    pub id: SourceId,
    /// `host:port`, or the template name for an account.
    pub label: String,
    pub scheme: Scheme,
    pub username: Option<String>,
    pub countries: Vec<CountryCode>,
    pub documented_ports: Vec<u16>,
    pub last_probe: Option<ProbeReport>,
    /// Omitted in JSON when `false` to keep 1,000-proxy lists under the 1 MiB frame cap.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_account: bool,
    pub country_override: Option<CountryCode>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewAccount {
    #[serde(flatten)]
    pub spec: AccountSpec,
    /// Empty when the template uses none.
    pub password: Secret,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportRow { pub line: u32, pub outcome: ImportOutcome }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ImportOutcome {
    Parsed { scheme: Scheme, host: String, port: u16, username: Option<String>, has_password: bool },
    /// Each reading as `host:port`, in the order they appear on the line.
    Ambiguous { readings: Vec<String> },
    Invalid { reason: ImportError },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportError { UnknownScheme, MissingPort, BadPort, BadHost, BadEncoding, Duplicate }

/// The export file is this value as JSON. `secrets` is absent unless the user asked for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigExport {
    pub config: Config,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<BTreeMap<SourceId, Secret>>,
}

/// One loopback port. It speaks SOCKS5 and HTTP and always requires this login.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lease {
    pub id: Uuid,
    pub country: CountryCode,
    pub host: IpAddr,
    pub port: u16,
    pub username: String,
    pub password: Secret,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcError { pub code: ErrorCode, pub message: String }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Forbidden, ProtocolMismatch, InvalidRequest, NotFound, NoProxyForCountry,
    InvalidTemplate, InvalidConfig, SecretStoreFailed, Internal,
}
```

Client messages:

<!-- wire: ClientMessage -->
```json
{"id":1,"request":{"type":"hello","protocol":1}}
{"id":2,"request":{"type":"subscribe"}}
{"id":3,"request":{"type":"connect","country":"SE"}}
{"id":4,"request":{"type":"import","text":"203.0.113.7:8080:alice:s3cret","default_scheme":"http","country":null,"dry_run":true}}
{"id":5,"request":{"type":"probe","source":"6f0c9a52-3c1e-4a4e-9a53-0d2a5f1c7b10","country":"SE"}}
{"id":6,"request":{"type":"open_lease","country":"DE"}}
```

Daemon messages:

<!-- wire: ServerMessage -->
```json
{"kind":"response","id":1,"outcome":{"ok":{"type":"welcome","protocol":1,"daemon_version":"0.1.0","installs_updates":true}}}
{"kind":"response","id":2,"outcome":{"ok":{"type":"done"}}}
{"kind":"event","event":{"type":"status_changed","status":{"state":{"phase":"connecting","country":"SE","mode":"tunnel","stage":"checking_exit"},"protection":"blocking"}}}
{"kind":"event","event":{"type":"status_changed","status":{"state":{"phase":"connected","country":"SE","mode":"tunnel","source":"6f0c9a52-3c1e-4a4e-9a53-0d2a5f1c7b10","exit":{"ip":"198.51.100.24","country":"SE","verdict":"match","observed_at":1798118830000},"since":1798118830120},"protection":"full_device"}}}
{"kind":"event","event":{"type":"status_changed","status":{"state":{"phase":"blocked","country":"SE","mode":"tunnel","reason":{"type":"upstream_failed","failure":{"type":"auth_rejected"}},"retry_at":null},"protection":"blocking"}}}
{"kind":"response","id":4,"outcome":{"ok":{"type":"import_report","rows":[{"line":1,"outcome":{"type":"parsed","scheme":"http","host":"203.0.113.7","port":8080,"username":"alice","has_password":true}}]}}}
{"kind":"response","id":6,"outcome":{"ok":{"type":"lease","lease":{"id":"0b7f3d0e-6c55-4a0b-8a53-3f5a3a1f2c11","country":"DE","host":"127.0.0.1","port":49731,"username":"k3v9","password":"b1946ac92492d234"}}}}
{"kind":"response","id":3,"outcome":{"error":{"code":"no_proxy_for_country","message":"No proxy is set up for Sweden."}}}
{"kind":"event","event":{"type":"port_refused","port":993}}
{"kind":"event","event":{"type":"lease_ended","lease":"0b7f3d0e-6c55-4a0b-8a53-3f5a3a1f2c11"}}
```

`ekorre_core::ipc::Client` is the only client. It is blocking, so the CLI, native host and UI thread can all use it:

```rust,ignore
impl Client {
    pub fn connect(address: &IpcAddress) -> Result<(Client, Events), ClientError>; // sends hello
    pub fn call(&self, request: Request) -> Result<Response, ClientError>;
    // Plus typed wrappers for every Request variant (`status`, `connect_to`, `disconnect`, etc.).
}
// Events: Iterator<Item = Event>, ends when the daemon goes away.
// ClientError: Unreachable, Disconnected, TooLong, UnexpectedReply, Refused(IpcError)

pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024; // with the newline
pub fn encode_line(message: &impl Serialize) -> Result<Vec<u8>, FrameError>;
pub fn decode_line<T: DeserializeOwned>(line: &[u8]) -> Result<T, FrameError>;
pub fn read_line<T: DeserializeOwned>(reader: &mut impl BufRead) -> Result<Option<T>, FrameError>;
```

- Dropping the `Client` closes the connection, ends its leases and ends `Events`. Keep it for as long as events are wanted.
- `call` has no time limit. The daemon must answer every request.
- The daemon uses `encode_line` and `decode_line` on its async streams, and must stop reading a line at `MAX_MESSAGE_BYTES`.
- `IpcAddress::system()` gives the address in the table, and `IpcAddress::new(path)` gives any other.

`EKORRE_SOCKET` overrides the address in debug builds only.

## 6. `ekorre-net` and `ekorred`

### 6.1 Connector

```rust,ignore
pub enum Target { Domain(String, u16), Ip(SocketAddr) }

pub struct ConnectError { pub failure: UpstreamFailure, pub scope: Scope }
/// `Proxy`: the proxy cannot be reached or logged in to, or the data cap stops all traffic.
/// `Target`: this one destination failed.
pub enum Scope { Proxy, Target }

pub fn platform_tls() -> Result<Arc<TlsConfig>, rustls::Error>;

impl Connector {
    pub fn new(dialer: Dialer, meter: Meter, tls: Arc<TlsConfig>) -> Self;
    pub async fn connect(&self, via: &UpstreamProxy, to: &Target) -> Result<ProxiedStream, ConnectError>;
    pub async fn associate_udp(&self, via: &UpstreamProxy) -> Result<ProxiedUdp, ConnectError>;
    pub fn reports(&self) -> broadcast::Receiver<Report>; // every failed connection, with its proxy
}
```

- `Dialer` opens every upstream socket and marks it (section 6.5). No other code opens an outbound socket.
- Domains go to the proxy unresolved.
- HTTP and HTTPS upstreams use `CONNECT` for every port, including 80. Send Basic auth on the first request.
- `tls` serves the connection to an HTTPS proxy and the exit check. The daemon passes `platform_tls()`, which trusts what the operating system trusts. Only tests pass anything else. There is no option to skip verification.
- `Meter` counts both directions. When the cap is reached it closes live streams and returns `DataCapReached` for new ones.
- Dial and handshake share one 15 second limit. A proxy that took the login has 5 seconds to answer `UDP ASSOCIATE`. After that it counts as `UdpUnsupported`, and TCP goes on.
- If `UDP ASSOCIATE` returns the address `0.0.0.0` or `::`, use the proxy's own IP. If it returns any other IP than the proxy's, report `UdpUnsupported`, because the firewall admits only the proxy.

| Upstream reply | Failure |
|---|---|
| HTTP 407, SOCKS5 auth failure, SOCKS4 `0x5C` or `0x5D` | `AuthRejected` |
| HTTP 403 or SOCKS5 `0x02`, target port other than 80 or 443 | `PortRefused { port }` |
| HTTP 403 or SOCKS5 `0x02`, port 80 or 443 | `TargetRefused` |
| HTTP 502, 503 or 504, SOCKS5 `0x01` and `0x03` to `0x06`, SOCKS4 `0x5B` | `Unreachable` |
| SOCKS5 `0x02`, `0x07` or no answer on UDP ASSOCIATE, or any UDP over HTTP or SOCKS4 | `UdpUnsupported` |
| Anything else | `Protocol` |

The same failure can have either scope. `Unreachable` is `Proxy` when nobody answers at the proxy's address, and `Target` when the proxy answers that it cannot reach the destination. A time limit that runs out after the proxy has heard of the destination is `Target`, because the destination may be slow. Before that, during the dial, TLS or the SOCKS5 login, it is `Proxy`.

Only `Scope::Proxy` can end a connection. The daemon then reports `UpstreamFailed` to the state machine, and failover may follow. `Scope::Target` concerns that one request.

### 6.2 Loopback server

```rust,ignore
pub enum Access { Login(Credentials), Open }

impl LoopbackServer {
    pub async fn bind(access: Access, route: watch::Receiver<Option<UpstreamProxy>>, connector: Connector)
        -> io::Result<LoopbackServer>; // 127.0.0.1, port chosen by the OS, closes on drop
    pub fn addr(&self) -> SocketAddr;
}
```

- The first byte picks the protocol: `0x05` is SOCKS5, anything else is HTTP.
- **With `Login`, select SOCKS5 method `0x02` or refuse.** `tun2proxy` offers `[0x00, 0x04, 0x64, 0x02]`, so a server that takes the first offer would accept clients with no login.
- `Open` exists only while system-proxy mode is connected.
- `route` holds the current upstream. `None` refuses every connection. Failover and country changes replace the value, so the TUN and the engine keep running. A change closes the connections of the old upstream, because they would still leave from the old country.
- HTTP serves `CONNECT` and absolute-form requests (`GET http://host/path`). For the second kind, rewrite to origin form, drop `Proxy-*` headers, add `Connection: close` and tunnel to port 80.
- Each connection serves one absolute-form request. A program that kept it would send the request for the next site, with its cookies, to the server of this one. So the server gets the request up to the end that its `Content-Length` or `Transfer-Encoding: chunked` gives, and nothing after it. A request whose end can be read in two ways gets `400`.
- The answer gets `Connection: close` in place of its `Connection`, `Keep-Alive` and `Proxy-Connection` headers, whatever the server says. Interim answers (1xx, except 101) pass unchanged. An answer that is not HTTP/1 becomes `502`. The request and the answer move at the same time, so a long upload cannot block a server that already answers.
- UDP ASSOCIATE replies with a concrete `127.0.0.1:port`. `tun2proxy` gets no data back through a `0.0.0.0` reply.
- Refused ports go to the daemon, which emits `port_refused`.

### 6.3 Engine

The API below was compiled and run at version 0.8.10:

```rust,ignore
// tun2proxy::run<D>(device: D, mtu: u16, args: Args, shutdown_token: CancellationToken) -> tun2proxy::Result<usize>
//     where D: AsyncRead + AsyncWrite + Unpin + Send + 'static
use tun2proxy::{ArgDns, Args, CancellationToken, ProxyParameters, ProxyType, UserKey};

let args = Args {
    proxy: ProxyParameters::new(ProxyType::Socks5, Some(loopback_addr.into()), Some(UserKey::new(user, pass))),
    dns: ArgDns::Virtual,
    dns_addr: "9.9.9.9".parse()?,   // MX, TXT and SRV lookups, sent over TCP through the proxy
    setup: false,                   // the default is true outside Linux and would change routes
    ipv6_enabled: true,
    max_sessions: 8192,             // the default is 200, shared by TCP, UDP and DNS
    ..Args::default()
};
let engine = tokio::spawn(tun2proxy::run(device, 1500, args, token.clone()));
```

- Call `run`, never `general_run_async`. The second one creates its own TUN device and can edit routes.
- `Args` has no constructor. The struct update form above is the supported way in.
- `ProxyType::Mixed`, or `addr: None` with a real proxy type, panics.
- `run` returns when the device fails. Treat any return before cancellation as `TunnelFailed`.
- Cancelling the token ended `run` with `Ok(0)`.
- Virtual DNS hands out IPv4 addresses from `198.18.0.0/15`, starting at `198.18.0.0`. AAAA queries get an empty answer, so named hosts always reach the proxy by name. IPv6 literals reach it as IPv6 addresses.
- It answers UDP port 53 to any address that enters the TUN.
- A refused UDP flow is silent: the probe waited 1.5 s without an answer or ICMP error. The firewall rejects UDP instead (section 6.5).
- One session uses up to six file descriptors, so `max_sessions` 8192 needs a limit of 65536. Set it in the service definition.

TUN addresses: `10.255.77.2/30` with gateway `10.255.77.1`, and `fd65:6b6f:7272::2/126`. The name is `ekorre0`, except on macOS, where the system picks a `utun` name.

### 6.4 Platform seam

```rust,ignore
pub trait PlatformNetwork: Send + Sync + 'static {
    /// Replaces the whole policy in one step. On failure the previous policy stays.
    async fn apply_firewall(&self, policy: &FirewallPolicy) -> Result<(), PlatformError>;
    /// Whether a policy from an earlier run or from the boot unit is still loaded.
    async fn is_firewall_loaded(&self) -> bool;
    /// Blocks from the next boot on, before the daemon starts. `lan` keeps local traffic going, so
    /// that a network folder still mounts. Unsupported on macOS.
    async fn set_boot_block(&self, enabled: bool, lan: bool) -> Result<(), PlatformError>;
    /// Routes these addresses around the tunnel. Replaces the previous set.
    async fn pin_upstreams(&self, upstreams: &[IpAddr]) -> Result<(), PlatformError>;
    /// Creates the TUN, its addresses, routes and DNS.
    async fn open_tunnel(&self) -> Result<tun::AsyncDevice, PlatformError>;
    /// Restores routes and DNS, also those left by an earlier run. Safe to call twice.
    async fn close_tunnel(&self) -> Result<(), PlatformError>;
    /// Identifies a socket as the daemon's own before it connects.
    fn mark(&self, socket: &socket2::Socket) -> io::Result<()>;
    /// `None` restores the user's previous setting, also one saved by an earlier run.
    async fn set_system_proxy(&self, user: &SessionUser, proxy: Option<SocketAddr>) -> Result<(), PlatformError>;
    /// Resolvers in use before the tunnel opened.
    fn system_resolvers(&self) -> Vec<IpAddr>;
    fn events(&self) -> broadcast::Receiver<PlatformEvent>; // Woke, RouteChanged, Offline, Online, VpnConflict(name)
}

pub enum FirewallPolicy {
    Open,
    /// Every policy except `Open` also admits the daemon's own lookups to `system_resolvers()`.
    /// When `tunnel` is `Some`, daemon packets are still refused on that interface so lookups
    /// never hit virtual DNS while a tunnel stays open during a reconnect.
    Block { upstreams: Vec<IpAddr>, lan: bool, tunnel: Option<String> },
    Tunnel { interface: String, upstreams: Vec<IpAddr>, lan: bool, allow_udp: bool },
    /// Direct DNS, and TCP to ports 80, 443, 8080 and 8443. Nothing else.
    SignIn,
}
```

Real traits need `-> impl Future + Send` in place of `async fn` if the daemon spawns these calls. Tests use a recording implementation, not a mock library.

### 6.5 Linux

**Routes.** Add `0.0.0.0/1`, `128.0.0.0/1`, `::/1` and `8000::/1` through `ekorre0`, and pin each upstream as `/32` or `/128` through the old gateway. For the duration of each proxy hostname lookup, `ekorred` also pins `system_resolvers()` around the tunnel and unpins them as soon as the lookup finishes, so off-link resolvers (such as `1.1.1.1`) work on country switches and leases while other apps can still reach those addresses through the tunnel. Leave the default route alone. Add no policy-routing rule: a mark used for routing breaks under `rp_filter=1`, while a pinned route does not.

**Firewall.** The daemon sets `SO_MARK` to `0x656b6f72` on its upstream sockets. The mark identifies the socket to the firewall and does nothing else. Setting it needs `CAP_NET_ADMIN` or `CAP_NET_RAW`, so an ordinary app cannot borrow the exemption. Load the table in one `nft` transaction, starting with `add table` and `delete table` so the replacement is atomic:

```nft
add table inet ekorre
delete table inet ekorre
table inet ekorre {
  set upstream4 { type ipv4_addr; elements = { 203.0.113.7 } }
  set upstream6 { type ipv6_addr; }
  set resolver4 { type ipv4_addr; elements = { 192.168.1.1 } }
  set resolver6 { type ipv6_addr; }
  set lan4 { type ipv4_addr; flags interval; elements = { 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 169.254.0.0/16, 224.0.0.0/4, 255.255.255.255 } }
  set lan6 { type ipv6_addr; flags interval; elements = { fe80::/10, fc00::/7, ff02::/16 } }

  chain output {
    type filter hook output priority filter; policy drop;
    oifname "lo" accept
    meta mark 0x656b6f72 oifname "ekorre0" reject with icmpx port-unreachable
    meta mark 0x656b6f72 ip daddr @upstream4 accept
    meta mark 0x656b6f72 ip6 daddr @upstream6 accept
    meta mark 0x656b6f72 ip daddr @resolver4 meta l4proto { tcp, udp } th dport 53 accept
    meta mark 0x656b6f72 ip6 daddr @resolver6 meta l4proto { tcp, udp } th dport 53 accept
    oifname "ekorre0" meta l4proto udp th dport 53 accept
    oifname "ekorre0" meta l4proto udp reject with icmpx port-unreachable
    oifname "ekorre0" accept
    udp sport 68 udp dport 67 accept
    udp sport 546 udp dport 547 accept
    icmpv6 type { nd-neighbor-solicit, nd-neighbor-advert, nd-router-solicit } accept
    meta l4proto { tcp, udp } th dport { 53, 853 } reject with icmpx admin-prohibited
    ip daddr @lan4 accept
    ip6 daddr @lan6 accept
    reject with icmpx admin-prohibited
  }

  chain forward {
    type filter hook forward priority filter; policy drop;
    oifname "ekorre0" accept
    iifname "ekorre0" ct state established,related accept
  }
}
```

- The second rule keeps the daemon's own sockets out of the tunnel. If a pinned route is missing, a connection to the proxy would otherwise enter the tunnel and dial itself for ever.
- `Block` omits the `ekorre0` accept and UDP lines, and keeps the daemon anti-loop line while a tunnel is open. `allow_udp` omits the UDP reject. `lan: false` omits the two `lan` lines.
- The port 53 and 853 reject comes before the LAN lines, so LAN access never opens DNS to the router.
- An app that sends rejected UDP gets `EPERM` at once, which lets a browser drop QUIC and use TCP.
- The `forward` chain covers containers and virtual machines.
- The table outlives the daemon. A crash therefore leaves traffic blocked, and systemd restarts the daemon.
- Another program can clear every table, and `nftables.service` does so when it starts. The daemon watches for that, loads its table again and checks the exit again.

**DNS.** With `systemd-resolved` running, set the link's DNS to `10.255.77.1` and its domain to `~.` through `org.freedesktop.resolve1`. Otherwise replace `/etc/resolv.conf` and restore it on close.

**Gateway lookup.** The daemon resolves the proxy hostname itself with `hickory-proto`, over a marked socket to `system_resolvers()`. It repeats the lookup on every connect and recheck. With `systemd-resolved`, read the servers from `/run/systemd/resolve/resolv.conf`, because `/etc/resolv.conf` names only the local stub. If a host configures only local loopback DNS forwarders (such as `127.0.0.55` or `127.0.0.1`), which Ekorre's firewall blocks, `system_resolvers()` falls back to `9.9.9.9` and `1.1.1.1` for proxy-gateway lookups only.

**Boot.** `ekorre-boot-block.service` runs before `network-pre.target` and loads `/var/lib/ekorre/boot.nft` when that file exists. `set_boot_block` writes or removes the file. In tunnel mode the daemon enables it while `auto_connect` or `block_when_disconnected` is set. The file admits local traffic when `allow_lan` is on, and no proxy, because the daemon has not looked one up yet.

**Events.** Sleep comes from logind `PrepareForSleep`, routes from rtnetlink, and lost rules from `nft monitor`.

**Service.** `CapabilityBoundingSet=CAP_NET_ADMIN CAP_NET_RAW CAP_SETUID CAP_SETGID`, `LimitNOFILE=65536`, `Restart=always`, `StateDirectory=ekorre` with mode 0700, `RuntimeDirectory=ekorre`, `DeviceAllow=/dev/net/tun rw`. Without the last one, `ProtectClock=yes` in systemd 247 to 251 also closes the tunnel device.

### 6.6 macOS, Windows and the desktop proxy

Linux `systemd` units and `.deb` packaging (`ekorred.service`, `ekorre-boot-block.service`, `nft` flush recovery, `SIGKILL` restart, reboot boot-block, and `reset-network`) have been verified in Debian 12 PID 1 `systemd` containers. macOS (`Ekorre.app` + `.dmg`, `com.ekorre.daemon.plist`, `KeepAlive` respawn, `event=Woke` on pause/resume, `pf`, `utun`, `route`, `SCDynamicStore`, `networksetup`, System Keychain, live interactive `Ekorre.app` Metal window + menu bar tray, and `ekorre-nmh` relay) has been verified live on a macOS 27.2.1 ARM64 VM. Windows (`install-service.ps1`, Windows service, named pipe, DPAPI, WFP runtime and boot-time/persistent filters across a real power-cycle reboot, in-process COM/WMI Hyper-V firewall policy toggle against a registered VM creator, Wintun, `CreateIpForwardEntry2` host-route pinning, WinINET, live `ekorre-ui.exe` window + system tray, and real Microsoft Edge paired extension through `ekorre-nmh.exe`) has been verified live on a Windows 11 Pro 26H2 ARM64 VM. Recovery from hibernation also ran live there, with no direct connection. WSL2 traffic was seen blocked by the same setting on a physical Windows 11 laptop. Sleep on a physical Windows machine remains untested.

| Need | macOS | Windows |
|---|---|---|
| Service | launchd daemon | Windows service through `windows-service` |
| TUN | `utun` from the `tun` crate | Wintun from the `tun` crate, with the signed DLL beside the binary |
| Firewall | `pf` anchor `dev.micr.ekorre` through `pfctl` | WFP provider and sublayer with fixed GUIDs, changed in one transaction |
| Daemon identity | `pf` rule on `user root` and the upstream address | WFP condition on the daemon's application ID and the upstream address |
| Routes | Same split routes, through `/sbin/route` | Same split routes. Set the IPv4 and IPv6 interface metric to 1 |
| Boot block | Not possible. Say so in the app | Persistent WFP filters |
| Hyper-V and WSL | Not applicable | The default outbound action of the Hyper-V firewall, on Windows 11 22H2 or later: `Block` while a policy holds, `NotConfigured` for `Open`. Windows registers only WSL there, so ordinary Hyper-V machines are not covered. The file `guest-block` lists the settings that Ekorre changed, and only those are lifted, so a block of the user stays. Windows keeps the setting across a reboot, so every `Open` lifts it, whatever the daemon remembers, and so does a start that finds no filters. Warn on older systems |
| Sleep | A gap between the wall clock and the clock that stops during sleep, looked for every 3 seconds. The block holds until then | `SERVICE_CONTROL_POWEREVENT` |

Desktop proxy, set for the user whose client sent `connect`:

| Platform | Method |
|---|---|
| Linux | Run `gsettings` (GNOME) or `kwriteconfig6` (KDE) as that UID on that user's session bus, with fixed argument lists. Also set the proxy variables for programs that the user's systemd starts from then on |
| macOS | `networksetup`, which applies to the whole machine |
| Windows | WinINET values under that user's SID in `HKEY_USERS`, then a settings-changed broadcast |

Save the previous values in the state directory first, and restore them on disconnect or at the next start. If the daemon dies, apps meet a closed port and fail instead of going direct.

A restore can fail, most often after a reboot, because the daemon starts before the user logs in and `/run/user/<uid>` does not exist yet. The daemon then tries again every two seconds and whenever a client connects, until it succeeds. `system-proxy.json` stays until then. On Linux a restore also waits for the session bus, because without one `gsettings` reports success and saves nothing. A new connection in system-proxy mode ends the attempts.

### 6.7 `ekorred`

One task owns `Machine`, the config and the leases. Everything else sends it messages, so there are no shared locks. IPC connections and effects run as separate tasks and report back.

**Start order.**

1. Ask `is_firewall_loaded`. If rules from an earlier run or from the boot unit are there, apply `Block` without local traffic.
2. Read the config and open the secret store. Apply `Block` with the user's `allow_lan` if the rules were there or `block_when_disconnected` asks for it.
3. Close a tunnel and restore a desktop proxy that an earlier run left behind. If the desktop is not there yet, go on and try again later (section 6.6).
4. Open the IPC socket.
5. Connect. If rules were loaded in step 1, go on with the country in `connection.json`. Otherwise use `auto_connect`. Without either, release the rules.
6. Tell systemd that the service is ready.

If the config cannot be read, enter `Error(ConfigUnreadable)` and leave any block in place. Step 5 covers a crash and a reboot alike: the alternatives are a silent leak, and a machine that stays offline for no visible reason.

**Stop.** On a stop signal, leave the firewall as it is unless the state is `Disconnected { blocking: false }`. `ekorred reset-network` (root) removes every rule, route and setting that Ekorre made. Uninstallers run it.

**Wake.** Treat every wake and route change as `Recheck`. The block goes up before any check, and the state is `Connected` again only after a new exit check.

**Leases.** A lease works in any state, including `Disconnected`, and counts toward the cap. It ends with its IPC connection. Its upstream is pinned and allowed like any other, so a browser can use another country while the tunnel is up. The daemon closes a lease when its proxy is removed or gets another country, and every lease when the configuration is replaced. Each closed lease gives a `lease_ended` event. If one of these changes comes while a lease is still opening, the daemon discards it and opens another from the new configuration, or refuses if no proxy is left for the country. When the daemon itself stops, the connection ends, and that ends every lease.

**Settings.** A changed `mode` while connected starts a new connect to the same country. A changed `allow_lan` reapplies the firewall policy.

**Failover.** Order the sources for a country as follows: no failure in the last ten minutes first, then most recent success. Never change the country.

**Files** live in `/var/lib/ekorre`, `/Library/Application Support/Ekorre` or `%ProgramData%\Ekorre`. Write to a temporary file, sync it, then rename.

| File | Content |
|---|---|
| `config.json` | Proxies, accounts and settings, without passwords |
| `access.json` | The users who may connect. Only `ekorred authorize` writes it |
| `usage.json` | The bytes of this month |
| `probes.json` | The last probe of each proxy. For a proxy without a set country, its country comes from here |
| `connection.json` | The country that the user is connected to, from `connect` until `disconnect` |
| `system-proxy.json` | The desktop proxy settings from before Ekorre changed them |

A damaged `config.json` stops the daemon from connecting. The others count as missing when they are damaged. The platform code keeps files of its own beside them, such as `boot.nft` on Linux.

**Secrets.** `get`, `put` and `delete` by `SourceId`. A password goes together with its source, also when an imported configuration leaves the source out. An import without passwords keeps those of the sources that stay.

| Platform | Store |
|---|---|
| macOS | System keychain, service `dev.micr.ekorre` |
| Windows | `secrets.json`, encrypted with DPAPI for SYSTEM, in a folder that only SYSTEM and Administrators can open |
| Linux | `secrets.json`, mode 0600, owned by root |

Every user may create folders in `%ProgramData%`, so someone can make `%ProgramData%\Ekorre` before the installer does. The installer takes the folder over and replaces its rights in one step, so that only SYSTEM and Administrators have any and the folder never inherits those of `%ProgramData%` again. Then it deletes `access.json` and every file that another person owns. If another person owned the folder, it deletes every file in it.

The Linux file protects against other users, not against someone who reads the disk. The app says so and recommends disk encryption.

**Logs.** Never log a host, username, password, target or exit IP. Name sources by the first eight characters of their ID.

### 6.8 `ekorre-cli`

Binary `ekorre`. Most commands send one request and print its reply. `connect`, `disconnect` and `status --watch` also subscribe. `mode` and `settings` read the settings and write them back. `probe` first lists the proxies. `templates` needs no daemon.

```text
ekorre status [--watch]
ekorre import [FILE|-] [--scheme http|https|socks4|socks5] [--country CC] [--dry-run]
ekorre templates
ekorre account add (--template ID | --template-file FILE) [--username NAME] --country CC[,CC...]
                   [--password-file FILE|-] [--scheme SCHEME] [--port PORT] [--session sticky|rotating]
ekorre sources
ekorre countries
ekorre connect <CC>
ekorre disconnect
ekorre probe [SOURCE_ID] [--country CC]
ekorre usage
ekorre mode [tunnel|system-proxy]
ekorre wifi-signin [--minutes 1-10]
ekorre settings [--lan on|off] [--block-when-disconnected on|off] [--failover on|off]
                [--cap SIZE|off] [--auto-connect CC|off] [--exit-check-url URL]
ekorre config export [FILE] [--include-secrets] [--force]
ekorre config import <FILE|-> [--yes]
```

`SOURCE_ID` is an ID from `ekorre sources`, or the start of one. Without it, `probe` tests every proxy. `import` and `account add` read stdin when no file is named. An exported file belongs to its owner alone (mode 0600), also when the window writes it.

`--json` prints the `Response` value, one on each line. `wifi-signin` and `config` do not have it. `connect` returns when the state is `connected` or `blocked`. Exit codes: 0 success, 1 failure, 2 bad usage, 3 daemon unreachable, 4 blocked. Passwords come from a file or stdin, never from an argument.

## 7. Native messaging

Host name: `dev.micr.ekorre`. Each message is JSON with a 32-bit length prefix in native byte order, which is little endian on every supported platform. Browsers reject host messages above 1 MB. The host refuses incoming messages above 64 KiB.

The host carries countries, status and leases. It has no request that can connect, disconnect, import or read settings, and no field that could hold a user's proxy password.

```rust
pub const NMH_PROTOCOL_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionMessage { pub id: u64, pub request: ExtensionRequest }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExtensionRequest {
    /// Must come first. Status events follow the reply.
    Hello { protocol: u32 },
    /// Keep the braces. serde ignores `deny_unknown_fields` on a variant without them, and this
    /// enum must reject any extra field, such as a password.
    ListCountries {},
    OpenLease { country: CountryCode },
    CloseLease { lease: Uuid },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HostMessage {
    Response { id: u64, outcome: HostOutcome },
    Event { event: HostEvent },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostOutcome { Ok(HostResponse), Error(IpcError) }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostResponse {
    Welcome { protocol: u32, desktop: DesktopStatus },
    Countries { countries: Vec<CountryCode> },
    Lease { lease: Lease },
    Done,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostEvent {
    DesktopChanged { desktop: DesktopStatus },
    /// The daemon closed this lease. The extension asks for a new one if it still needs it.
    LeaseEnded { lease: Uuid },
    /// The daemon went away. All leases are dead.
    DaemonLost,
}

/// `country` is the one that the user picked, and set only when the device is connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopStatus {
    pub protection: Protection,
    pub country: Option<CountryCode>,
    /// The country that websites see, when the exit check found another one. Left out otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<CountryCode>,
}
```

<!-- wire: ExtensionMessage -->
```json
{"id":1,"request":{"type":"hello","protocol":1}}
{"id":2,"request":{"type":"open_lease","country":"DE"}}
```

<!-- wire: HostMessage -->
```json
{"kind":"response","id":1,"outcome":{"ok":{"type":"welcome","protocol":1,"desktop":{"protection":"full_device","country":"SE"}}}}
{"kind":"response","id":2,"outcome":{"ok":{"type":"lease","lease":{"id":"0b7f3d0e-6c55-4a0b-8a53-3f5a3a1f2c11","country":"DE","host":"127.0.0.1","port":49731,"username":"k3v9","password":"b1946ac92492d234"}}}}
{"kind":"event","event":{"type":"lease_ended","lease":"0b7f3d0e-6c55-4a0b-8a53-3f5a3a1f2c11"}}
{"kind":"event","event":{"type":"daemon_lost"}}
```

The login in a lease is random, made for that lease and valid only on that port.

`nmh::read_message` and `nmh::write_message` read and write these frames on stdio and enforce both limits.

### Manifest installer

`ekorre-nmh install`, `uninstall` and `status` run as the user. `install` writes a manifest for each browser it finds and prints what it did. `--browser` names one browser, found or not, `--system` covers every user of the computer, `--dry-run` previews changes without writing, and `--chrome-extension-id` / `--firefox-extension-id` register additional extension IDs (for unpacked or self-signed builds). `status` prints one line for each browser and exits with 1 unless all of them are ready, so a caller must show stdout in both cases. The host checks the caller against the built-in extension IDs plus any IDs listed in the installed manifests: Chromium passes the origin as the first argument, and Firefox passes the manifest path and then the add-on ID.

| Browser | Linux | macOS, under `~/Library/Application Support` | Windows key under `HKCU\Software` |
|---|---|---|---|
| Chrome | `~/.config/google-chrome/NativeMessagingHosts` | `Google/Chrome/NativeMessagingHosts` | `Google\Chrome\NativeMessagingHosts` |
| Brave | `~/.config/BraveSoftware/Brave-Browser/NativeMessagingHosts` | Chrome's folder | Chrome's key |
| Edge | `~/.config/microsoft-edge/NativeMessagingHosts` | `Microsoft Edge/NativeMessagingHosts` | `Microsoft\Edge\NativeMessagingHosts` |
| Firefox | `~/.mozilla/native-messaging-hosts` | `Mozilla/NativeMessagingHosts` | `Mozilla\NativeMessagingHosts` |
| LibreWolf | Not verified for user installs. The packaged folder is `/usr/lib/librewolf/native-messaging-hosts` | `LibreWolf/NativeMessagingHosts` | Not verified |
| Mullvad Browser | `Data/.mozilla/native-messaging-hosts` in the portable folder, or `/usr/lib/mozilla/native-messaging-hosts` | Not verified | Firefox's key, from one user report |

Chromium manifests list `allowed_origins`, and Firefox manifests list `allowed_extensions`. For the rows marked "not verified", `install` reports the browser as unsupported until someone tests it.

**Snap and Flatpak.** A sandboxed Firefox needs help to start a host. From Firefox 157 it can use the D-Bus name `org.freedesktop.NativeMessagingProxy`, which reads Mozilla's normal folders. Ubuntu has an older WebExtensions portal for the same purpose. `status` detects a sandboxed browser and reports whether one of the two is available. If neither is, it says pairing will not work there and points to standalone mode. Ekorre does not change Flatpak permissions, because this bridge can weaken the sandbox.

## 8. Extension

TypeScript with Bun. `bun run build` writes `dist/chromium` and `dist/firefox` from one source tree, plus a manifest for each. `src/platform/chromium.ts` and `src/platform/firefox.ts` implement `Platform` from `src/platform/platform.ts`, chosen at build time. Its core is:

```ts
interface Platform {
  /** Fits a proxy to what this browser can do, or says why it cannot. */
  prepare(proxy: UpstreamProxy): Promise<{ route: ProxyRoute } | { problem: string }>;
  /** Sends all web traffic through `route`. A failed route is an error page, never a direct request. */
  apply(route: Route): Promise<void>;
}
type Route =
  | { kind: "direct" } // the user turned Ekorre off, or the desktop tunnel already covers this country
  | { kind: "proxy"; scheme: "http" | "https" | "socks4" | "socks5"; host: string; port: number; login: { username: string; password: string } | null }
  | { kind: "blocked" };
```

| | Chromium MV3, 140 or later | Firefox MV3, 140 or later |
|---|---|---|
| Permissions | `proxy`, `storage`, `privacy`, `webRequest`, `webRequestAuthProvider`, `nativeMessaging` | `proxy`, `storage`, `privacy`, `webRequest`, `webRequestBlocking`, `nativeMessaging` |
| Host permissions | `<all_urls>` | `<all_urls>`, which `proxy.onRequest` requires |
| Background | `service_worker` | `scripts` |
| Route | `proxy.settings` with a PAC script and `mandatory: true`. The script names one proxy and never `DIRECT`, so there is nothing to fall back to. The setting outlives the service worker and the browser | `proxy.onRequest` returns `[proxyInfo, null]`. The final `null` stops the fall back to browser settings. Requests wait until the first route is known |
| `blocked` | Proxy at `127.0.0.1:1` | Same address, then `null` |
| Lease protocol | HTTP. Chromium has no SOCKS5 login | SOCKS5 with `username` and `password`, so no HTTP login is involved |
| DNS | The proxy resolves names | `proxyDNS: true` for both SOCKS types. The default is `false` |
| HTTP proxy login | `onAuthRequired` with `asyncBlocking` | A `Proxy-Authorization` header from `onBeforeSendHeaders`, on requests whose `proxyInfo` is exactly the current route. A TLS proxy also gets `proxyAuthorizationHeader` |
| SOCKS4 | Refused. Chromium would look every name up itself, which shows them to the local network | Works |
| Several logins at one gateway | Two at most, see below | No limit. Each login has a `connectionIsolationKey` |
| WebRTC | `webRTCIPHandlingPolicy: "disable_non_proxied_udp"` | `"proxy_only"` |

**Logins on Chromium.** Chromium remembers the login of each proxy until it ends, sends it without asking, and gives extensions no way to clear it. An account puts the country in the login, so a second country at the same gateway would silently use the first one. Ekorre therefore notes a fingerprint of each login that goes out. `gate.example.com` and `gate.example.com.` are the same host in DNS and two hosts to Chromium, so an HTTP gateway with a name has room for two logins. A gateway with an address or with TLS has room for one. A further country is refused with "Restart the browser to use this country, or connect through the desktop app". A lease has a port of its own, so paired mode has no such limit.

Each note names the run of the browser that it belongs to, and `onStartup` removes those of earlier runs. The notes change one at a time, because a prompt for the first page can overlap that event.

**Logins on Firefox.** Firefox ignores `proxyAuthorizationHeader` for a plain HTTP proxy, and it would remember the answer to a login prompt for every later country. The header has neither problem. Firefox moves it to the `CONNECT` of a tunnel and keeps it from the website.

**Rules**

- On Chromium, answer `onAuthRequired` only when `isProxy` is true and the challenger's host and port match the current route. Cancel a second challenge for the same request, or a wrong password loops. On Firefox every prompt means that the proxy turned the login down.
- When turning on a proxy with a login on Chromium, apply `blocked` first, then the proxy. The caller already holds the login by then. Otherwise early requests can leave on the old route.
- Register every listener at the top level of the background script.
- If `levelOfControl` shows that another extension controls the proxy or WebRTC, say so and do not claim protection. Firefox does not tell when another extension answers `proxy.onRequest` as well.
- Private windows are outside the extension until the user allows them. Check `isAllowedIncognitoAccess()` and show a notice.
- Chromium always sends `localhost` and link-local addresses direct. Firefox does the same through `answerRequest`, so both browsers reach a server on this computer.
- Do not claim routing per tab.

**Paired mode**

| Desktop | Browser's country | Route |
|---|---|---|
| `full_device`, same country | same | `direct`, shown as "Using desktop connection". With `seen`, the popup shows that country and says that it is not the chosen one |
| Anything else | chosen | A lease for that country |
| `lease_ended` for the lease in use | chosen | `blocked` until a new lease for that country is open. If the daemon refuses one, `blocked` with its reason |
| Host disconnected or `daemon_lost` | chosen | `blocked` until pairing returns or the user turns Ekorre off |

The event can arrive before the reply that names the lease, so remember it while a reply is due. "Connect" always gives up the lease for that country and asks for a new one, also when the old one still looks open.

Keep the native port open while a lease is in use. Closing it ends the lease. A lost host is retried after 2, 5, 15, 30 and then 60 seconds, and at once when a page fails to load or the popup opens.

**Standalone mode** keeps proxies in `storage.local`, unencrypted, and the page that saves them says so. It also offers JSON backup and restore of standalone proxies and accounts (which includes passwords, with an explicit warning in the options page). Import follows section 4.2 and templates follow section 4.3, both tested against `fixtures/`. The build reads `provider-presets.json` from `ekorre-core`. On Chromium, a SOCKS5 proxy with a login shows "A SOCKS5 login needs the desktop app.", and any SOCKS4 proxy shows "SOCKS4 needs the desktop app.".

**Identity.** The Firefox ID is `ekorre@micr.dev`. The Chromium ID comes from a public `key` in the manifest, and its private half stays out of the repository. Declare `browsingActivity` in `data_collection_permissions` and ask Mozilla's reviewers to confirm it before release.

**Tooling.** Lint with `oxlint` and `@cloudflare/oxlint-config`, with `eslint/complexity` on. Type-check with `tsc --noEmit`.

## 9. Exit check, GeoIP and update check

**Exit check.** Request `exit_check_url` through the proxy and read the `ip=` line, or the whole body when it is a bare address (`parse_exit_ip` in core). Look the address up in the local database and ignore any country the service reports. The check needs only port 443. The service sees the exit IP and nothing about the user. Settings name it and let the user change it.

**Database.** `scripts/fetch-geoip.sh` downloads a pinned month, checks its hash and writes `data/geoip/dbip-country-lite.mmdb`, which git ignores.

| Field | Value |
|---|---|
| URL | `https://download.db-ip.com/free/dbip-country-lite-2026-12.mmdb.gz` |
| SHA-256 of the unpacked file | `83d74f5ddede7aa8a842e4025318f5428e06db969593a9210b92c80b17c09c1d` |
| Licence | CC BY 4.0 |
| Credit, in the About screen, the popup, the README and the package | "IP Geolocation by DB-IP", linked to `https://db-ip.com` |

DB-IP publishes a new file each month. Update the month and hash together in a release.

**Update check.** `check_for_update` asks `https://github.com/Microck/ekorre/releases/latest` and reads the version from the redirect to the newest release.

- The daemon makes every request to GitHub (`Connector::latest_release`, `Connector::release_file`). The window never does, because in system-proxy mode it could go out directly.
- The daemon goes where the traffic of other programs goes (`Road`). While `Connected` that is the proxy of the tunnel, which also looks up `github.com`, so no DNS query leaves the device. In `Disconnected` with `blocking: false` and no `resume` it is a direct connection. In every other state the daemon refuses. When the road changes, a running request ends.
- The direct socket has no mark and uses the lookup of the system (`PlatformNetwork::dial_direct`). To the firewall on Linux it is a socket like that of any program, and elsewhere the firewall admits the daemon only to the addresses of proxies. So a block that comes in the meantime stops it too.
- Only `Microck/ekorre/releases/tag/v` and three numbers count as an answer. The version goes into links and file names.
- The bytes count toward the data cap when they go through a proxy. A check takes about 6 KB, and an update 20 to 28 MB.
- GitHub sees the exit address, or the user's own while disconnected, and that someone there asks about Ekorre. The request names no version and no program.

**Update.** `prepare_update` fetches the newest release and checks it. `install_update` runs its installer. Both work only when `welcome` says `installs_updates`: for the `.deb`, for `Setup.exe` and for the service of the macOS app. Scoop, the archives and other package managers look after their own files, and there the window links to the release.

- The client names neither a version nor a file. The daemon takes only a version that is higher than its own.
- `SHA256SUMS.txt.minisig` must be a signature by the key in `packaging/update.pub`, which is part of the daemon, and its trusted comment must be `ekorre-release:v<version>`. Without that comment, someone on the way could offer an old release as a new one. Then the package must have the checksum in the list. The private key is the secret `MINISIGN_SECRET_KEY` of the repository, and a release without it fails.
- Each download has a file of its own, which gets its final name only after the check. The package waits in the state directory, where only root or administrators can write. So nobody can exchange it between the check and the start.
- An installer stops the daemon, and the firewall then holds as in any restart. A daemon that was connected blocks until the next one has connected again.
- Linux: `systemd-run` starts `dpkg --install` and `systemctl restart ekorred` in a unit of their own, because the unit of the daemon may not write to `/usr`.
- Windows: `Setup.exe /S /UPDATE` runs as SYSTEM. It moves the programs that still run into a `previous-*` folder instead of ending them, keeps `access.json`, and puts the old files back when a file cannot be written or the new service does not start.
- macOS: the daemon copies `Ekorre.app` out of the image to `/var/run/ekorre/update`. The window puts it in place of its own app, because that folder belongs to the user, and root must not write to a path that a user controls. It keeps the old app beside it until a service of the same version answers, and puts it back when the daemon reports a failure or the old daemon answers again. If no daemon answers, or the window ends in the middle, the new app stays and offers to update the service. Then `service.sh install` replaces the service, as in the setup.
- `install_update` answers when the installer has started. When it works, the daemon stops, and the window waits for one with a higher version. If the installer ends and the daemon still runs three seconds later, `update_failed` tells why. The wait is there because systemd ends the daemon and `systemd-run` together. When the higher version answers, the window starts its own program again, which is the new one by now. A daemon with the old version means that the update failed.

The window decides when to ask: at most once in 24 hours, counted from the start of the last check, even if it failed. It keeps the newest version that it heard of, so a restart does not hide it. `check_updates`, `last_update_check` and `latest_release` are preferences of the window and not `Settings`, because the daemon never checks by itself.

## 10. `ekorre-ui`

An unprivileged process. Closing the window leaves the tray running, and quitting the UI leaves the tunnel running. `docs/UI_REDESIGN.md` says how every screen looks and what it says. This section covers what the code must keep true.

**Rune.** Use default features at the pinned revision. This shape ran on this machine:

```rust,ignore
if !rune::single_instance("dev.micr.ekorre") { return; }
let app = App::new(AppSpec::<State> { ..AppSpec::new("Ekorre", (340.0, 600.0), State::default, view) }).keep_running();
let handle = app.handle();                         // AppHandle: open(), quit(), update(|state, tx| ..)
let tray = Tray::new(TraySpec::new("dev.micr.ekorre", "Ekorre", TrayIcon::from_png(ICON)?).menu(items), on_event);
std::thread::spawn(move || for event in events { handle.update(move |s, _| s.apply(event)); });
app.run();                                         // code after this line may not run
```

- Rune has no Tokio runtime. Each isolated browser runs its loopback relay on its own worker, so quitting the desktop closes all browser listeners. One thread reads IPC events and calls `AppHandle::update`. Send requests from `rune::task::spawn`, never from `view`.
- `App::run` ended the process on `quit()`, so put no cleanup after it. Create `Tray` on the main thread.
- `TrayEvent::HostChanged(false)` means no panel shows the tray, as on GNOME without its extension. Keep the window reachable from the launcher and explain it in settings.
- Rune's focused controls react to Space only. Handle Enter as well.
- Rune takes no outside pull requests, so report bugs as issues and stay on the pinned revision.

**Linux build and runtime.** No `-dev` package, build flag or `pkg-config` entry is needed. At run time Rune loads `libxkbcommon.so.0`, `libwayland-client.so.0`, `libX11.so.6`, `libxcb.so.1`, `libxkbcommon-x11.so.0`, `libfontconfig.so.1` and, for the GPU, `libvulkan.so.1`. Without Vulkan it draws on the CPU. The tray uses D-Bus directly, so GTK and libayatana are not needed. On NixOS put these libraries on `LD_LIBRARY_PATH`.

**Theme.** Embed `assets/theme.json` with `include_str!`. It is not in Rune's theme format, so convert it once at start: walk `color`, `action`, `status` and `tray`, and give each object that has a `hex` its dotted path as a name. `color` adds no prefix, so names match the ones in `assets/README.md`:

```json
{"name":"ekorre-dark","dark":{"bg.page":"#221813","text.primary":"#f6ece6","action.connect.bg":"#168333","status.blocked.title":"#fc675c"}}
```

The current file gives 110 colours. Pass the result to `rune::Theme::from_json(&text, true)` and read colours with `theme.color("bg.page")`. No colour literal appears in Rust code. Take labels and tray icon names from `status.*`, and sizes, type styles, shadows and the one animation from their own keys.

**Fonts.** Embed `fonts/schibsted-grotesk.ttf` and `fonts/commit-mono.ttf` and pass them as `AppSpec::fonts`, which replaces Rune's Inter. `typography.family` names them first, and the rest of each list is for scripts that they lack. Leave tabular figures off, because in Schibsted Grotesk they also widen the full stop. Text that changes on screen, such as an address, uses Commit Mono. Packages must ship both licences.

**Window.** 340 x 600 points, and at least 320 x 480. The main view is a header, one line for a notice, and a canvas with the map, the pin and a panel at the bottom. The words in the panel scroll, and its buttons stay in view at every size.

**Map.** `src/map.rs` embeds `backgrounds/world-map.svg` and `backgrounds/country-points.json`. For each country and look it builds one SVG, with another `viewBox` and the country in `status.<look>.map`, and Rune draws it on another thread.

- `poll` asks for the map before each frame, and `view` only shows it. An idle window, a countdown and the details drawer therefore never build or draw a map again.
- The last four maps stay in memory, at about 14 MB each. The old map stays on screen until the new one is ready.
- A country without a point, and a state without a country, show the whole world without a pin. A territory without a shape gets a pin and no lit country.
- A headless run waits for the map, because it has no later frame.

Give a key to every element that has a control inside. Rune counts elements without a key, so a map or a sentence that comes in before them would take the keyboard focus away.

**Icons.** Embed the files below and the 19 outline icons used from `icons/ui/`. Replacing the files and rebuilding swaps the logo.

| State | Squirrel | Tray icon |
|---|---|---|
| `disconnected`, also when it blocks | mask off | `icons/tray/tray-off.png` |
| `connecting` | mask off, and hanging above the head on the map | `icons/tray/tray-connecting.png` |
| `disconnecting` | mask off | `icons/tray/tray-connecting.png` |
| `connected` | mask on | `icons/tray/tray-on.png` |
| `blocked` by the firewall | mask on | `icons/tray/tray-blocked.png` |
| `blocked` in system-proxy mode | mask off | `icons/tray/tray-blocked.png` |
| `error`, or no service | mask off | `icons/tray/tray-blocked.png`, or `tray-off.png` without the service |

The mask is a safety claim. `banner::logo` takes it off whenever nothing is protected, so it follows `Protection` and not the name of the state. Connecting also counts as off. The mask hangs above the head on the map then, comes down a step with each stage, and lands on the face when the connection is ready. The tray icon has no room for that and keeps its own picture. The header, the pin and the page about Ekorre all read the same banner, so they always agree.

The header and the pin draw `icons/ekorre-{on,off}-small.svg`, and the page about Ekorre draws `icons/ekorre-{on,off}.svg`. Rune draws them at three times their size, which stays sharp on every common display scale. The tray takes only PNG.

In system-proxy mode use `status.proxy-bypass` and never the word "protected". The missing kill switch, blocked traffic and direct traffic are always in view and never only in the details drawer.

**Country.** `Banner::country` is the country that the user picked, and `Banner::place` is the one to show. They differ only when the exit check disputes the choice (`TunnelState::disputed_country`): the map, the pin, the title, the tray and `ekorre status` then name the country that websites see. Reconnect, the list of countries and the check of the proxy keep the choice. A dispute never disconnects or starts a failover.

**Lists.** When the daemon refuses to give the proxies or countries, show its reason in their place. An empty list means that nothing is set up, and must never stand for an error.

**Settings.** The settings have a control for every field of `Settings`. The switches are on the first page, and the data cap, the exit check, the browser link, the configuration file and the page about Ekorre are one page further. `auto_connect` is a switch that starts with the country that "Connect" would use, and a row below it that opens the country picker. A switch moves only when the daemon reports `settings_changed`. The browser link runs the `ekorre-nmh` beside the program and shows its stdout.

**Updates.** The page about Ekorre has the switch for the daily check, the result and "Check now". For a newer release it has "Update", or "Download" with a link to the release when Ekorre cannot install it itself. While an update runs, the main view says so instead of reporting a lost service. The row that leads there and the tray menu name the version too. The strip of the main view stays free for warnings about the connection, and a failed check shows only on the page about Ekorre.

**Fallback.** No compile blocker was found, so there is no fallback code. Replace Rune with Slint 1.19.1 if one of these fails before release: a signed install on all three systems, tray open and quit on Windows, macOS, GNOME and KDE, keyboard and screen-reader use, or mixed-DPI windows. Only `crates/ekorre-ui` would change.

## 11. Build, test and verification

Tests use real sockets and in-process proxy servers. No mocks.

| Layer | What it proves | Command |
|---|---|---|
| Core | Import and template fixtures, every row of the state table, stale attempts ignored, wire examples from sections 5 and 7, redaction in `Debug` | `cargo test -p ekorre-core` |
| Connector | HTTP, HTTPS, SOCKS4a and SOCKS5, with and without login; UDP; every row of the failure table; the cap closing a live stream | `cargo test -p ekorre-net` |
| Tunnel | TUN to engine to proxy, with the real `nft` table, inside a namespace | `scripts/test-netns.sh` |
| Daemon | The whole daemon with a temporary state directory and socket, driven by the real `Client`; refusal of another UID | `cargo test -p ekorred` |
| CLI | The real binary, against a small daemon on a real socket | `cargo test -p ekorre-cli` |
| Native host | The real binary over pipes, against a small daemon on a real socket | `cargo test -p ekorre-nmh` |
| Extension | Fixtures, route decisions, login handling, both builds | `bun test && bun run build` |
| UI | `rune::Runtime` for clicks and keys, and the accessibility audit of every scene | `cargo test -p ekorre-ui` |
| Everything together | The compiled programs with each other: CLI, window, native host, daemon, Chromium and Firefox, through proxies of every kind | `scripts/test-e2e.sh` |

`scripts/test-e2e.sh` uses `ekorred-dev`, which is the whole daemon on a platform that changes nothing. It needs `Xvfb`, Bun, Chromium and Firefox, and debug builds, because only those follow `EKORRE_SOCKET`. It reads the window through the inspection socket that Rune opens in debug builds. Between the browser and `ekorre-nmh` it records what the extension sends, and checks that no login of the user is in it.

The TLS key in `crates/ekorre-net/tests/support` is a test fixture. No system trusts its authority, and it is in the repository so that no test depends on an `openssl` program.

`scripts/test-netns.sh` runs the real `ekorred` in user, network, mount and process namespaces, so it needs no root. It uses `nft` from `PATH`, or gets it through `nix`. It must show that:

1. a name looked up in the namespace reaches the proxy as a name;
2. an IPv6 literal reaches the proxy or is refused;
3. an unmarked socket bound to the physical interface is refused, and a marked one is not;
4. refused UDP fails at once;
5. killing the daemon, the engine or the proxy sends nothing out of the physical interface;
6. the tunnel works with `rp_filter=1`.

Before each phase ends, run:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Tests must never use the live socket, state directory or host firewall. `ekorred` refuses to start with `--state-dir` unless `--socket` is also given.

## 12. Limits and release gates

**Not in v1:** app exclusions, routing per site or per container, local-domain DNS exceptions, proxy chains, MASQUE, other VPN protocols, automatic rotation, cloud sync, speed tests.

**The app must state these limits:**

- Ping and other non-TCP, non-UDP traffic does not work.
- macOS has no protection before the daemon starts.
- Windows Sandbox and Hyper-V machines other than WSL bypass the firewall.
- The provider sees every destination.

**Before a public release:**

| Gate | Reason |
|---|---|
| Replace the four `assets/icons/ekorre-*.svg` files and run `assets/icons/build.sh` | `assets/README.md` says the squirrel is traced from a political party's logo with no licence on file. The research report advises against shipping it, masked or not |
| Test the remaining presets with real accounts | `decodo-residential` is verified live; Oxylabs, Bright Data, IPRoyal and Webshare come from documentation only |
| Finish remaining macOS and Windows checks | Core daemon networking ran on macOS 27.2.1 and Windows 11 26H2 ARM64 VMs; only sleep on physical machines still needs testing |
| 72-hour run with repeated exit checks | Finds leaks after sleep and network changes |
| Mozilla's answer on data consent | Section 8 |

### Connection session controls

A session choice lasts through retries for the active source and country. Disconnecting or switching country ends it. New IP starts another session with the same settings. The provider can return the same address. No action edits the saved login. For recognized Decodo lines, an explicit choice moves the connection to the preset gateway on port 7000 so that a fixed session port cannot override it.

Duration limits in minutes follow [Decodo](https://help.decodo.com/docs/residential-proxy-advanced-parameters) (1 to 1440), [Oxylabs](https://developers.oxylabs.io/products/proxies/residential-proxies/session-control) (10 to 1440) and [IPRoyal](https://docs.iproyal.com/proxies/residential/proxy/rotation) (1 to 10080). Other templates with a session token use their own duration.
