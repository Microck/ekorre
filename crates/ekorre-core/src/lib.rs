//! Pure logic shared by every Ekorre program: values in, values out.
//!
//! `docs/ARCHITECTURE.md` is the contract for everything here. The domain types are at the root of
//! the crate. [`ipc`] and [`nmh`] hold the messages of the two protocols.

mod check_url;
mod config;
mod country;
mod frame;
mod geoip;
mod import;
mod inventory;
pub mod ipc;
mod machine;
pub mod nmh;
mod observe;
mod template;
mod usage;
mod value;

pub use check_url::{CheckUrl, CheckUrlError};
pub use config::{
    AccountSpec, CONFIG_VERSION, Config, ConfigError, ConfigExport, MAX_SOURCES, Mode,
    ProviderAccount, ProxySource, SessionMode, Settings, StaticProxy, write_private_file,
};
pub use country::{CountryCode, UnknownCountry};
pub use frame::{FrameError, JsonError};
pub use geoip::{GeoDb, GeoDbError};
pub use import::{
    ImportError, ImportOutcome, ImportRow, ParsedOutcome, ParsedRow, format_endpoint, parse_list,
};
pub use inventory::{CountryEntry, SourceView, group_by_country};
pub use machine::{
    BlockReason, ConnectStage, Effect, ErrorReason, Input, Machine, Protection, Resume,
    TunnelState, protection,
};
pub use observe::{
    Check, CountryVerdict, ExitObservation, PortCheck, ProbeReport, UpstreamFailure, parse_exit_ip,
};
pub use template::{
    BadSessionToken, EndpointTemplate, IpSession, ProviderTemplate, SessionToken, TemplateError,
    documented_ports_notice, provider_presets, random_country_notice,
};
pub use usage::{ByteCount, Month, MonthlyUsage, Usage, UsageLedger, format_bytes};
pub use value::{Credentials, Scheme, Secret, SourceId, UnixMillis, UpstreamProxy, sentence};
