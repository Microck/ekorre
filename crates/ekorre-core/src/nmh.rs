//! Native messaging between the browser extension and `ekorre-nmh`: JSON with a 32-bit length in
//! front, in native byte order.

use std::io::{ErrorKind, Read, Write};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use uuid::Uuid;

use crate::{
    country::CountryCode,
    frame::{self, FrameError, JsonError},
    ipc::{IpcError, Lease},
    machine::Protection,
};

pub const NMH_PROTOCOL_VERSION: u32 = 1;

/// Browsers reject host messages above 1 MB.
const MAX_HOST_MESSAGE_BYTES: usize = 1_000_000;

const MAX_EXTENSION_MESSAGE_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionMessage {
    pub id: u64,
    pub request: ExtensionRequest,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExtensionRequest {
    /// Must come first. Status events follow the reply.
    Hello {
        protocol: u32,
    },
    /// Keep the braces. serde ignores `deny_unknown_fields` on a variant without them, and this
    /// enum must reject any extra field, such as a password.
    ListCountries {},
    OpenLease {
        country: CountryCode,
    },
    CloseLease {
        lease: Uuid,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HostMessage {
    Response { id: u64, outcome: HostOutcome },
    Event { event: HostEvent },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostOutcome {
    Ok(HostResponse),
    Error(IpcError),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostResponse {
    Welcome {
        protocol: u32,
        desktop: DesktopStatus,
    },
    Countries {
        countries: Vec<CountryCode>,
    },
    Lease {
        lease: Lease,
    },
    Done,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostEvent {
    DesktopChanged {
        desktop: DesktopStatus,
    },
    /// The daemon closed this lease. The extension asks for a new one if it still needs it.
    LeaseEnded {
        lease: Uuid,
    },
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

/// Waits for the next message of the extension. `None` when the browser closed the pipe.
pub fn read_message<T: DeserializeOwned>(reader: &mut impl Read) -> Result<Option<T>, FrameError> {
    let mut length = Vec::new();
    reader.take(4).read_to_end(&mut length)?;
    let length = match <[u8; 4]>::try_from(length) {
        Ok(length) => u32::from_ne_bytes(length) as usize,
        Err(partial) if partial.is_empty() => return Ok(None),
        Err(_) => return Err(FrameError::Truncated),
    };
    if length > MAX_EXTENSION_MESSAGE_BYTES {
        return Err(FrameError::TooLong);
    }
    let mut body = vec![0; length];
    reader
        .read_exact(&mut body)
        .map_err(|error| match error.kind() {
            ErrorKind::UnexpectedEof => FrameError::Truncated,
            _ => FrameError::Io(error),
        })?;
    Ok(Some(
        serde_json::from_slice(&body).map_err(JsonError::from)?,
    ))
}

/// Writes one message to the browser and flushes it.
pub fn write_message(writer: &mut impl Write, message: &impl Serialize) -> Result<(), FrameError> {
    let body = frame::encode(message);
    if body.len() > MAX_HOST_MESSAGE_BYTES {
        return Err(FrameError::TooLong);
    }
    let length = u32::try_from(body.len()).expect("the limit fits in 32 bits");
    writer.write_all(&length.to_ne_bytes())?;
    writer.write_all(&body)?;
    writer.flush()?;
    Ok(())
}
