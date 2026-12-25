//! The calls into Windows that have no safe wrapper: the route table, the list of adapters and the
//! notice about a new desktop proxy. Every `unsafe` block of the Windows code is in this file.

#![allow(unsafe_code)]

use std::{
    ffi::c_void,
    fs, io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::Path,
    ptr, slice,
    sync::OnceLock,
};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedSender;
use windows::{
    Win32::{
        Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
            },
            Variant::VARIANT,
            Wmi::{
                IEnumWbemClassObject, IWbemClassObject, IWbemLocator, WBEM_E_INVALID_CLASS,
                WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_FLAG_UPDATE_ONLY,
                WBEM_GENERIC_FLAG_TYPE, WBEM_INFINITE, WbemLocator,
            },
        },
    },
    core::{BSTR, Error as WinError, HRESULT, Interface, w},
};
use windows_sys::Win32::{
    Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_OBJECT_ALREADY_EXISTS, NO_ERROR},
    NetworkManagement::IpHelper::{
        CreateIpForwardEntry2, DeleteIpForwardEntry2, FreeMibTable, GAA_FLAG_SKIP_ANYCAST,
        GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, GetIpForwardTable2, GetIpInterfaceEntry,
        IF_TYPE_PROP_VIRTUAL, IP_ADAPTER_ADDRESSES_LH, InitializeIpForwardEntry,
        InitializeIpInterfaceEntry, MIB_IPFORWARD_ROW2, MIB_IPINTERFACE_ROW, NotifyRouteChange2,
    },
    NetworkManagement::Ndis::{IfOperStatusUp, NET_LUID_LH},
    Networking::{
        WinInet::{INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED, InternetSetOptionW},
        WinSock::{
            AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6, SOCKADDR_INET,
        },
    },
};

use crate::private_file::write_private_file;

/// The interface and next hop of a route, for one address family.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct WayOut {
    interface: u64,
    next_hop: Option<IpAddr>,
}

/// Ekorre never adds a default route, so the answer is the way out without the tunnel.
pub(super) fn default_route(v6: bool) -> Option<WayOut> {
    let target = if v6 {
        IpAddr::V6(Ipv6Addr::UNSPECIFIED)
    } else {
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    };
    best_route(target, None, true).map(|(_, way)| way)
}

/// The best non-tunnel route matching `target`, returning its prefix length and hop.
/// A route with prefix > 1 (such as a local subnet) already beats Ekorre's `/1` tunnel routes.
pub(super) fn route_for(target: IpAddr, tunnel: Option<u64>) -> Option<(u8, WayOut)> {
    best_route(target, tunnel, false)
}

fn best_route(target: IpAddr, tunnel: Option<u64>, default_only: bool) -> Option<(u8, WayOut)> {
    let family = if target.is_ipv6() { AF_INET6 } else { AF_INET };
    let mut table = ptr::null_mut();
    // SAFETY: the call writes one pointer into `table`, which is valid for that.
    if unsafe { GetIpForwardTable2(family, &mut table) } != NO_ERROR {
        return None;
    }
    // SAFETY: the call succeeded, so `table` points to a header and `NumEntries` rows after it,
    // which stay valid until `FreeMibTable`. Nothing below keeps a reference past that call.
    let best = unsafe {
        let count = (*table).NumEntries as usize;
        let rows = slice::from_raw_parts(
            (&raw const (*table).Table).cast::<MIB_IPFORWARD_ROW2>(),
            count,
        );
        rows.iter()
            .filter(|row| tunnel.is_none_or(|luid| row.InterfaceLuid.Value != luid))
            .filter(|row| {
                let prefix = row.DestinationPrefix.PrefixLength;
                if default_only {
                    prefix == 0
                } else {
                    prefix == 0 || matches_prefix(&row.DestinationPrefix.Prefix, prefix, target)
                }
            })
            .min_by_key(|row| {
                (
                    u8::MAX - row.DestinationPrefix.PrefixLength,
                    row.Metric
                        .saturating_add(interface_metric(family, row.InterfaceLuid)),
                )
            })
            .map(|row| {
                (
                    row.DestinationPrefix.PrefixLength,
                    WayOut {
                        interface: row.InterfaceLuid.Value,
                        next_hop: read_address(&row.NextHop),
                    },
                )
            })
    };
    // SAFETY: `table` came from `GetIpForwardTable2` and is freed once.
    unsafe { FreeMibTable(table.cast()) };
    best
}

fn matches_prefix(address: &SOCKADDR_INET, prefix: u8, target: IpAddr) -> bool {
    // SAFETY: a `SOCKADDR_INET` is a complete address of either family.
    let Some(network) = (unsafe { read_socket_address((&raw const *address).cast()) }) else {
        return false;
    };
    let bits = u32::from(prefix);
    match (network, target) {
        (IpAddr::V4(net), IpAddr::V4(ip)) if prefix <= 32 => {
            let mask = u32::MAX.checked_shl(32 - bits).unwrap_or(0);
            net.to_bits() & mask == ip.to_bits() & mask
        }
        (IpAddr::V6(net), IpAddr::V6(ip)) if prefix <= 128 => {
            let mask = u128::MAX.checked_shl(128 - bits).unwrap_or(0);
            net.to_bits() & mask == ip.to_bits() & mask
        }
        _ => false,
    }
}

fn interface_metric(family: u16, interface: NET_LUID_LH) -> u32 {
    let mut row = MIB_IPINTERFACE_ROW::default();
    // SAFETY: both calls take a pointer to one row, which `row` provides. The second one reads the
    // family and the interface that are set in between.
    unsafe {
        InitializeIpInterfaceEntry(&mut row);
        row.Family = family;
        row.InterfaceLuid = interface;
        if GetIpInterfaceEntry(&mut row) == NO_ERROR {
            row.Metric
        } else {
            u32::MAX
        }
    }
}

/// A route to `network/prefix`. Without `next_hop` the network is on the link itself.
fn route_row(network: IpAddr, prefix: u8, way: WayOut) -> MIB_IPFORWARD_ROW2 {
    let mut row = MIB_IPFORWARD_ROW2::default();
    // SAFETY: the call fills the one row that the pointer names.
    unsafe { InitializeIpForwardEntry(&mut row) };
    row.InterfaceLuid = NET_LUID_LH {
        Value: way.interface,
    };
    row.DestinationPrefix.Prefix = write_address(network);
    row.DestinationPrefix.PrefixLength = prefix;
    let on_link = match network {
        IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
    };
    row.NextHop = write_address(way.next_hop.unwrap_or(on_link));
    row.Metric = 0;
    row
}

pub(super) fn add_route(network: IpAddr, prefix: u8, way: WayOut) -> io::Result<()> {
    let row = route_row(network, prefix, way);
    // SAFETY: `row` is initialized and lives through the call.
    match unsafe { CreateIpForwardEntry2(&row) } {
        NO_ERROR | ERROR_OBJECT_ALREADY_EXISTS => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

pub(super) fn remove_route(network: IpAddr, prefix: u8, way: WayOut) {
    let row = route_row(network, prefix, way);
    // SAFETY: `row` is initialized and lives through the call. A missing route is not a problem.
    unsafe { DeleteIpForwardEntry2(&row) };
}

/// A way out through the interface with this identifier, straight onto the link.
pub(super) fn through(interface: u64) -> WayOut {
    WayOut {
        interface,
        next_hop: None,
    }
}

/// A network adapter as Windows shows it to the user.
pub(super) struct Adapter {
    pub(super) name: String,
    /// The name of the driver or of the product that made it.
    pub(super) description: String,
    pub(super) is_up: bool,
    /// Made by a program that carries packets itself, as Wintun and WireGuard do. The dial-up kind
    /// does not count, because it can be the way to the internet.
    pub(super) is_virtual: bool,
    pub(super) addresses: Vec<IpAddr>,
    pub(super) resolvers: Vec<IpAddr>,
}

/// Empty when Windows gives no answer.
pub(super) fn adapters() -> Vec<Adapter> {
    const FLAGS: u32 = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    // Pointers inside the list need the alignment of the struct, which `u64` has.
    let mut buffer: Vec<u64> = vec![0; 4096];
    loop {
        let mut size = u32::try_from(buffer.len() * 8).expect("the list is small");
        let first = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: `first` points to `size` writable bytes, and `size` is valid for the answer.
        let code =
            unsafe { GetAdaptersAddresses(AF_UNSPEC.into(), FLAGS, ptr::null(), first, &mut size) };
        match code {
            NO_ERROR => return read_adapters(first),
            ERROR_BUFFER_OVERFLOW => buffer.resize(size as usize / 8 + 1, 0),
            _ => return Vec::new(),
        }
    }
}

/// `adapter` starts a list that `GetAdaptersAddresses` wrote and that is still allocated.
fn read_adapters(mut adapter: *const IP_ADAPTER_ADDRESSES_LH) -> Vec<Adapter> {
    let mut found = Vec::new();
    // SAFETY: each pointer in the linked lists is null or points into the buffer of the caller. The
    // two texts end with a zero. A socket address names its own size through its family, which
    // `read_socket_address` checks before it reads the rest.
    unsafe {
        while let Some(entry) = adapter.as_ref() {
            adapter = entry.Next;
            let (mut addresses, mut resolvers) = (Vec::new(), Vec::new());
            let mut address = entry.FirstUnicastAddress.cast_const();
            while let Some(entry) = address.as_ref() {
                address = entry.Next;
                addresses.extend(read_socket_address(entry.Address.lpSockaddr));
            }
            let mut server = entry.FirstDnsServerAddress.cast_const();
            while let Some(entry) = server.as_ref() {
                server = entry.Next;
                resolvers.extend(read_socket_address(entry.Address.lpSockaddr));
            }
            found.push(Adapter {
                name: read_text(entry.FriendlyName),
                description: read_text(entry.Description),
                is_up: entry.OperStatus == IfOperStatusUp,
                is_virtual: entry.IfType == IF_TYPE_PROP_VIRTUAL,
                addresses,
                resolvers,
            });
        }
    }
    found
}

/// # Safety
///
/// `text` is null or points to a text in UTF-16 that ends with a zero.
unsafe fn read_text(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the caller promises the zero, so nothing after it is read.
    unsafe {
        let length = (0..).take_while(|at| *text.add(*at) != 0).count();
        String::from_utf16_lossy(slice::from_raw_parts(text, length))
    }
}

/// # Safety
///
/// `address` is null or points to a complete socket address of the family that it names.
unsafe fn read_socket_address(address: *const SOCKADDR) -> Option<IpAddr> {
    // SAFETY: the caller promises that the family is readable and that the rest matches it.
    unsafe {
        match address.as_ref()?.sa_family {
            AF_INET => {
                let v4 = *address.cast::<SOCKADDR_IN>();
                Some(Ipv4Addr::from(v4.sin_addr.S_un.S_addr.to_ne_bytes()).into())
            }
            AF_INET6 => {
                let v6 = *address.cast::<SOCKADDR_IN6>();
                Some(Ipv6Addr::from(v6.sin6_addr.u.Byte).into())
            }
            _ => None,
        }
    }
}

/// `None` for an unspecified address, which stands for "on the link".
fn read_address(address: &SOCKADDR_INET) -> Option<IpAddr> {
    // SAFETY: a `SOCKADDR_INET` is a complete address of either family.
    let ip = unsafe { read_socket_address((&raw const *address).cast()) };
    ip.filter(|ip| !ip.is_unspecified())
}

fn write_address(ip: IpAddr) -> SOCKADDR_INET {
    let mut address = SOCKADDR_INET::default();
    match ip {
        IpAddr::V4(ip) => {
            let mut v4 = SOCKADDR_IN {
                sin_family: AF_INET,
                ..Default::default()
            };
            v4.sin_addr.S_un.S_addr = u32::from_ne_bytes(ip.octets());
            address.Ipv4 = v4;
        }
        IpAddr::V6(ip) => {
            let mut v6 = SOCKADDR_IN6 {
                sin6_family: AF_INET6,
                ..Default::default()
            };
            v6.sin6_addr.u.Byte = ip.octets();
            address.Ipv6 = v6;
        }
    }
    address
}

static ROUTE_CHANGES: OnceLock<UnboundedSender<()>> = OnceLock::new();

/// Sends a message after every change of the route table, for the rest of the process.
pub(super) fn watch_routes(changes: UnboundedSender<()>) -> io::Result<()> {
    unsafe extern "system" fn on_change(_: *const c_void, _: *const MIB_IPFORWARD_ROW2, _: i32) {
        if let Some(changes) = ROUTE_CHANGES.get() {
            // Fails when the watching task is gone.
            let _ = changes.send(());
        }
    }
    let _ = ROUTE_CHANGES.set(changes);
    let mut handle = ptr::null_mut();
    // SAFETY: the callback uses only a static, so it stays valid for ever, and the call writes one
    // handle. The handle is never closed, because the notices end with the process.
    let code =
        unsafe { NotifyRouteChange2(AF_UNSPEC, Some(on_change), ptr::null(), 0, &mut handle) };
    if code == NO_ERROR {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

/// Tells running programs to read their proxy setting again.
pub(super) fn announce_proxy() {
    for option in [INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_OPTION_REFRESH] {
        // SAFETY: both options take no handle and no data, which null and zero say.
        unsafe { InternetSetOptionW(ptr::null(), option, ptr::null(), 0) };
    }
}

/// Sets `DefaultOutboundAction` on every registered `MSFT_NetFirewallHyperVVMSetting` in
/// `ROOT\StandardCimv2` (`4` = Block, `0` = NotConfigured). Runs in-process over COM/WMI instead
/// of spawning PowerShell and loading the NetSecurity module.
///
/// `ours` lists the settings that Ekorre itself changed, one per line. Only those are ever lifted,
/// because the user can have a block of their own.
pub(super) fn set_hyperv_outbound_block(blocks: bool, ours: &Path) -> io::Result<()> {
    // RPC_C_AUTHN_WINNT (10) and RPC_C_AUTHZ_NONE (0) from rpcdce.h.
    const RPC_C_AUTHN_WINNT: u32 = 10;
    const RPC_C_AUTHZ_NONE: u32 = 0;
    const ACTION_NOT_CONFIGURED: i32 = 0;
    const ACTION_BLOCK: i32 = 4;

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: matches a successful `CoInitializeEx` on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    // SAFETY: `CoInitializeEx` is safe to call on any thread; `ComGuard` balances it only when
    // it returns `S_OK` or `S_FALSE`. `RPC_E_CHANGED_MODE` means COM is already initialized here.
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let _com = if hr == S_OK || hr == S_FALSE {
        ComGuard(true)
    } else if hr == RPC_E_CHANGED_MODE {
        ComGuard(false)
    } else {
        return Err(io::Error::from_raw_os_error(hr.0));
    };

    let target = if blocks {
        ACTION_BLOCK
    } else {
        ACTION_NOT_CONFIGURED
    };
    let mut changed: Vec<String> = match fs::read_to_string(ours) {
        Ok(list) => list.lines().map(str::to_owned).collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    if !blocks && changed.is_empty() {
        return Ok(());
    }
    let to_io = |error: WinError| io::Error::from_raw_os_error(error.code().0);
    let missing_class = |code: HRESULT| code == HRESULT(WBEM_E_INVALID_CLASS.0);

    // SAFETY: COM is initialized on this thread and every pointer/interface obeys COM lifetimes.
    unsafe {
        let locator: IWbemLocator =
            CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).map_err(to_io)?;
        let services = locator
            .ConnectServer(
                &BSTR::from(r"ROOT\StandardCimv2"),
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                0,
                &BSTR::new(),
                None,
            )
            .map_err(to_io)?;
        CoSetProxyBlanket(
            &services,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
        .map_err(to_io)?;

        let enumerator: IEnumWbemClassObject = match services.CreateInstanceEnum(
            &BSTR::from("MSFT_NetFirewallHyperVVMSetting"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        ) {
            Ok(enumerator) => enumerator,
            // Older Windows builds lack the Hyper-V firewall class: nothing to undo when opening.
            Err(error) if !blocks && missing_class(error.code()) => return Ok(()),
            Err(error) if missing_class(error.code()) => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Hyper-V firewall WMI class is unavailable",
                ));
            }
            Err(error) => return Err(to_io(error)),
        };
        let _ = CoSetProxyBlanket(
            &enumerator
                .cast::<windows::core::IUnknown>()
                .map_err(to_io)?,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        );

        let mut batch: [Option<IWbemClassObject>; 16] = Default::default();
        loop {
            let mut returned = 0;
            let status = enumerator.Next(WBEM_INFINITE, &mut batch, &mut returned);
            if status.is_err() {
                if !blocks && missing_class(status) {
                    return Ok(());
                }
                if missing_class(status) {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Hyper-V firewall WMI class is unavailable",
                    ));
                }
                return Err(io::Error::from_raw_os_error(status.0));
            }
            if returned == 0 {
                break;
            }
            for slot in &mut batch[..returned as usize] {
                let Some(setting) = slot.take() else {
                    continue;
                };
                let mut current = VARIANT::default();
                if setting
                    .Get(w!("DefaultOutboundAction"), 0, &mut current, None, None)
                    .is_ok()
                    && i32::try_from(&current).ok() == Some(target)
                {
                    continue;
                }
                let mut id = VARIANT::default();
                setting
                    .Get(w!("InstanceID"), 0, &mut id, None, None)
                    .map_err(to_io)?;
                let id = BSTR::try_from(&id).map_err(to_io)?.to_string();
                let is_ours = changed.contains(&id);
                if blocks && !is_ours {
                    // The list comes first, so that a crash cannot leave a block that nobody lifts.
                    changed.push(id);
                    write_private_file(ours, changed.join("\n").as_bytes())?;
                } else if !blocks && !is_ours {
                    continue;
                }
                let value = VARIANT::from(target);
                setting
                    .Put(w!("DefaultOutboundAction"), 0, &value, 0)
                    .map_err(to_io)?;
                services
                    .PutInstance(
                        &setting,
                        WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_UPDATE_ONLY.0),
                        None,
                        None,
                    )
                    .map_err(to_io)?;
            }
        }
    }
    if !blocks {
        fs::remove_file(ours)?;
    }
    Ok(())
}
