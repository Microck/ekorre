//! `ekorred`, the Ekorre service.

use std::{error::Error, io::IsTerminal, path::PathBuf, process::ExitCode, sync::Arc};

use clap::{Parser, Subcommand};
use ekorre_core::ipc::IpcAddress;
use ekorre_net::{
    FirewallPolicy, PlatformError, PlatformNetwork, SessionUser, System, UserId, platform_tls,
};
use ekorred::{Options, StateDir, Updates, run};
use tracing_subscriber::EnvFilter;

/// The Ekorre service. It alone changes the network, and programs control it over a local socket.
#[derive(Parser)]
#[command(version)]
struct Arguments {
    /// Socket path, or pipe path on Windows
    #[arg(long, value_name = "PATH", global = true)]
    socket: Option<PathBuf>,
    /// Folder for the configuration and passwords. Needs --socket, so that a second service never
    /// answers for the installed one
    #[arg(long, value_name = "FOLDER", global = true, requires = "socket")]
    state_dir: Option<PathBuf>,
    /// DB-IP country database
    #[arg(long, value_name = "FILE", global = true)]
    countries: Option<PathBuf>,
    #[command(subcommand)]
    action: Option<Action>,
}

#[derive(Subcommand)]
enum Action {
    /// Allow a user to control Ekorre
    Authorize {
        /// User name, or SID on Windows
        user: String,
    },
    /// Remove every rule, route and setting that Ekorre made. Stop the service first
    ResetNetwork,
    /// Run under the Windows service manager
    #[cfg(windows)]
    Service,
}

fn main() -> ExitCode {
    let arguments = Arguments::parse();
    start_log();
    match act(arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ekorred: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Only messages of Ekorre itself, whatever `EKORRE_LOG` says. The packet engine and its libraries
/// name the site behind every connection.
fn start_log() {
    let chosen = std::env::var("EKORRE_LOG").unwrap_or_default();
    let level = match chosen.as_str() {
        level @ ("error" | "warn" | "info" | "debug" | "trace" | "off") => level,
        _ => "info",
    };
    let filter = EnvFilter::new(format!("off,ekorred={level},ekorre_net={level}"));
    // The system's own log adds the time.
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .without_time()
        .init();
}

fn act(arguments: Arguments) -> Result<(), Box<dyn Error>> {
    let options = Options {
        address: arguments
            .socket
            .map_or_else(IpcAddress::system, IpcAddress::new),
        state_dir: arguments.state_dir.unwrap_or_else(default_state_dir),
        countries: arguments.countries.unwrap_or_else(default_countries),
        updates: Updates::of_this_service(),
    };
    match arguments.action {
        None => serve(options),
        Some(Action::Authorize { user }) => authorize(&options, &user),
        Some(Action::ResetNetwork) => reset_network(&options),
        #[cfg(windows)]
        Some(Action::Service) => Ok(ekorred::windows::run_service(options)?),
    }
}

#[tokio::main]
async fn serve(options: Options) -> Result<(), Box<dyn Error>> {
    StateDir::open(&options.state_dir)?;
    let platform = Arc::new(System::new(&options.state_dir)?);
    run(
        options,
        platform,
        platform_tls()?,
        notify_ready,
        stop_signal(),
    )
    .await?;
    Ok(())
}

/// `Type=notify` in the unit makes systemd wait for this.
fn notify_ready() {
    #[cfg(target_os = "linux")]
    if let Err(error) = sd_notify::notify(&[sd_notify::NotifyState::Ready]) {
        tracing::warn!(kind = %error.kind(), "could not tell systemd that the service is ready");
    }
}

async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate =
            signal(SignalKind::terminate()).expect("a tokio runtime with signals is running");
        tokio::select! {
            _ = terminate.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    }
    #[cfg(windows)]
    let _ = tokio::signal::ctrl_c().await;
}

fn authorize(options: &Options, user: &str) -> Result<(), Box<dyn Error>> {
    let id = user_id(user)?;
    let state_dir = StateDir::open(&options.state_dir)?;
    let mut access = state_dir.access();
    if !access.users.contains(&id) {
        access.users.push(id);
        state_dir.save_access(&access)?;
    }
    println!("Authorized {user} to control Ekorre.");
    Ok(())
}

#[cfg(unix)]
fn user_id(name: &str) -> Result<UserId, Box<dyn Error>> {
    // `id` knows users that are not in /etc/passwd. The dashes keep a name from being an option.
    let output = std::process::Command::new("id")
        .args(["-u", "--", name])
        .output()?;
    let id = String::from_utf8(output.stdout)?;
    id.trim()
        .parse()
        .map_err(|_| format!("there is no user named {name}").into())
}

#[cfg(windows)]
fn user_id(sid: &str) -> Result<UserId, Box<dyn Error>> {
    if ekorre_net::is_valid_windows_sid(sid) {
        Ok(sid.to_owned())
    } else {
        Err("enter a valid Windows user SID (e.g. S-1-5-21-...)".into())
    }
}

#[tokio::main(flavor = "current_thread")]
async fn reset_network(options: &Options) -> Result<(), Box<dyn Error>> {
    let state_dir = StateDir::open(&options.state_dir)?;
    let platform = System::new(state_dir.path())?;
    let mut failures = Vec::new();
    let mut note = |step: &str, result: Result<(), PlatformError>| {
        if let Err(PlatformError::Failed(detail)) = result {
            failures.push(format!("{step}: {detail}"));
        }
    };
    // The firewall goes last. A step that fails must not keep the others from running.
    note("tunnel", platform.close_tunnel().await);
    note("routes", platform.pin_upstreams(&[]).await);
    // Platform proxy restore reads `system-proxy.json` directly, so always attempt it even when
    // `access.json` has been cleared.
    let user = SessionUser(
        state_dir
            .access()
            .users
            .into_iter()
            .next()
            .unwrap_or_default(),
    );
    note(
        "desktop proxy",
        platform.set_system_proxy(&user, None).await,
    );
    state_dir.save_connection(None)?;
    note("boot block", platform.set_boot_block(false, false).await);
    note(
        "firewall",
        platform.apply_firewall(&FirewallPolicy::Open).await,
    );
    if failures.is_empty() {
        println!("Removed Ekorre's firewall rules, routes, and proxy settings.");
        Ok(())
    } else {
        Err(failures.join("; ").into())
    }
}

fn default_state_dir() -> PathBuf {
    if cfg!(windows) {
        let data = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
        PathBuf::from(data).join("Ekorre")
    } else if cfg!(target_os = "macos") {
        "/Library/Application Support/Ekorre".into()
    } else {
        "/var/lib/ekorre".into()
    }
}

fn default_countries() -> PathBuf {
    const FILE: &str = "dbip-country-lite.mmdb";
    if cfg!(target_os = "linux") {
        return PathBuf::from("/usr/share/ekorre").join(FILE);
    }
    // The installers of the other systems put everything into one folder.
    std::env::current_exe()
        .map(|program| program.with_file_name(FILE))
        .unwrap_or_else(|_| FILE.into())
}
