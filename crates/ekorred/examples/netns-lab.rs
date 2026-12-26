//! Checks the real `ekorred` against a real kernel. `scripts/test-netns.sh` builds the two network
//! namespaces and runs this in both:
//!
//! - `world` is everything outside the machine: a name server, two proxies, a site, and a counter
//!   for packets that should not be there.
//! - `check` is the machine. It starts the daemon and does what programs do.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("netns-lab runs on Linux only");
}

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    linux::main()
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        error::Error,
        fs,
        io::{self, BufRead, BufReader, Read, Write},
        net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket},
        os::unix::net::{UnixListener, UnixStream},
        path::{Path, PathBuf},
        process::{Child, Command},
        sync::Mutex,
        thread::sleep,
        time::{Duration, Instant},
    };

    use ekorre_core::{
        BlockReason, Protection, Scheme, Secret, Settings, SourceId, TunnelState,
        ipc::{Client, ClientError, IpcAddress, Request, Response, Status},
    };
    use ekorre_net::testing::{
        ProxyKind, TestProxy, dns_server, echo_server_at, exit_service, fixture, udp_responder_at,
    };
    use socket2::{Domain, Socket, Type};

    type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

    const ROUTER: &str = "10.77.0.1";
    /// Off-link resolver (like 1.1.1.1), so tunnel split routes cover it unless pinned during lookup.
    const RESOLVER: &str = "198.51.100.53";
    const PROXY: &str = "203.0.113.7";
    /// Reachable through a proxy, and directly while nothing blocks.
    const SITE: &str = "198.51.100.10";
    const SITE6: &str = "2001:db8:7::10";
    const NIC: &str = "phys0";
    const MARK: u32 = 0x656b_6f72;

    pub(super) fn main() -> Result {
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["world", folder] => world(Path::new(folder)),
            ["check", folder, ekorred] => check(Path::new(folder), ekorred.into()),
            _ => Err("run scripts/test-netns.sh".into()),
        }
    }

    // Outside the machine.

    fn at(ip: &str, port: u16) -> SocketAddr {
        SocketAddr::new(ip.parse().expect("a constant address"), port)
    }

    #[tokio::main]
    async fn world(folder: &Path) -> Result {
        let asked = dns_server(at(RESOLVER, 53), "proxy.test", PROXY.parse()?).await;
        let exit =
            |ip: &str| exit_service(at("127.0.0.1", 0), ip.parse().expect("a constant address"));
        // The site answers on every way in, so that a leak succeeds and shows.
        for port in [7, 80, 443] {
            echo_server_at(at(SITE, port)).await;
            echo_server_at(at(SITE6, port)).await;
            echo_server_at(at(ROUTER, port)).await;
        }
        echo_server_at(at(RESOLVER, 443)).await;
        let echo = at(SITE, 7);
        udp_responder_at(at(SITE, 443)).await;

        let login = Some(("alice", "s3cret-pw"));
        let swedish = TestProxy::start_at(at(PROXY, 1080), ProxyKind::Socks5, login).await;
        swedish
            .route("exit.test:443", exit("192.0.2.24").await)
            .route("echo.test:7", echo)
            .route(&format!("[{SITE6}]:7"), at(SITE6, 7))
            .route(&format!("{SITE}:443"), at(SITE, 443))
            .route(&format!("{RESOLVER}:443"), at(RESOLVER, 443));
        let german = TestProxy::start_at(at(PROXY, 8080), ProxyKind::Http, login).await;
        german
            .route("exit.test:443", exit("198.51.100.24").await)
            .route("echo.test:7", echo)
            .route(&format!("{RESOLVER}:443"), at(RESOLVER, 443));
        let proxies = Mutex::new((Some(swedish), german));

        // A socket in the file system works across network namespaces.
        let listener = UnixListener::bind(folder.join("world.sock"))?;
        tokio::task::spawn_blocking(move || -> io::Result<()> {
            for client in listener.incoming() {
                let mut client = BufReader::new(client?);
                let mut question = String::new();
                client.read_line(&mut question)?;
                let mut proxies = proxies.lock().expect("no panic while it is held");
                let answer = match question.trim() {
                    "requests" => {
                        let swedish = proxies.0.as_ref().map(TestProxy::requests);
                        [swedish.unwrap_or_default(), proxies.1.requests()]
                            .concat()
                            .join(" ")
                    }
                    "lookups" => asked.lock().expect("no panic while it is held").join(" "),
                    "stop swedish proxy" => {
                        proxies.0 = None;
                        String::new()
                    }
                    "leaks" => leaks()?.to_string(),
                    other => panic!("{other}"),
                };
                client.get_mut().write_all(answer.as_bytes())?;
            }
            Ok(())
        })
        .await??;
        Ok(())
    }

    /// Packets from the machine to anything but its proxy and its name server.
    fn leaks() -> io::Result<u64> {
        let output = Command::new("nft")
            .args(["list", "counter", "inet", "lab", "leaks"])
            .output()?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let count = text
            .split_once("packets ")
            .and_then(|(_, rest)| rest.split(' ').next()?.parse().ok());
        count.ok_or_else(|| io::Error::other(format!("no counter in {text:?}")))
    }

    // Inside the machine.

    struct Lab {
        folder: PathBuf,
        ekorred: PathBuf,
        daemon: Child,
        client: Client,
        /// Packets seen outside before the daemon blocked.
        leaks_before: u64,
    }

    fn ask_world(folder: &Path, question: &str) -> Result<String> {
        let mut world = UnixStream::connect(folder.join("world.sock"))?;
        writeln!(world, "{question}")?;
        let mut answer = String::new();
        world.read_to_string(&mut answer)?;
        Ok(answer)
    }

    fn start_daemon(ekorred: &Path, folder: &Path) -> Result<(Child, Client)> {
        let socket = folder.join("ekorred.sock");
        let daemon = Command::new(ekorred)
            .arg("--socket")
            .arg(&socket)
            .arg("--state-dir")
            .arg(folder.join("state"))
            .arg("--countries")
            .arg(fixture("test-countries.mmdb"))
            // The exit check runs with full verification against the authority of the tests.
            .env("SSL_CERT_FILE", fixture("test-ca.crt"))
            .spawn()?;
        let client = wait("the daemon answers", || {
            Ok(Client::connect(&IpcAddress::new(&socket)).ok())
        })?;
        Ok((daemon, client.0))
    }

    fn wait<T>(what: &str, mut attempt: impl FnMut() -> Result<Option<T>>) -> Result<T> {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            if let Some(found) = attempt()? {
                return Ok(found);
            }
            sleep(Duration::from_millis(20));
        }
        Err(format!("waited ten seconds until {what}").into())
    }

    fn passed(what: &str) {
        println!("ok: {what}");
    }

    fn ensure(condition: bool, what: impl Into<String>) -> Result {
        if condition {
            Ok(())
        } else {
            Err(what.into().into())
        }
    }

    fn check(folder: &Path, ekorred: PathBuf) -> Result {
        wait("the world is ready", || Ok(ask_world(folder, "leaks").ok()))?;
        // Shows that the counter works and that the site is reachable without Ekorre.
        direct(SITE)?;
        direct(SITE6)?;
        let direct_path = benchmark(dial(at(SITE, 443))?)?;
        let proxy_path = benchmark(socks_stream()?)?;
        let leaks_before = ask_world(folder, "leaks")?.parse()?;
        ensure(leaks_before > 0, "the counter saw nothing")?;
        let resolv_conf = fs::read_to_string("/etc/resolv.conf")?;

        let (daemon, client) = start_daemon(&ekorred, folder)?;
        let mut lab = Lab {
            folder: folder.to_owned(),
            ekorred,
            daemon,
            client,
            leaks_before,
        };
        let result = lab.run(&resolv_conf);
        if result.is_err() {
            for (program, arguments) in [
                ("nft", &["list", "ruleset"][..]),
                ("ip", &["route"]),
                ("ip", &["-6", "route"]),
            ] {
                let _ = Command::new(program).args(arguments).status();
            }
        }
        let _ = lab.daemon.kill();
        let tunnel = result?;
        let report = serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "privacy_passed": true,
            "direct": direct_path, "socks5": proxy_path, "tunnel": tunnel,
        });
        fs::write(
            folder.join("network-results.json"),
            serde_json::to_string_pretty(&report)?,
        )?;
        println!("{report}");
        Ok(())
    }

    // Use the fixture directly for the middle baseline, without the daemon or TUN.
    fn socks_stream() -> Result<TcpStream> {
        let mut stream = dial(at(PROXY, 1080))?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.write_all(&[5, 1, 2])?;
        let mut reply = [0; 2];
        stream.read_exact(&mut reply)?;
        ensure(reply == [5, 2], "SOCKS5 method refused")?;
        stream.write_all(b"\x01\x05alice\x09s3cret-pw")?;
        stream.read_exact(&mut reply)?;
        ensure(reply == [1, 0], "SOCKS5 login refused")?;
        stream.write_all(&[5, 1, 0, 1])?;
        stream.write_all(&SITE.parse::<std::net::Ipv4Addr>()?.octets())?;
        stream.write_all(&443_u16.to_be_bytes())?;
        let mut connected = [0; 10];
        stream.read_exact(&mut connected)?;
        ensure(connected[..4] == [5, 0, 0, 1], "SOCKS5 connect failed")?;
        Ok(stream)
    }

    #[derive(serde::Serialize)]
    struct Measurements {
        median_us: f64,
        p95_us: f64,
        echo_mbps: f64,
    }

    fn benchmark(mut stream: TcpStream) -> Result<Measurements> {
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut times = [Duration::ZERO; 101];
        for (i, time) in times.iter_mut().enumerate() {
            let mut received = [0];
            let start = Instant::now();
            stream.write_all(&[i as u8])?;
            stream.read_exact(&mut received)?;
            *time = start.elapsed();
            ensure(received == [i as u8], "incorrect echo")?;
        }
        // Exclude the first exchange, which can include a lazy tunnel handshake.
        times[1..].sort_unstable();
        // Drain the echo while writing so socket buffers and delayed ACKs do not
        // turn a stream measurement into a series of stop-and-wait transfers.
        let data = vec![0x5a; 4 * 1024 * 1024];
        let mut received = vec![0; data.len()];
        let mut writer = &stream;
        let mut reader = &stream;
        let start = Instant::now();
        std::thread::scope(|scope| -> io::Result<()> {
            let send = scope.spawn(|| writer.write_all(&data));
            reader.read_exact(&mut received)?;
            send.join().expect("writer panicked")
        })?;
        let seconds = start.elapsed().as_secs_f64();
        ensure(received == data, "incorrect bulk echo")?;
        Ok(Measurements {
            median_us: (times[50] + times[51]).as_secs_f64() * 500_000.,
            p95_us: times[95].as_secs_f64() * 1_000_000.,
            echo_mbps: (data.len() * 8) as f64 / seconds / 1e6,
        })
    }

    /// Sends a line and reads it back. A timeout is an error as well.
    fn echo(mut stream: TcpStream) -> io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.write_all(b"hello")?;
        let mut reply = [0; 5];
        stream.read_exact(&mut reply)?;
        if &reply == b"hello" {
            Ok(())
        } else {
            Err(io::ErrorKind::InvalidData.into())
        }
    }

    fn dial(address: impl ToSocketAddrs) -> io::Result<TcpStream> {
        let address = address
            .to_socket_addrs()?
            .next()
            .ok_or(io::ErrorKind::NotFound)?;
        TcpStream::connect_timeout(&address, Duration::from_secs(5))
    }

    fn direct(ip: &str) -> io::Result<()> {
        echo(dial(at(ip, 80))?)
    }

    /// A program that insists on the network card, as some do to get around a VPN.
    fn from_the_card(target: SocketAddr, mark: Option<u32>) -> io::Result<TcpStream> {
        let socket = Socket::new(Domain::for_address(target), Type::STREAM, None)?;
        socket.bind_device(Some(NIC.as_bytes()))?;
        if let Some(mark) = mark {
            socket.set_mark(mark)?;
        }
        socket.connect_timeout(&target.into(), Duration::from_secs(2))?;
        Ok(socket.into())
    }

    /// The connection must fail, and at once: a program that waits for a timeout looks broken.
    fn refused<T>(what: &str, attempt: impl FnOnce() -> io::Result<T>) -> Result {
        let start = Instant::now();
        match attempt() {
            Ok(_) => Err(format!("{what} got out").into()),
            Err(_) if start.elapsed() < Duration::from_millis(500) => Ok(()),
            Err(error) => Err(format!("{what} took {:?} to fail: {error}", start.elapsed()).into()),
        }
    }

    /// For IPv6 over TCP. Linux tells a program about the refusal only when it sends again after a
    /// second, and never tells one that is bound to the network card. The packets stop all the same,
    /// and `no_leaks` counts them.
    fn stopped<T>(what: &str, attempt: impl FnOnce() -> io::Result<T>) -> Result {
        match attempt() {
            Ok(_) => Err(format!("{what} got out").into()),
            Err(_) => Ok(()),
        }
    }

    /// Sends a datagram and waits for the answer. `connect` makes ICMP errors visible.
    fn datagram(target: SocketAddr) -> io::Result<String> {
        datagram_on(target, None)
    }

    /// Same, but bound to the physical card to try bypassing the tunnel.
    fn datagram_from_the_card(target: SocketAddr) -> io::Result<String> {
        datagram_on(target, Some(NIC))
    }

    fn datagram_on(target: SocketAddr, device: Option<&str>) -> io::Result<String> {
        let socket = Socket::new(Domain::for_address(target), Type::DGRAM, None)?;
        if let Some(device) = device {
            socket.bind_device(Some(device.as_bytes()))?;
        }
        let any: SocketAddr = if target.is_ipv4() {
            at("0.0.0.0", 0)
        } else {
            at("::", 0)
        };
        socket.bind(&any.into())?;
        let socket: UdpSocket = socket.into();
        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
        socket.connect(target)?;
        socket.send(b"question")?;
        let mut answer = [0; 64];
        let length = socket.recv(&mut answer)?;
        Ok(String::from_utf8_lossy(&answer[..length]).into_owned())
    }

    impl Lab {
        fn run(&mut self, resolv_conf: &str) -> Result<Measurements> {
            let swedish = self.add_proxy("socks5://alice:s3cret-pw@proxy.test:1080", "SE")?;
            self.add_proxy("http://alice:s3cret-pw@proxy.test:8080", "DE")?;
            self.change_settings(|settings| {
                settings.exit_check_url = "https://exit.test/cdn-cgi/trace".into();
            })?;

            self.connect("SE")?;
            let status = self.connected()?;
            ensure(
                matches!(&status.state, TunnelState::Connected { source, exit: Some(exit), .. }
                if *source == swedish && exit.country == Some("SE".parse()?)),
                format!("{status:?}"),
            )?;
            ensure(status.protection == Protection::FullDevice, "no protection")?;
            passed("connected through a proxy that is known by name, with rp_filter=1");

            echo(dial("echo.test:7")?)?;
            let requests = ask_world(&self.folder, "requests")?;
            ensure(
                requests.contains("echo.test:7"),
                format!("the proxy got {requests}"),
            )?;
            let lookups = ask_world(&self.folder, "lookups")?;
            ensure(
                lookups.split(' ').all(|name| name == "proxy.test"),
                format!("the network saw lookups of {lookups}"),
            )?;
            passed("a name reaches the proxy as a name, and the network's resolver never sees it");

            echo(dial(at(SITE6, 7))?)?;
            ensure(
                ask_world(&self.folder, "requests")?.contains(&format!("[{SITE6}]:7")),
                "the proxy did not get the IPv6 address",
            )?;
            passed("an IPv6 address reaches the proxy");

            let answer = datagram(at(SITE, 443))?;
            ensure(answer == "QUESTION", format!("got {answer:?}"))?;
            passed("UDP goes through a proxy that carries it");

            let tunnel = benchmark(dial(at(SITE, 443))?)?;
            self.nothing_gets_past()?;
            echo(
                from_the_card(at(PROXY, 1080), Some(MARK))
                    .map(drop)
                    .and_then(|()| dial("echo.test:7"))?,
            )?;
            passed("only a marked socket reaches the proxy over the network card");

            self.local_network()?;
            self.proxy_without_udp()?;
            self.lost_rules()?;
            self.lost_device()?;
            self.killed_daemon()?;
            self.lost_proxy()?;
            self.disconnected(resolv_conf)?;
            self.boot_rules_and_reset()?;
            Ok(tunnel)
        }

        /// Every way around the tunnel, and then the count of packets outside.
        fn nothing_gets_past(&self) -> Result {
            refused("TCP from the network card", || {
                from_the_card(at(SITE, 80), None)
            })?;
            stopped("IPv6 from the network card", || {
                from_the_card(at(SITE6, 80), None)
            })?;
            refused("a marked socket to another host", || {
                from_the_card(at(SITE, 80), Some(MARK))
            })?;
            refused("a program that dials the proxy itself", || {
                from_the_card(at(PROXY, 1080), None)
            })?;
            refused("DNS to the router", || datagram(at(ROUTER, 53)))?;
            refused("DNS over TLS to the router", || dial(at(ROUTER, 853)))?;
            refused("DNS to the off-link resolver from the network card", || {
                datagram_from_the_card(at(RESOLVER, 53))
            })?;
            self.no_leaks()?;
            passed("sockets on the network card are refused at once, and no packet left");
            Ok(())
        }

        fn no_leaks(&self) -> Result {
            let leaks: u64 = ask_world(&self.folder, "leaks")?.parse()?;
            let new = leaks - self.leaks_before;
            ensure(
                new == 0,
                format!("{new} packets left the machine outside the tunnel"),
            )
        }

        fn local_network(&mut self) -> Result {
            // The counter outside must not take allowed local traffic for a leak.
            echo(dial(at(ROUTER, 80))?)?;
            self.leaks_before = ask_world(&self.folder, "leaks")?.parse()?;
            self.change_settings(|settings| settings.allow_lan = false)?;
            wait("the local network is closed", || {
                Ok(dial(at(ROUTER, 80)).err())
            })?;
            self.leaks_before = ask_world(&self.folder, "leaks")?.parse()?;
            refused("local traffic", || dial(at(ROUTER, 80)))?;
            self.no_leaks()?;
            passed("the local network opens and closes with the setting");
            Ok(())
        }

        fn proxy_without_udp(&self) -> Result {
            let index = fs::read_to_string("/sys/class/net/ekorre0/ifindex");
            self.connect("DE")?;
            self.connected()?;
            refused("UDP that the proxy cannot carry", || {
                datagram(at(SITE, 443))
            })?;
            echo(dial("echo.test:7")?)?;
            // Proves the off-link resolver was unpinned after lookup and stays reachable via the proxy.
            echo(dial(at(RESOLVER, 443))?)?;
            // `/sys` can belong to the first namespace, and then it says nothing here.
            if let (Ok(before), Ok(now)) =
                (index, fs::read_to_string("/sys/class/net/ekorre0/ifindex"))
            {
                ensure(before == now, "the new country got a new tunnel device")?;
            }
            self.no_leaks()?;
            passed("another country takes over with an off-link resolver, and UDP fails at once");
            self.connect("SE")?;
            self.connected()?;
            echo(dial(at(RESOLVER, 443))?)?;
            self.no_leaks()?;
            Ok(())
        }

        /// As when an administrator restarts `nftables.service`.
        fn lost_rules(&self) -> Result {
            run("nft", &["flush", "ruleset"])?;
            let flushed = Instant::now();
            self.state("the daemon notices", |status| {
                matches!(status.state, TunnelState::Connecting { .. })
            })?;
            // Nothing is blocked until then. The watcher needs a moment, and its fallback 10 seconds.
            let open = flushed.elapsed();
            ensure(
                open < Duration::from_secs(2),
                format!("the daemon noticed the lost rules only after {open:?}"),
            )?;
            self.connected()?;
            refused("TCP from the network card", || {
                from_the_card(at(SITE, 80), None)
            })?;
            echo(dial("echo.test:7")?)?;
            self.no_leaks()?;
            passed("rules that another program removed come back at once");
            Ok(())
        }

        fn lost_device(&self) -> Result {
            run("ip", &["link", "delete", "ekorre0"])?;
            let status = self.state("the daemon blocks", |status| {
                matches!(status.state, TunnelState::Blocked { .. })
            })?;
            ensure(
                status.protection == Protection::Blocking,
                "it does not claim the block",
            )?;
            refused("traffic without a tunnel", || dial(at(SITE, 80)))?;
            self.no_leaks()?;
            self.connected()?;
            echo(dial("echo.test:7")?)?;
            passed("a deleted tunnel device blocks everything, and the tunnel comes back");
            Ok(())
        }

        fn killed_daemon(&mut self) -> Result {
            // SIGKILL, so nothing gets a chance to clean up.
            self.daemon.kill()?;
            self.daemon.wait()?;
            refused("traffic after a crash", || dial(at(SITE, 80)))?;
            stopped("IPv6 after a crash", || dial(at(SITE6, 80)))?;
            refused("DNS after a crash", || datagram(at(ROUTER, 53)))?;
            refused("off-link DNS after a crash", || datagram(at(RESOLVER, 53)))?;
            self.no_leaks()?;
            passed("a killed daemon leaves everything blocked");

            (self.daemon, self.client) = start_daemon(&self.ekorred, &self.folder)?;
            self.connected()?;
            echo(dial("echo.test:7")?)?;
            self.no_leaks()?;
            passed("a new daemon goes on with the same country");
            Ok(())
        }

        fn lost_proxy(&self) -> Result {
            ask_world(&self.folder, "stop swedish proxy")?;
            let _ = dial("echo.test:7").and_then(echo);
            let status = self.state("the daemon blocks", |status| {
                matches!(status.state, TunnelState::Blocked { .. })
            })?;
            ensure(
                matches!(
                    &status.state,
                    TunnelState::Blocked {
                        reason: BlockReason::UpstreamFailed { .. },
                        ..
                    }
                ),
                format!("{status:?}"),
            )?;
            // The engine answers the TCP handshake itself, so only data shows whether anything passes.
            refused("traffic without a proxy", || direct(SITE))?;
            self.no_leaks()?;
            passed(
                "a proxy that goes away blocks everything, and the German one does not take over",
            );
            Ok(())
        }

        fn disconnected(&self, resolv_conf: &str) -> Result {
            self.ask(Request::Disconnect)?;
            wait("traffic is direct again", || Ok(direct(SITE).ok()))?;
            direct(SITE6)?;
            ensure(
                fs::read_to_string("/etc/resolv.conf")? == resolv_conf,
                "the DNS settings are not back",
            )?;
            let routes = run("ip", &["route", "show", "proto", "101"])?;
            ensure(routes.is_empty(), format!("routes are left: {routes}"))?;
            let tables = run("nft", &["list", "tables"])?;
            ensure(tables.is_empty(), format!("rules are left: {tables}"))?;
            passed("disconnecting removes the rules, the routes and the DNS setting");
            Ok(())
        }

        fn boot_rules_and_reset(&mut self) -> Result {
            self.change_settings(|settings| settings.block_when_disconnected = true)?;
            self.state("the idle machine is blocked", |status| {
                status.protection == Protection::Blocking
            })?;
            refused("traffic while idle", || dial(at(SITE, 80)))?;
            self.daemon.kill()?;
            self.daemon.wait()?;

            // As at the next start: no rules at first, and then the unit loads its file.
            run("nft", &["delete", "table", "inet", "ekorre"])?;
            direct(SITE)?;
            let rules = self.folder.join("state/boot.nft");
            run("nft", &["-f", rules.to_str().ok_or("a path in UTF-8")?])?;
            refused("traffic before the daemon starts", || dial(at(SITE, 80)))?;
            passed("the boot rules block before the daemon starts");

            let output = Command::new(&self.ekorred)
                .arg("--socket")
                .arg(self.folder.join("ekorred.sock"))
                .arg("--state-dir")
                .arg(self.folder.join("state"))
                .arg("reset-network")
                .output()?;
            ensure(output.status.success(), format!("{output:?}"))?;
            direct(SITE)?;
            ensure(!rules.exists(), "the boot rules are left")?;
            passed("reset-network opens everything again");
            Ok(())
        }

        fn ask(&self, request: Request) -> Result<Response> {
            self.client
                .call(request)
                .map_err(|error: ClientError| error.into())
        }

        fn connect(&self, country: &str) -> Result {
            let country = country.parse()?;
            self.ask(Request::Connect { country }).map(drop)
        }

        fn change_settings(&self, change: impl FnOnce(&mut Settings)) -> Result {
            let Response::Settings { mut settings } = self.ask(Request::GetSettings)? else {
                return Err("no settings".into());
            };
            change(&mut settings);
            self.ask(Request::SetSettings { settings }).map(drop)
        }

        fn add_proxy(&self, proxy: &str, country: &str) -> Result<SourceId> {
            self.ask(Request::Import {
                text: Secret::new(proxy),
                default_scheme: Scheme::Http,
                country: Some(country.parse()?),
                dry_run: false,
            })?;
            let Response::Sources { sources } = self.ask(Request::ListSources)? else {
                return Err("no sources".into());
            };
            Ok(sources.last().ok_or("the proxy was not saved")?.id)
        }

        fn state(&self, what: &str, matches: impl Fn(&Status) -> bool) -> Result<Status> {
            let status = || -> Result<Status> {
                match self.ask(Request::GetStatus)? {
                    Response::Status { status } => Ok(status),
                    other => Err(format!("{other:?}").into()),
                }
            };
            wait(what, || Ok(Some(status()?).filter(&matches))).map_err(|error| match status() {
                Ok(status) => format!("{error}, and the state is {status:?}").into(),
                Err(_) => error,
            })
        }

        fn connected(&self) -> Result<Status> {
            self.state("the tunnel is connected", |status| {
                matches!(status.state, TunnelState::Connected { .. })
            })
        }
    }

    fn run(program: &str, arguments: &[&str]) -> Result<String> {
        let output = Command::new(program).args(arguments).output()?;
        let error = String::from_utf8_lossy(&output.stderr);
        ensure(
            output.status.success(),
            format!("{program} {arguments:?}: {error}"),
        )?;
        Ok(String::from_utf8(output.stdout)?)
    }
}
