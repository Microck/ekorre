//! Lookups in a real database file. The test builds a small one, so it needs no download.

use std::{fs, net::IpAddr, path::Path};

use ekorre_core::GeoDb;

/// Writes the parts of the MaxMind DB format that a country database uses:
/// <https://maxmind.github.io/MaxMind-DB/>.
struct Database {
    /// Two records for each node: the branch for bit 0 and the branch for bit 1.
    nodes: Vec<[Record; 2]>,
    records: Vec<u8>,
}

#[derive(Clone, Copy)]
enum Record {
    Empty,
    Node(usize),
    /// An offset in the data section.
    Data(usize),
}

fn text(value: &str) -> Vec<u8> {
    assert!(value.len() < 29, "longer strings need a size byte");
    [&[2 << 5 | value.len() as u8], value.as_bytes()].concat()
}

/// Type 5 is `uint16`, and type 6 is `uint32`.
fn number(kind: u8, value: u32) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let bytes = if kind == 5 { &bytes[2..] } else { &bytes[..] };
    [&[kind << 5 | bytes.len() as u8], bytes].concat()
}

fn map(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut encoded = vec![7 << 5 | entries.len() as u8];
    for (key, value) in entries {
        encoded.extend(text(key));
        encoded.extend(value);
    }
    encoded
}

impl Database {
    fn new() -> Self {
        Self {
            nodes: vec![[Record::Empty; 2]],
            records: Vec::new(),
        }
    }

    /// `network` is in the IPv6 tree, where IPv4 lives under `::/96`.
    fn insert(&mut self, network: u128, prefix: u32, record: Vec<u8>) {
        let data = Record::Data(self.records.len());
        self.records.extend(record);
        let mut node = 0;
        for depth in 0..prefix {
            let bit = (network >> (127 - depth) & 1) as usize;
            if depth == prefix - 1 {
                self.nodes[node][bit] = data;
            } else if let Record::Node(next) = self.nodes[node][bit] {
                node = next;
            } else {
                self.nodes.push([Record::Empty; 2]);
                let next = self.nodes.len() - 1;
                self.nodes[node][bit] = Record::Node(next);
                node = next;
            }
        }
    }

    fn write(&self, path: &Path) {
        let count = self.nodes.len();
        let mut file = Vec::new();
        for record in self.nodes.iter().flatten() {
            let value = match record {
                Record::Empty => count,
                Record::Node(node) => *node,
                Record::Data(offset) => count + 16 + offset,
            };
            file.extend(&(value as u32).to_be_bytes()[1..]);
        }
        file.extend([0; 16]);
        file.extend(&self.records);
        file.extend(b"\xab\xcd\xefMaxMind.com");
        // `uint64` is an extended type: the second byte holds the type minus 7.
        let build_epoch = [&[4, 2][..], &1_798_118_830_u32.to_be_bytes()].concat();
        file.extend(map(&[
            ("binary_format_major_version", number(5, 2)),
            ("binary_format_minor_version", number(5, 0)),
            ("build_epoch", build_epoch),
            ("database_type", text("Test-Country")),
            ("description", map(&[("en", text("Test"))])),
            ("ip_version", number(5, 6)),
            ("node_count", number(6, count as u32)),
            ("record_size", number(5, 24)),
        ]));
        fs::write(path, file).unwrap();
    }
}

fn record(code: &str) -> Vec<u8> {
    map(&[("country", map(&[("iso_code", text(code))]))])
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

#[test]
fn addresses_resolve_to_their_country() {
    let mut database = Database::new();
    let v4 = |address: &str| u128::from(u32::from(address.parse::<std::net::Ipv4Addr>().unwrap()));
    let v6 = |address: &str| u128::from(address.parse::<std::net::Ipv6Addr>().unwrap());
    database.insert(v4("192.0.2.0"), 96 + 24, record("SE"));
    database.insert(v4("198.51.100.0"), 96 + 24, record("ZZ"));
    database.insert(v4("203.0.113.0"), 96 + 24, map(&[("country", map(&[]))]));
    database.insert(v6("2001:db8::"), 32, record("DE"));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("country.mmdb");
    database.write(&path);

    let countries = GeoDb::open(&path).unwrap();
    let name = |address: &str| countries.country(ip(address)).map(|country| country.name());
    assert_eq!(name("192.0.2.24"), Some("Sweden"));
    assert_eq!(name("::ffff:192.0.2.24"), Some("Sweden"));
    assert_eq!(name("2001:db8::24"), Some("Germany"));
    assert_eq!(name("127.0.0.1"), None, "not listed");
    assert_eq!(name("198.51.100.24"), None, "not a country");
    assert_eq!(name("203.0.113.24"), None, "a record without a country");
}

#[test]
fn a_missing_or_foreign_file_is_an_error() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("country.mmdb");
    assert!(GeoDb::open(&path).is_err());
    fs::write(&path, "not a database").unwrap();
    assert!(GeoDb::open(&path).is_err());
}

/// Run it with `cargo test -p ekorre-core -- --ignored` after `scripts/fetch-geoip.sh`.
#[test]
#[ignore = "needs the file from scripts/fetch-geoip.sh"]
fn the_downloaded_database_knows_public_addresses() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../data/geoip/dbip-country-lite.mmdb"
    );
    let countries = GeoDb::open(Path::new(path)).unwrap();
    let name = |address: &str| countries.country(ip(address)).map(|country| country.name());
    // A Swedish university and the German national research network.
    assert_eq!(name("130.237.28.40"), Some("Sweden"));
    assert_eq!(name("2001:638::1"), Some("Germany"));
    assert_eq!(name("192.168.1.1"), None);
}
