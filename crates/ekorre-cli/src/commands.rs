//! Turns each command into requests, and each reply into output.

use std::{
    fs,
    io::{self, IsTerminal, Read, Write},
    path::Path,
    str::FromStr,
    time::SystemTime,
};

use ekorre_core::{
    AccountSpec, ConfigExport, CountryCode, ImportOutcome, ImportRow, Mode, ParsedOutcome,
    ProviderTemplate, Scheme, Secret, SessionMode, Settings, SourceId, SourceView, TunnelState,
    UnixMillis, documented_ports_notice,
    ipc::{
        Client, ClientError, ErrorCode, Event, Events, IpcAddress, NewAccount, Response, Status,
    },
    parse_list, provider_presets, random_country_notice, write_private_file,
};
use uuid::Uuid;

use crate::{
    args::{AccountArgs, AccountCommand, Command, ConfigCommand, SettingChanges},
    output,
};

/// Why a command stopped. The text goes to stderr.
#[derive(Debug)]
pub enum Failure {
    /// The command failed. Exit code 1.
    Message(String),
    /// The service cannot be reached. Exit code 3.
    Unreachable(String),
    /// stdout failed. A closed pipe is not an error for the person who closed it.
    Output(io::Error),
}

/// How a command that ran to its end leaves the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finished {
    Done,
    /// Exit code 4.
    Blocked,
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Output(error)
    }
}

/// Each cause has its own remedy. Only a refusal means that this user is not authorized: a connection
/// can also end because the service stopped, and a reply that makes no sense means a broken install.
impl From<ClientError> for Failure {
    fn from(error: ClientError) -> Self {
        let not_allowed = if cfg!(windows) {
            "this account is not authorized to control Ekorre. Run as administrator: ekorred authorize <SID>"
        } else {
            "this account is not authorized to control Ekorre. Run: sudo ekorred authorize \"$USER\""
        };
        match error {
            ClientError::Unreachable(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                Self::Unreachable(not_allowed.to_owned())
            }
            ClientError::Unreachable(_) => Self::Unreachable(format!(
                "the Ekorre service is not running. {}",
                start_hint()
            )),
            ClientError::Disconnected => Self::Unreachable(format!(
                "the Ekorre service closed the connection unexpectedly. It may have stopped. {}",
                start_hint()
            )),
            ClientError::UnexpectedReply => {
                fail("the Ekorre service sent an unexpected reply. Reinstall Ekorre")
            }
            ClientError::TooLong => {
                fail("input exceeds the 1 MB service limit. Split it into smaller batches")
            }
            ClientError::Refused(error) => match error.code {
                ErrorCode::Forbidden => Self::Unreachable(not_allowed.to_owned()),
                ErrorCode::NoProxyForCountry => Self::Message(format!(
                    "{} See what you have with ekorre countries.",
                    error.message
                )),
                _ => Self::Message(error.message),
            },
        }
    }
}

fn fail(text: impl Into<String>) -> Failure {
    Failure::Message(text.into())
}

fn start_hint() -> &'static str {
    if cfg!(target_os = "linux") {
        "Start it with: sudo systemctl start ekorred"
    } else {
        "Start the ekorred service, or reinstall Ekorre."
    }
}

pub fn run(
    command: Command,
    address: &IpcAddress,
    out: &mut impl Write,
) -> Result<Finished, Failure> {
    match command {
        Command::Templates { output } => {
            let templates = provider_presets();
            let text = output::templates(&templates);
            show(out, output.json, &text, &Response::Templates { templates })?;
        }
        Command::Status {
            watch: true,
            output,
        } => return watch(address, output.json, out),
        Command::Status { output, .. } => {
            let status = Client::connect(address)?.0.status()?;
            show_status(out, status, output.json)?;
        }
        Command::Import {
            file,
            scheme,
            country,
            dry_run,
            output,
        } => {
            let text = Secret::new(read_text(&file, "Paste one proxy per line")?);
            let hint = country.and_then(|country| country_hint(&text, scheme, country));
            let (client, _events) = Client::connect(address)?;
            let rows = client.import(text, scheme, country, dry_run)?;
            show_import(out, rows, scheme, dry_run, output.json)?;
            if let Some(hint) = hint {
                eprintln!("{hint}");
            }
        }
        Command::Account(AccountCommand::Add(account)) => add_account(address, account, out)?,
        Command::Sources { output } => {
            let sources = Client::connect(address)?.0.list_sources()?;
            let text = output::sources(&sources);
            show(out, output.json, &text, &Response::Sources { sources })?;
        }
        Command::Countries { output } => {
            let countries = Client::connect(address)?.0.list_countries()?;
            let text = output::countries(&countries);
            show(out, output.json, &text, &Response::Countries { countries })?;
        }
        Command::Usage { output } => {
            let usage = Client::connect(address)?.0.get_usage()?;
            let text = output::usage(&usage);
            show(out, output.json, &text, &Response::Usage { usage })?;
        }
        Command::Connect { country, output } => {
            return change_connection(address, Some(country), output.json, out);
        }
        Command::Disconnect { output } => {
            return change_connection(address, None, output.json, out);
        }
        Command::Probe {
            source_id,
            country,
            output,
        } => probe(address, source_id.as_deref(), country, output.json, out)?,
        Command::Mode { mode, output } => {
            let settings = change_settings(address, |settings| {
                if let Some(mode) = mode {
                    settings.mode = mode;
                }
            })?;
            let mode = settings.mode;
            let text = format!("{}\n", output::mode(mode));
            show(out, output.json, &text, &Response::Settings { settings })?;
            if mode == Mode::SystemProxy && !output.json {
                eprintln!("Apps that ignore the system proxy connect directly in this mode.");
            }
        }
        Command::WifiSignin { minutes } => {
            Client::connect(address)?.0.sign_in_to_network(minutes)?;
            let unit = if minutes == 1 { "minute" } else { "minutes" };
            writeln!(
                out,
                "Direct web access open for {minutes} {unit}. Sign in to Wi-Fi now; Ekorre will reconnect afterward."
            )?;
        }
        Command::Settings { changes, output } => {
            let settings = change_settings(address, |settings| apply(&changes, settings))?;
            let text = output::settings(&settings);
            show(out, output.json, &text, &Response::Settings { settings })?;
        }
        Command::Config(ConfigCommand::Export {
            file,
            include_secrets,
            force,
        }) => {
            let (client, _events) = Client::connect(address)?;
            let text = client.export_config(include_secrets)?.to_json();
            match file {
                None => writeln!(out, "{text}")?,
                Some(file) => {
                    write_export(&file, &text, force)?;
                    writeln!(out, "Saved to {}", file.display())?;
                    if !include_secrets {
                        eprintln!("The file has no passwords. Add them with --include-secrets.");
                    }
                }
            }
        }
        Command::Config(ConfigCommand::Import { file, yes }) => {
            import_config(address, &file, yes, out)?;
        }
    }
    Ok(Finished::Done)
}

/// Prints `text`, or the reply that it was made from.
fn show(out: &mut impl Write, as_json: bool, text: &str, reply: &Response) -> Result<(), Failure> {
    if as_json {
        json(out, reply)
    } else {
        Ok(write!(out, "{text}")?)
    }
}

/// One value per line, so that a script can read a stream of them.
fn json(out: &mut impl Write, response: &Response) -> Result<(), Failure> {
    let line = serde_json::to_string(response).expect("replies always serialize");
    writeln!(out, "{line}")?;
    out.flush()?;
    Ok(())
}

fn now() -> UnixMillis {
    SystemTime::now().into()
}

fn show_status(out: &mut impl Write, status: Status, as_json: bool) -> Result<(), Failure> {
    let text = output::status(&status, now());
    show(out, as_json, &text, &Response::Status { status })
}

fn status_changes(events: Events) -> impl Iterator<Item = Status> {
    events.filter_map(|event| match event {
        Event::StatusChanged { status } => Some(status),
        _ => None,
    })
}

fn watch(address: &IpcAddress, as_json: bool, out: &mut impl Write) -> Result<Finished, Failure> {
    let (client, mut events) = Client::connect(address)?;
    client.subscribe()?;
    let current = client.status_synced(&mut events)?;
    for status in std::iter::once(current).chain(status_changes(events)) {
        let text = format!("{}\n", output::headline(&status.state));
        show(out, as_json, &text, &Response::Status { status })?;
        out.flush()?;
    }
    Err(ClientError::Disconnected.into())
}

/// Connects to `target`, or disconnects without one, and waits for the result.
fn change_connection(
    address: &IpcAddress,
    target: Option<CountryCode>,
    as_json: bool,
    out: &mut impl Write,
) -> Result<Finished, Failure> {
    let (client, mut events) = Client::connect(address)?;
    // Before the request, or the last event could be missed.
    client.subscribe()?;
    match target {
        Some(country) => client.connect_to(country)?,
        None => client.disconnect()?,
    }
    // The state may be final already, and then no event follows. Any event that arrived on the
    // wire before `GetStatus` replied belongs to an earlier state and is skipped.
    let current = client.status_synced(&mut events)?;
    let mut started = None;
    let mut disconnecting = false;
    for status in std::iter::once(current).chain(status_changes(events)) {
        let is_target = target.is_some() && status.state.country() == target;
        match &status.state {
            TunnelState::Error { reason } => {
                return Err(fail(format!("{reason}. Traffic may not be protected")));
            }
            TunnelState::Connected { .. } if is_target => {
                show_status(out, status, as_json)?;
                return Ok(Finished::Done);
            }
            TunnelState::Blocked { .. } if is_target => {
                show_status(out, status, as_json)?;
                return Ok(Finished::Blocked);
            }
            TunnelState::Disconnected { resume: None, .. } if target.is_none() => {
                show_status(out, status, as_json)?;
                return Ok(Finished::Done);
            }
            TunnelState::Disconnecting if target.is_none() => disconnecting = true,
            TunnelState::Connecting { .. } if is_target => started = target,
            // Events from before this command were drained above; once this attempt or disconnect
            // is in progress, another state means another client took over.
            _ => {
                if let Some(target) = started {
                    return Err(fail(format!(
                        "another Ekorre window or command stopped the connection to {}",
                        target.name()
                    )));
                }
                if disconnecting {
                    return Err(fail(
                        "another Ekorre window or command started a new connection",
                    ));
                }
            }
        }
    }
    Err(ClientError::Disconnected.into())
}

/// Reads the settings and writes them back only if `change` changed something.
fn change_settings(
    address: &IpcAddress,
    change: impl FnOnce(&mut Settings),
) -> Result<Settings, Failure> {
    let (client, _events) = Client::connect(address)?;
    let before = client.get_settings()?;
    let mut settings = before.clone();
    change(&mut settings);
    if settings != before {
        settings
            .validate()
            .map_err(|error| fail(error.to_string()))?;
        client.set_settings(settings.clone())?;
    }
    Ok(settings)
}

fn apply(changes: &SettingChanges, settings: &mut Settings) {
    if let Some(lan) = changes.lan {
        settings.allow_lan = lan.is_on();
    }
    if let Some(block) = changes.block_when_disconnected {
        settings.block_when_disconnected = block.is_on();
    }
    if let Some(failover) = changes.failover {
        settings.failover = failover.is_on();
    }
    if let Some(cap) = changes.cap {
        settings.monthly_cap_bytes = cap.0;
    }
    if let Some(country) = changes.auto_connect {
        settings.auto_connect = country.0;
    }
    if let Some(url) = &changes.exit_check_url {
        settings.exit_check_url.clone_from(url);
    }
}

/// What to do instead, when `--country` cannot work because the provider picks the country.
fn country_hint(text: &Secret, scheme: Scheme, country: CountryCode) -> Option<String> {
    let rows = parse_list(text.expose(), scheme);
    let preset = provider_presets().into_iter().find(|preset| {
        rows.iter().any(|row| {
            matches!(&row.outcome, ParsedOutcome::Parsed(proxy) if preset.picks_country_for(proxy))
        })
    })?;
    Some(format!(
        "{} --country only labels them. Add your account to choose countries: ekorre account add \
         --template {} --username NAME --country {country}",
        random_country_notice(&preset.name),
        preset.id
    ))
}

fn show_import(
    out: &mut impl Write,
    rows: Vec<ImportRow>,
    scheme: Scheme,
    dry_run: bool,
    as_json: bool,
) -> Result<(), Failure> {
    let readable = rows
        .iter()
        .filter(|row| matches!(row.outcome, ImportOutcome::Parsed { .. }))
        .count();
    let found = rows.len();
    if as_json {
        json(out, &Response::ImportReport { rows })?;
    } else if found > 0 {
        let verb = if dry_run { "Would save" } else { "Saved" };
        let skipped = match found - readable {
            0 => String::new(),
            1 => " Skipped 1 line.".to_owned(),
            skipped => format!(" Skipped {skipped} lines."),
        };
        write!(out, "{}", output::import_rows(&rows))?;
        writeln!(
            out,
            "\n{verb} {readable} of {found}.{skipped} Lines without a scheme used {scheme}."
        )?;
    }
    if found == 0 {
        Err(fail(
            "no proxies found. Put one per line, e.g. 203.0.113.7:8080:user:password",
        ))
    } else if readable == 0 {
        Err(fail("no valid proxy lines found; nothing was saved"))
    } else {
        Ok(())
    }
}

fn add_account(
    address: &IpcAddress,
    arguments: AccountArgs,
    out: &mut impl Write,
) -> Result<(), Failure> {
    let template = find_template(&arguments)?;
    let scheme = match arguments.scheme.or(template.schemes.first().copied()) {
        Some(scheme) => scheme,
        None => return Err(fail("the template lists no scheme")),
    };
    let session = arguments.session.unwrap_or(if template.sticky.is_some() {
        SessionMode::Sticky
    } else {
        SessionMode::Rotating
    });
    if template.uses_username() && arguments.username.is_empty() {
        return Err(fail(format!(
            "{} needs a username. Pass it with --username",
            template.name
        )));
    }
    if template.uses_port_for(session, scheme) && arguments.port.is_none() {
        return Err(fail(format!(
            "{} needs a port. Pass it with --port",
            template.name
        )));
    }
    let mut countries = Vec::new();
    for country in arguments.country {
        if !countries.contains(&country) {
            countries.push(country);
        }
    }
    let spec = AccountSpec {
        template,
        scheme,
        username: arguments.username,
        port: arguments.port,
        countries,
        session,
    };
    // Check before asking for a password. The service runs the same check.
    spec.validate().map_err(|error| fail(error.to_string()))?;
    // Without a use for one, nothing waits for stdin.
    let password = if spec.template.uses_password() {
        read_password(&arguments.password_file)?
    } else {
        Secret::new("")
    };

    let name = spec.template.name.clone();
    let notice = documented_ports_notice(&name, &spec.template.documented_ports);
    let (client, _events) = Client::connect(address)?;
    let source = client.add_account(NewAccount { spec, password })?;
    let text = format!("Added {name} ({})\n", source.short());
    show(
        out,
        arguments.output.json,
        &text,
        &Response::SourceAdded { source },
    )?;
    if let Some(notice) = notice {
        eprintln!("{notice}");
    }
    Ok(())
}

fn read_password(file: &Path) -> Result<Secret, Failure> {
    let text = read_text(file, "Password (input is visible)")?;
    let password = text.strip_suffix('\n').unwrap_or(&text);
    let password = password.strip_suffix('\r').unwrap_or(password);
    if password.is_empty() {
        return Err(fail(
            "password is empty. Pass it via --password-file or stdin",
        ));
    }
    Ok(Secret::new(password))
}

fn find_template(arguments: &AccountArgs) -> Result<ProviderTemplate, Failure> {
    if let Some(file) = &arguments.template_file {
        let text = read_file(file)?;
        // The position only. serde quotes values, and someone may have put a password in the file.
        return serde_json::from_str(&text).map_err(|error| {
            fail(format!(
                "{} is not a template: see line {}, column {}. Compare it with ekorre templates --json",
                file.display(),
                error.line(),
                error.column()
            ))
        });
    }
    let id = arguments.template.as_deref().unwrap_or_default();
    provider_presets()
        .into_iter()
        .find(|preset| preset.id == id)
        .ok_or_else(|| {
            fail(format!(
                "there is no template \"{id}\". List them with ekorre templates, or use --template-file"
            ))
        })
}

fn probe(
    address: &IpcAddress,
    id: Option<&str>,
    country: Option<CountryCode>,
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), Failure> {
    let (client, _events) = Client::connect(address)?;
    let sources = client.list_sources()?;
    let chosen = match id {
        Some(id) => vec![find_source(&sources, id)?],
        None if sources.is_empty() => {
            return Err(fail(
                "there are no proxies yet. Add some with ekorre import",
            ));
        }
        None => sources.iter().collect(),
    };
    for source in chosen {
        let report = client.probe(source.id, country)?;
        let text = output::probe(&source.label, &report);
        show(out, as_json, &text, &Response::ProbeReport { report })?;
        // A probe can take many seconds, so show each one as it ends.
        out.flush()?;
    }
    Ok(())
}

/// Takes a whole ID, or the start of one as `ekorre sources` prints it.
fn find_source<'a>(sources: &'a [SourceView], id: &str) -> Result<&'a SourceView, Failure> {
    let start = id.to_ascii_lowercase();
    let is_match = |source: &&SourceView| match Uuid::from_str(id) {
        Ok(id) => source.id == SourceId(id),
        Err(_) => !start.is_empty() && source.id.0.to_string().starts_with(&start),
    };
    let mut matches = sources.iter().filter(is_match);
    match (matches.next(), matches.next()) {
        (Some(source), None) => Ok(source),
        (Some(_), Some(_)) => Err(fail(format!(
            "\"{id}\" fits more than one proxy. Use more of the ID"
        ))),
        _ => Err(fail(format!(
            "no proxy has the ID \"{id}\". List them with ekorre sources"
        ))),
    }
}

fn import_config(
    address: &IpcAddress,
    file: &Path,
    yes: bool,
    out: &mut impl Write,
) -> Result<(), Failure> {
    let from_stdin = file == Path::new("-");
    let text = read_text(file, "Paste the exported configuration")?;
    let document = ConfigExport::from_json(&text)
        .map_err(|error| fail(format!("nothing was changed: {error}")))?;
    if !yes {
        // stdin has already been read to its end in the first case.
        if from_stdin || !io::stdin().is_terminal() {
            return Err(fail(
                "this replaces all proxies, accounts and settings. Add --yes to go ahead",
            ));
        }
        eprint!("This replaces all proxies, accounts and settings. Continue? [y/N] ");
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            return Err(fail("nothing was changed"));
        }
    }
    let count = document.config.sources.len();
    let has_secrets = document.secrets.is_some();
    Client::connect(address)?.0.import_config(document)?;
    let noun = if count == 1 { "source" } else { "sources" };
    writeln!(out, "Restored {count} {noun} and settings.")?;
    if !has_secrets && count > 0 {
        eprintln!(
            "This file has no passwords. Proxies that require authentication will fail until re-added."
        );
    }
    Ok(())
}

/// Reads a file, or stdin for `-`. `prompt` tells a person at a terminal what is expected.
fn read_text(path: &Path, prompt: &str) -> Result<String, Failure> {
    if path != Path::new("-") {
        return read_file(path);
    }
    let mut stdin = io::stdin().lock();
    if stdin.is_terminal() {
        let end = if cfg!(windows) {
            "Ctrl+Z and then Enter"
        } else {
            "Enter and then Ctrl+D"
        };
        eprintln!("{prompt}. Press {end} to finish:");
    }
    let mut text = String::new();
    stdin
        .read_to_string(&mut text)
        .map_err(|error| fail(format!("could not read stdin: {error}")))?;
    Ok(text)
}

fn read_file(path: &Path) -> Result<String, Failure> {
    fs::read_to_string(path)
        .map_err(|error| fail(format!("could not read {}: {error}", path.display())))
}

fn write_export(path: &Path, text: &str, replace: bool) -> Result<(), Failure> {
    write_private_file(path, &format!("{text}\n"), replace).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            fail(format!(
                "{} exists. Choose another name, or replace it with --force",
                path.display()
            ))
        } else {
            fail(format!("could not write {}: {error}", path.display()))
        }
    })
}
