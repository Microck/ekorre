//! The command line. Every value is checked here, so the commands work with core types only.

use std::path::PathBuf;

use clap::{
    Args, Parser, Subcommand, ValueEnum,
    builder::{PossibleValuesParser, TypedValueParser},
};
use ekorre_core::{CountryCode, Mode, Scheme, SessionMode};

const HELP: &str = "\
Examples:
  ekorre import proxies.txt        Add proxies from a file
  ekorre countries                 See where they exit
  ekorre connect SE                Send all traffic through Sweden
  ekorre status --watch            Follow the connection

Exit codes:
  0  success
  1  the command failed
  2  the command line is wrong
  3  the Ekorre service cannot be reached
  4  connect ended with traffic blocked";

const ACCOUNT_HELP: &str = "\
Examples:
  ekorre account add --template decodo-residential --username alice --country SE,DE < password.txt
  ekorre account add --template-file mine.json --username bob --country US --password-file secret.txt

Pass the password via a file or stdin. Never pass it as an argument, because other local processes can read command lines.";

#[derive(Debug, Parser)]
#[command(name = "ekorre", version, about = "Switches countries through your own proxies", after_help = HELP)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Show the connection and what it protects
    Status {
        /// Print every change until interrupted
        #[arg(long)]
        watch: bool,
        #[command(flatten)]
        output: Output,
    },
    /// Add proxies from a list with one proxy per line
    Import {
        /// Proxy list file. `-` reads stdin
        #[arg(default_value = "-")]
        file: PathBuf,
        /// Default protocol for lines without a scheme
        #[arg(long, default_value = "http", value_parser = scheme())]
        scheme: Scheme,
        /// Country to ask the provider for where Ekorre can, or else the one the proxies are in.
        /// Omit to detect via probe
        #[arg(long, value_name = "CC")]
        country: Option<CountryCode>,
        /// Preview parsed lines without saving
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        output: Output,
    },
    /// List built-in provider templates
    Templates {
        #[command(flatten)]
        output: Output,
    },
    /// Manage provider accounts
    #[command(subcommand)]
    Account(AccountCommand),
    /// List proxies and accounts with their IDs
    Sources {
        #[command(flatten)]
        output: Output,
    },
    /// List available countries
    Countries {
        #[command(flatten)]
        output: Output,
    },
    /// Connect to a country and wait until traffic flows or blocks
    Connect {
        /// Two-letter country code, e.g. SE
        #[arg(value_name = "CC")]
        country: CountryCode,
        #[command(flatten)]
        output: Output,
    },
    /// Disconnect
    Disconnect {
        #[command(flatten)]
        output: Output,
    },
    /// Test proxy connectivity, DNS, UDP, and exit country. Tests all if no ID is given
    Probe {
        /// Source ID or prefix from `ekorre sources`
        source_id: Option<String>,
        /// Country code to request from an account
        #[arg(long, value_name = "CC", requires = "source_id")]
        country: Option<CountryCode>,
        #[command(flatten)]
        output: Output,
    },
    /// Show estimated data usage for billing
    Usage {
        #[command(flatten)]
        output: Output,
    },
    /// Show or change routing mode
    Mode {
        /// `tunnel` covers the whole device. `system-proxy` covers only apps that honor it
        #[arg(value_parser = mode())]
        mode: Option<Mode>,
        #[command(flatten)]
        output: Output,
    },
    /// Temporarily allow direct web access to sign in to hotel or airport Wi-Fi
    WifiSignin {
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u8).range(1..=10))]
        minutes: u8,
    },
    /// Show or change settings
    Settings {
        #[command(flatten)]
        changes: SettingChanges,
        #[command(flatten)]
        output: Output,
    },
    /// Back up or restore everything
    #[command(subcommand)]
    Config(ConfigCommand),
}

#[derive(Debug, Subcommand)]
pub enum AccountCommand {
    /// Add an account from a template
    #[command(after_help = ACCOUNT_HELP)]
    Add(AccountArgs),
}

#[derive(Debug, Args)]
pub struct AccountArgs {
    /// An ID from `ekorre templates`
    #[arg(long, value_name = "ID", required_unless_present = "template_file")]
    pub template: Option<String>,
    /// Path to a custom JSON template matching `ekorre templates --json`
    #[arg(long, value_name = "FILE", conflicts_with = "template")]
    pub template_file: Option<PathBuf>,
    /// Provider account username, if the template uses one
    #[arg(long, default_value = "", hide_default_value = true)]
    pub username: String,
    /// Password file path, if the template uses a password. `-` reads stdin
    #[arg(long, value_name = "FILE", default_value = "-")]
    pub password_file: PathBuf,
    /// Comma-separated country codes, e.g. SE,DE
    #[arg(long, value_name = "CC", required = true, value_delimiter = ',')]
    pub country: Vec<CountryCode>,
    /// Proxy protocol. Defaults to the template's first listed protocol
    #[arg(long, value_parser = scheme())]
    pub scheme: Option<Scheme>,
    /// Port, if the template uses one
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
    pub port: Option<u16>,
    /// `sticky` keeps one exit IP while connected. Defaults to sticky when supported
    #[arg(long, value_parser = session())]
    pub session: Option<SessionMode>,
    #[command(flatten)]
    pub output: Output,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Export proxies, accounts, and settings as JSON
    Export {
        /// Output file path. Prints to stdout if omitted
        file: Option<PathBuf>,
        /// Include passwords. Anyone with this file can use your proxies
        #[arg(long)]
        include_secrets: bool,
        /// Overwrite the file if it already exists
        #[arg(long, requires = "file")]
        force: bool,
    },
    /// Replace all proxies, accounts, and settings from an export file
    Import {
        /// Export file from `ekorre config export`. `-` reads stdin
        file: PathBuf,
        /// Skip confirmation prompt
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Args)]
pub struct Output {
    /// Print the service's reply as JSON, one value per line
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Default, PartialEq, Args)]
pub struct SettingChanges {
    /// Reach printers and other devices on the local network while connected
    #[arg(long, value_name = "ON|OFF")]
    pub lan: Option<Switch>,
    /// Block all traffic while disconnected. Applies in tunnel mode
    #[arg(long, value_name = "ON|OFF")]
    pub block_when_disconnected: Option<Switch>,
    /// Try another proxy in the same country when one fails
    #[arg(long, value_name = "ON|OFF")]
    pub failover: Option<Switch>,
    /// Stop proxy traffic after this much data in a month, e.g. 50GB, or `off` (blocks internet traffic in tunnel mode)
    #[arg(long, value_name = "SIZE", value_parser = parse_cap)]
    pub cap: Option<Cap>,
    /// Connect to this country when the computer starts, or `off`
    #[arg(long, value_name = "CC", value_parser = parse_auto_connect)]
    pub auto_connect: Option<AutoConnect>,
    /// HTTPS URL used to check the exit IP address
    #[arg(long, value_name = "URL")]
    pub exit_check_url: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

impl Switch {
    pub fn is_on(self) -> bool {
        self == Self::On
    }
}

/// `None` inside means `off`. A plain nested `Option` would make clap read the flag as optional.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cap(pub Option<u64>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoConnect(pub Option<CountryCode>);

fn scheme() -> impl TypedValueParser<Value = Scheme> {
    const ALL: [Scheme; 4] = [Scheme::Http, Scheme::Https, Scheme::Socks4, Scheme::Socks5];
    PossibleValuesParser::new(ALL.map(Scheme::as_str)).map(|name| {
        let mut all = ALL.into_iter();
        all.find(|scheme| scheme.as_str() == name)
            .expect("clap lets only these names through")
    })
}

fn mode() -> impl TypedValueParser<Value = Mode> {
    PossibleValuesParser::new(["tunnel", "system-proxy"]).map(|name| match &*name {
        "tunnel" => Mode::Tunnel,
        _ => Mode::SystemProxy,
    })
}

fn session() -> impl TypedValueParser<Value = SessionMode> {
    PossibleValuesParser::new(["sticky", "rotating"]).map(|name| match &*name {
        "sticky" => SessionMode::Sticky,
        _ => SessionMode::Rotating,
    })
}

/// Reads "50GB" in the decimal units that providers bill in, with exact integer arithmetic.
fn parse_cap(text: &str) -> Result<Cap, &'static str> {
    const PROBLEM: &str = "use a size such as 500MB, 50GB or 1.5TB, or off";
    const MAX_BYTES: u128 = 1_000_000_000_000_000;
    if text.eq_ignore_ascii_case("off") {
        return Ok(Cap(None));
    }
    let digits_end = text
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .ok_or(PROBLEM)?;
    let (number, unit) = text.split_at(digits_end);
    let exp: u32 = match unit.trim().to_ascii_uppercase().as_str() {
        "MB" => 6,
        "GB" => 9,
        "TB" => 12,
        _ => return Err(PROBLEM),
    };
    let (whole_str, frac_str) = match number.split_once('.') {
        Some((whole, frac)) if !frac.contains('.') => (whole, frac),
        Some(_) => return Err(PROBLEM),
        None => (number, ""),
    };
    if whole_str.is_empty() && frac_str.is_empty() {
        return Err(PROBLEM);
    }
    let whole: u128 = if whole_str.is_empty() {
        0
    } else {
        whole_str.parse().map_err(|_| PROBLEM)?
    };
    let scale = 10_u128.pow(exp);
    let whole_bytes = whole.checked_mul(scale).ok_or(PROBLEM)?;
    let take = frac_str.len().min(exp as usize);
    let frac_prefix: u128 = if take == 0 {
        0
    } else {
        frac_str[..take].parse().map_err(|_| PROBLEM)?
    };
    let frac_bytes = frac_prefix
        .checked_mul(10_u128.pow(exp - take as u32))
        .ok_or(PROBLEM)?;
    let bytes = whole_bytes.checked_add(frac_bytes).ok_or(PROBLEM)?;
    if !(1..=MAX_BYTES).contains(&bytes) {
        return Err(PROBLEM);
    }
    Ok(Cap(Some(u64::try_from(bytes).map_err(|_| PROBLEM)?)))
}

fn parse_auto_connect(text: &str) -> Result<AutoConnect, String> {
    if text.eq_ignore_ascii_case("off") {
        return Ok(AutoConnect(None));
    }
    text.parse()
        .map(|country| AutoConnect(Some(country)))
        .map_err(|error| format!("{error}. Use one such as SE, or off"))
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, error::ErrorKind};

    use super::*;

    fn parse(line: &str) -> Result<Command, ErrorKind> {
        Cli::try_parse_from(line.split_whitespace())
            .map(|cli| cli.command)
            .map_err(|error| error.kind())
    }

    #[test]
    fn the_command_tree_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn countries_are_read_in_either_case_and_checked() {
        let Ok(Command::Connect { country, output }) = parse("ekorre connect se --json") else {
            panic!("the command must parse");
        };
        assert_eq!((country.as_str(), output.json), ("SE", true));
        for bad in ["ekorre connect QQ", "ekorre connect Sweden"] {
            assert_eq!(parse(bad).unwrap_err(), ErrorKind::ValueValidation, "{bad}");
        }
    }

    #[test]
    fn import_reads_stdin_and_http_by_default() {
        let Ok(Command::Import {
            file,
            scheme,
            country,
            dry_run,
            ..
        }) = parse("ekorre import")
        else {
            panic!("the command must parse");
        };
        assert_eq!(file, PathBuf::from("-"));
        assert_eq!((scheme, country, dry_run), (Scheme::Http, None, false));
    }

    #[test]
    fn an_account_needs_one_template_and_a_country() {
        let line = "ekorre account add --template x --username u --country se,DE --session sticky";
        let Ok(Command::Account(AccountCommand::Add(account))) = parse(line) else {
            panic!("the command must parse");
        };
        let countries: Vec<&str> = account.country.iter().map(CountryCode::as_str).collect();
        assert_eq!(countries, ["SE", "DE"]);
        assert_eq!(account.session, Some(SessionMode::Sticky));
        for (bad, kind) in [
            (
                "ekorre account add --username u --country SE",
                ErrorKind::MissingRequiredArgument,
            ),
            (
                "ekorre account add --template x --username u",
                ErrorKind::MissingRequiredArgument,
            ),
            (
                "ekorre account add --template x --template-file y --username u --country SE",
                ErrorKind::ArgumentConflict,
            ),
            // There is no flag for the password itself.
            (
                "ekorre account add --template x --username u --country SE --password p",
                ErrorKind::UnknownArgument,
            ),
        ] {
            assert_eq!(parse(bad).unwrap_err(), kind, "{bad}");
        }
        // Only the template tells whether it needs a username, so that comes later.
        assert!(parse("ekorre account add --template x --country SE").is_ok());
    }

    #[test]
    fn every_scheme_is_read_by_the_name_that_core_gives_it() {
        for scheme in ["http", "https", "socks4", "socks5"] {
            let Ok(Command::Import { scheme: read, .. }) =
                parse(&format!("ekorre import --scheme {scheme}"))
            else {
                panic!("the command must parse");
            };
            assert_eq!(read.as_str(), scheme);
        }
    }

    #[test]
    fn sizes_are_decimal() {
        for (text, bytes) in [
            ("50GB", 50_000_000_000),
            ("1.5TB", 1_500_000_000_000),
            ("500 mb", 500_000_000),
            ("128.01MB", 128_010_000),
        ] {
            assert_eq!(parse_cap(text), Ok(Cap(Some(bytes))), "{text}");
        }
        assert_eq!(parse_cap("off"), Ok(Cap(None)));
        for bad in [
            "50",
            "GB",
            "0GB",
            "-1GB",
            "50GiB",
            "1.2.3GB",
            "9999999TB",
            "",
        ] {
            assert!(parse_cap(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_sign_in_window_is_one_to_ten_minutes() {
        assert!(parse("ekorre wifi-signin --minutes 10").is_ok());
        for bad in ["0", "11"] {
            let line = format!("ekorre wifi-signin --minutes {bad}");
            assert_eq!(parse(&line).unwrap_err(), ErrorKind::ValueValidation);
        }
    }

    #[test]
    fn settings_take_on_and_off() {
        let line = "ekorre settings --lan off --auto-connect off --cap 1GB";
        let Ok(Command::Settings { changes, .. }) = parse(line) else {
            panic!("the command must parse");
        };
        assert_eq!(
            changes,
            SettingChanges {
                lan: Some(Switch::Off),
                auto_connect: Some(AutoConnect(None)),
                cap: Some(Cap(Some(1_000_000_000))),
                ..SettingChanges::default()
            }
        );
    }
}
