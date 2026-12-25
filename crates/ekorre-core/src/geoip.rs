use std::{net::IpAddr, path::Path};

use maxminddb::{MaxMindDbError, Reader, path};

use crate::country::CountryCode;

/// A country database in MaxMind format, such as DB-IP Country Lite.
pub struct GeoDb(Reader<Vec<u8>>);

#[derive(Debug, thiserror::Error)]
#[error("the country database cannot be read: {0}")]
pub struct GeoDbError(#[from] MaxMindDbError);

impl GeoDb {
    pub fn open(path: &Path) -> Result<Self, GeoDbError> {
        Ok(Self(Reader::open_readfile(path)?))
    }

    /// `None` when the address is not listed. A record that cannot be read counts as not listed,
    /// because an unknown country never blocks a connection.
    pub fn country(&self, ip: IpAddr) -> Option<CountryCode> {
        // An IPv4 address can arrive as `::ffff:192.0.2.1`, which the database does not index.
        let record = self.0.lookup(ip.to_canonical()).ok()?;
        let code: &str = record.decode_path(&path!["country", "iso_code"]).ok()??;
        code.parse().ok()
    }
}
