//! Two programs in one binary. A browser starts it as the native messaging host, and a person runs
//! it to install the manifests that let browsers do so.

mod browsers;
mod host;
mod install;
#[cfg(windows)]
mod registry;
mod sandbox;

use std::{
    env,
    ffi::OsString,
    io::{self, Write},
    process::ExitCode,
};

use clap::{Args, Parser, Subcommand};
use ekorre_core::ipc::IpcAddress;

use browsers::{Browser, Folders, Os, Scope};
use install::{ExtensionIds, Installer};

const HELP: &str = "\
Examples:
  ekorre-nmh install                      Every browser found for this user
  ekorre-nmh install --browser firefox    One browser, found or not
  ekorre-nmh status

Browsers start this program automatically so the Ekorre extension can pair with the desktop app.";

#[derive(Parser)]
#[command(name = "ekorre-nmh", version, about = "Connects the Ekorre browser extension to the desktop app", after_help = HELP)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Let browsers start the native messaging host
    Install {
        #[command(flatten)]
        target: TargetArgs,
        /// Also allow this Chromium extension ID. May be repeated
        #[arg(long, value_name = "ID", value_parser = install::parse_chromium_id)]
        chrome_extension_id: Vec<String>,
        /// Also allow this Firefox add-on ID. May be repeated
        #[arg(long, value_name = "ID", value_parser = install::parse_firefox_id)]
        firefox_extension_id: Vec<String>,
        /// Print what would change, and change nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove what `install` wrote
    Uninstall {
        #[command(flatten)]
        target: TargetArgs,
        /// Print what would change, and change nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// Show which browsers can pair
    Status {
        #[command(flatten)]
        target: TargetArgs,
    },
}

#[derive(Args)]
struct TargetArgs {
    /// Only this browser. May be repeated. The default is every browser found
    #[arg(long, value_enum)]
    browser: Vec<Browser>,
    /// For the current user. This is the default
    #[arg(long, conflicts_with = "system")]
    #[expect(dead_code, reason = "it names the default, so nothing reads it")]
    user: bool,
    /// For every user of this computer. Needs administrator rights
    #[arg(long)]
    system: bool,
}

impl TargetArgs {
    fn scope(&self) -> Scope {
        if self.system {
            Scope::System
        } else {
            Scope::User
        }
    }
}

fn main() -> ExitCode {
    let arguments: Vec<OsString> = env::args_os().skip(1).collect();
    if let Some(caller) = host::Caller::from_arguments(&arguments) {
        return run_host(&caller);
    }
    match run_installer(Cli::parse().command) {
        Ok(code) => code,
        // The reader of a pipe such as `| head` has seen enough.
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Browsers write the host's stderr to their own log. Nothing here may contain a message body.
fn run_host(caller: &host::Caller) -> ExitCode {
    if !caller.is_known(&install::allowed_ids()) {
        eprintln!("ekorre-nmh: this extension is not allowed to pair with Ekorre");
        return ExitCode::FAILURE;
    }
    match host::serve(io::stdin().lock(), io::stdout(), &IpcAddress::system()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ekorre-nmh: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run_installer(command: Command) -> io::Result<ExitCode> {
    let folders = Folders::from_environment()?;
    let mut out = io::stdout().lock();
    let installer = |target: &TargetArgs, dry_run| Installer {
        os: Os::CURRENT,
        scope: target.scope(),
        folders: folders.clone(),
        browsers: target.browser.clone(),
        dry_run,
    };
    let succeeded = match command {
        Command::Install {
            target,
            chrome_extension_id,
            firefox_extension_id,
            dry_run,
        } => {
            let ids = ExtensionIds::with(chrome_extension_id, firefox_extension_id);
            installer(&target, dry_run).install(&env::current_exe()?, &ids, &mut out)?
        }
        Command::Uninstall { target, dry_run } => {
            installer(&target, dry_run).uninstall(&mut out)?
        }
        Command::Status { target } => {
            installer(&target, false).status(&env::current_exe()?, &mut out)?
        }
    };
    if let Some(guidance) = sandbox::guidance(&folders) {
        writeln!(out, "\n{guidance}")?;
    }
    Ok(if succeeded {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
