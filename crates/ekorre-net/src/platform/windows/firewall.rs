//! Filters in the Windows Filtering Platform.
//!
//! The filters of a policy survive the daemon and end with a reboot. The boot block survives a
//! reboot and has the lowest weight, so any policy decides before it.

use std::{env, io, net::IpAddr};

use wfp::{
    ActionType, AppIdConditionBuilder, Condition, FilterBuilder, FilterEngineBuilder,
    FilterEnumerator, FilterLifetime, FilterWeight, Guid, IcmpConditionBuilder,
    InterfaceConditionBuilder, IpAddressConditionBuilder, Layer, LoopbackConditionBuilder,
    PortConditionBuilder, ProtocolConditionBuilder, ProviderBuilder, SubLayerBuilder, Transaction,
    delete_filter,
};

use crate::{
    firewall_plan::{Case, Neighbour, Protocol, Rule, Sender, Through, Verdict, plan},
    platform::FirewallPolicy,
};

const PROVIDER: Guid = Guid::from_u128(0x6b0f_3f0a_5a55_4d5c_9d0b_656b_6f72_7265);
const SUBLAYER: Guid = Guid::from_u128(0x0e2c_91d4_7f0e_4b27_8a51_656b_6f72_7265);
/// `FWP_E_ALREADY_EXISTS`
const ALREADY_EXISTS: i32 = 0x8032_0009_u32.cast_signed();

/// Permits everything above the boot block while the policy is `Open`.
const OPEN_NAME: &str = "Ekorre allows all traffic";
const BOOT_NAME: &str = "Ekorre blocks until its service starts";
const POLICY_NAME: &str = "Ekorre policy";

/// The heaviest filter that matches decides, so the first one of a list gets this weight and each
/// further one a little less. Every filter of a policy outweighs every one of the boot block.
const POLICY_WEIGHT: u64 = 2_000_000;
const BOOT_WEIGHT: u64 = 1_000_000;

/// One case of the plan in the terms of Windows.
struct Filter {
    action: ActionType,
    /// `None` applies to both address families.
    v6: Option<bool>,
    conditions: Vec<Condition>,
}

/// Replaces every filter of Ekorre in one transaction. On failure the old ones stay. `boot_block`
/// is the policy from the start of Windows until the daemon loads one.
pub(super) fn load(
    policy: &FirewallPolicy,
    resolvers: &[IpAddr],
    tunnel: Option<u64>,
    boot_block: Option<&FirewallPolicy>,
) -> io::Result<()> {
    let mut engine = FilterEngineBuilder::default().open()?;
    let transaction = Transaction::new(&mut engine)?;
    let provider = ProviderBuilder::default()
        .name("Ekorre")
        .guid(PROVIDER)
        .persistent();
    exists(provider.add(&transaction))?;
    let sublayer = SubLayerBuilder::default()
        .name("Ekorre")
        .guid(SUBLAYER)
        .provider(PROVIDER)
        .weight(u16::MAX)
        .persistent();
    exists(sublayer.add(&transaction))?;
    for (id, _) in own_filters(&transaction)? {
        delete_filter(&transaction, id)?;
    }

    if let Some(boot_block) = boot_block {
        // Nobody has opened a tunnel or looked up a resolver by then.
        let filters = spell(&plan(boot_block, &[]), None)?;
        for lifetime in [FilterLifetime::Boottime, FilterLifetime::Persistent] {
            add(&transaction, BOOT_NAME, lifetime, BOOT_WEIGHT, &filters)?;
        }
    }
    let lifetime = FilterLifetime::Default;
    if *policy != FirewallPolicy::Open {
        let filters = spell(&plan(policy, resolvers), tunnel)?;
        add(&transaction, POLICY_NAME, lifetime, POLICY_WEIGHT, &filters)?;
    } else if boot_block.is_some() {
        let everything = Filter {
            action: ActionType::Permit,
            v6: None,
            conditions: Vec::new(),
        };
        add(
            &transaction,
            OPEN_NAME,
            lifetime,
            POLICY_WEIGHT,
            &[everything],
        )?;
    }
    transaction.commit()
}

/// Whether a policy or the boot block still stops traffic.
pub(super) fn is_loaded() -> io::Result<bool> {
    let mut engine = FilterEngineBuilder::default().open()?;
    let transaction = Transaction::new(&mut engine)?;
    let filters = own_filters(&transaction)?;
    Ok(!filters.is_empty() && !filters.iter().any(|(_, name)| name == OPEN_NAME))
}

fn exists(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.raw_os_error() == Some(ALREADY_EXISTS) => Ok(()),
        result => result,
    }
}

fn own_filters(transaction: &Transaction<'_>) -> io::Result<Vec<(u64, String)>> {
    let mut filters = FilterEnumerator::new(transaction)?;
    let mut own = Vec::new();
    while let Some(filter) = filters.next() {
        let filter = filter?;
        if filter.provider() == Some(PROVIDER) {
            let name = filter.name().unwrap_or_default();
            own.push((filter.id(), name.to_string_lossy().into_owned()));
        }
    }
    Ok(own)
}

fn add(
    transaction: &Transaction<'_>,
    name: &str,
    lifetime: FilterLifetime,
    first_weight: u64,
    filters: &[Filter],
) -> io::Result<()> {
    for (filter, lighter) in filters.iter().zip(0..) {
        for (layer, is_v6) in [(Layer::ConnectV4, false), (Layer::ConnectV6, true)] {
            if filter.v6.is_some_and(|v6| v6 != is_v6) {
                continue;
            }
            let builder = FilterBuilder::default()
                .name(name)
                .action(filter.action)
                .layer(layer)
                .sublayer(SUBLAYER)
                .provider(PROVIDER)
                .weight(FilterWeight::Exact(first_weight - lighter))
                .lifetime(lifetime);
            filter
                .conditions
                .iter()
                .cloned()
                .fold(builder, |builder, condition| builder.condition(condition))
                .add(transaction)?;
        }
    }
    Ok(())
}

/// The plan as filters, in the same order. Without a tunnel its rules match nothing, so they are
/// left out.
fn spell(plan: &[Rule], tunnel: Option<u64>) -> io::Result<Vec<Filter>> {
    let mut filters = Vec::new();
    for rule in plan {
        let mut conditions = Vec::new();
        match (&rule.through, tunnel) {
            (Through::Anything, _) => {}
            (Through::Loopback, _) => conditions.push(LoopbackConditionBuilder::new().build()),
            (Through::Tunnel(_), Some(luid)) => {
                conditions.push(InterfaceConditionBuilder::local().luid(luid).build());
            }
            (Through::Tunnel(_), None) => continue,
        }
        if rule.sender == Sender::Daemon {
            let program = env::current_exe()?;
            conditions.push(AppIdConditionBuilder::new().equal(&program)?.build());
        }
        for case in rule.cases() {
            filters.push(Filter {
                action: match rule.verdict {
                    Verdict::Accept => ActionType::Permit,
                    Verdict::Refuse | Verdict::Prohibit => ActionType::Block,
                },
                v6: match (case.network, case.neighbour) {
                    (Some((ip, _)), _) => Some(ip.is_ipv6()),
                    (None, Some(_)) => Some(true),
                    (None, None) => None,
                },
                conditions: [conditions.clone(), conditions_of(case)].concat(),
            });
        }
    }
    Ok(filters)
}

fn conditions_of(case: Case) -> Vec<Condition> {
    let mut conditions = Vec::new();
    if let Some((network, prefix)) = case.network {
        let remote = IpAddressConditionBuilder::remote();
        conditions.push(match network {
            IpAddr::V4(ip) => remote.subnet_v4(ip, prefix).build(),
            IpAddr::V6(ip) => remote.subnet_v6(ip, prefix).build(),
        });
    }
    if let Some(protocol) = case.protocol {
        conditions.push(match protocol {
            Protocol::Tcp => ProtocolConditionBuilder::tcp().build(),
            Protocol::Udp => ProtocolConditionBuilder::udp().build(),
        });
    }
    if let Some(port) = case.from_port {
        conditions.push(PortConditionBuilder::local().equal(port).build());
    }
    if let Some(port) = case.to_port {
        conditions.push(PortConditionBuilder::remote().equal(port).build());
    }
    if let Some(message) = case.neighbour {
        // The numbers of RFC 4861.
        let message = match message {
            Neighbour::RouterSolicit => 133,
            Neighbour::Solicit => 135,
            Neighbour::Advert => 136,
        };
        conditions.push(ProtocolConditionBuilder::icmpv6().build());
        conditions.push(IcmpConditionBuilder::r#type().equal(message).build());
    }
    conditions
}
