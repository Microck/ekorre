//! The daemon on a platform that changes nothing, for work on the clients. It needs no privileges.
//!
//! ```sh
//! cargo run -p ekorred --example ekorred-dev -- /tmp/ekorre-dev
//! EKORRE_SOCKET=/tmp/ekorre-dev/ekorred.sock cargo run -p ekorre-cli -- status
//! ```
//!
//! Connections through proxies and leases are real. The firewall, the routes and the tunnel are
//! not, so the protection that clients show here is not real either. That is why this is an example
//! and not a switch of the service.
//!
//! It reads the database of `scripts/fetch-geoip.sh`, unless a second argument names another one.

use std::{error::Error, path::PathBuf, sync::Arc};

use ekorre_core::ipc::IpcAddress;
use ekorre_net::{PlatformNetwork, System, platform_tls, testing::TestPlatform};
use ekorred::{Options, run};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = std::env::args_os().skip(1).map(PathBuf::from);
    let folder = arguments
        .next()
        .ok_or("usage: ekorred-dev <FOLDER> [DATABASE]")?;
    let countries = arguments
        .next()
        .unwrap_or_else(|| "data/geoip/dbip-country-lite.mmdb".into());
    let socket = folder.join("ekorred.sock");
    let options = Options {
        address: IpcAddress::new(&socket),
        state_dir: folder.join("state"),
        countries,
        updates: ekorred::Updates::of_this_service(),
    };
    let ready = || {
        println!(
            "NOTHING IS PROTECTED. This daemon only pretends to have a firewall and a tunnel."
        );
        println!("Listening on {}", socket.display());
    };
    let stop = async { drop(tokio::signal::ctrl_c().await) };
    let platform = Arc::new(TestPlatform::default());
    // Where the check for an update goes without a proxy. Otherwise it finds no network.
    if let Ok(server) = std::env::var("EKORRE_TEST_GITHUB") {
        platform.route_direct("github.com:443", server.parse()?);
    }
    // Reuse the host's real resolver discovery so hostname proxies (like gate.decodo.com) resolve.
    if let Ok(system) = System::new(&options.state_dir) {
        platform.set_resolvers(system.system_resolvers());
    }
    run(options, platform, platform_tls()?, ready, stop).await?;
    Ok(())
}
