//! The `ekorre` command. It holds no network code: every command talks to `ekorred`.

mod args;
mod commands;
mod output;

use std::{
    io::{self, Write},
    process::ExitCode,
};

use clap::Parser;
use ekorre_core::ipc::IpcAddress;

use commands::{Failure, Finished};

fn main() -> ExitCode {
    let command = args::Cli::parse().command;
    let mut out = io::stdout().lock();
    let result = commands::run(command, &IpcAddress::system(), &mut out)
        .and_then(|finished| Ok(out.flush().map(|()| finished)?));
    let (text, code) = match result {
        Ok(Finished::Done) => return ExitCode::SUCCESS,
        Ok(Finished::Blocked) => return ExitCode::from(4),
        // The reader of a pipe such as `| head` has seen enough.
        Err(Failure::Output(error)) if error.kind() == io::ErrorKind::BrokenPipe => {
            return ExitCode::SUCCESS;
        }
        Err(Failure::Output(error)) => (error.to_string(), 1),
        Err(Failure::Message(text)) => (text, 1),
        Err(Failure::Unreachable(text)) => (text, 3),
    };
    eprintln!("error: {text}");
    ExitCode::from(code)
}
