//! The list of countries to connect to, and the picker that forms use.

use ekorre_core::{
    CountryCode, CountryEntry, CountryVerdict, ProbeReport, SourceView, TunnelState,
};
use rune::{El, Tx, col, el, icon, row, text};

use super::{
    Kind, arrow, block, body, button, group, hint, inset_ring, link_row, paragraph, pressable,
    radio_mark, remark, ring, search, section, with_footer,
};
use crate::{
    import::{proxies, scheme_name},
    model::{CountryList, Page, Pick, State},
    service::{Inventory, Task},
    status::{ago, probe_failure},
    theme::{ALERT, CHECK, CHEVRON_DOWN, CHEVRON_UP, CLOSE, theme},
};

/// The countries under "Recent". The tray lists more, because it has no search.
const SHOWN_RECENT: usize = 3;

/// What the last check says about a country or a proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    /// It carries the connection now.
    Connected,
    /// A check saw traffic come out there.
    Observed,
    Unchecked,
    /// A check saw another country.
    Disputed(CountryCode),
    Failed,
}

fn listed_country(
    source: &SourceView,
    report: &ProbeReport,
    country: Option<CountryCode>,
) -> Option<CountryCode> {
    country.or_else(|| match &source.countries[..] {
        [only] => Some(*only),
        _ => report.country,
    })
}

fn probe_applies(source: &SourceView, report: &ProbeReport, country: Option<CountryCode>) -> bool {
    let asks = source.is_account || source.asks_for_country();
    !asks || report.country == listed_country(source, report, country)
}

impl Health {
    /// Without `country`, the one that the proxy is listed for.
    pub fn of_source(source: &SourceView, country: Option<CountryCode>) -> Self {
        let Some(report) = &source.last_probe else {
            return Self::Unchecked;
        };
        // Where Ekorre asks for a country, a check is about that one and says nothing about the
        // others. Any other proxy has one exit, whatever its country was at the time of the check.
        if !probe_applies(source, report, country) {
            return Self::Unchecked;
        }
        let listed = listed_country(source, report, country);
        if probe_failure(report).is_some() {
            return Self::Failed;
        }
        let seen = report.exit.as_ref().and_then(|exit| exit.country);
        match (CountryVerdict::new(listed, seen), seen) {
            (CountryVerdict::Match, _) => Self::Observed,
            (CountryVerdict::Disputed, Some(seen)) => Self::Disputed(seen),
            _ => Self::Unchecked,
        }
    }

    /// One proxy that works there is enough for a country.
    fn of_country(sources: &[&SourceView], country: CountryCode) -> Self {
        let all: Vec<Self> = sources
            .iter()
            .map(|source| Self::of_source(source, Some(country)))
            .collect();
        let is_disputed = |health: &Self| matches!(health, Self::Disputed(_));
        if let Some(disputed) = all.iter().find(|health| is_disputed(health)) {
            *disputed
        } else if all.contains(&Self::Observed) {
            Self::Observed
        } else if !all.is_empty() && all.iter().all(|health| *health == Self::Failed) {
            Self::Failed
        } else {
            Self::Unchecked
        }
    }

    fn words(self) -> String {
        match self {
            Self::Connected => "connected now".to_owned(),
            Self::Observed => "exit check matched this country".to_owned(),
            Self::Unchecked => "not checked".to_owned(),
            Self::Disputed(seen) => format!("exit check saw {}", seen.name()),
            Self::Failed => "the last check failed".to_owned(),
        }
    }

    /// The shapes differ, so the colour is never the only sign. The words are in the description of
    /// the row.
    pub fn mark(self) -> El {
        let t = theme();
        let mark = match self {
            Self::Connected => icon(&CHECK, 16.0).color(t.success_text),
            Self::Observed => el().size(8.0, 8.0).radius(4.0).fill(t.success_indicator),
            Self::Unchecked => ring(),
            Self::Disputed(_) => icon(&ALERT, 14.0).color(t.warning_indicator),
            Self::Failed => icon(&CLOSE, 14.0).color(t.danger_indicator),
        };
        // Names line up below each other, whatever the size of the mark.
        el().size(16.0, 16.0).center().child(mark).a11y_hidden()
    }
}

/// "not checked", "checked 5 min ago", "check saw Belgium".
pub fn last_check(
    s: &State,
    source: &SourceView,
    country: Option<CountryCode>,
    health: Health,
) -> String {
    match (&source.last_probe, health) {
        _ if s.is_busy(&Task::Probe(source.id)) => "checking".to_owned(),
        (_, Health::Failed) => "check failed".to_owned(),
        (_, Health::Disputed(seen)) => format!("check saw {}", seen.name()),
        (Some(report), Health::Observed) => format!("checked {}", ago(report.checked_at, s.now)),
        // The proxy works, but the check could not tell the country.
        (Some(report), _)
            if probe_applies(source, report, country) && source.countries.len() < 2 =>
        {
            format!("checked {}", ago(report.checked_at, s.now))
        }
        _ => "not checked".to_owned(),
    }
}

/// By name in any part, or by the two-letter code.
fn matches(country: CountryCode, wanted: &str) -> bool {
    let wanted = wanted.trim().to_lowercase();
    wanted.is_empty()
        || country.name().to_lowercase().contains(&wanted)
        || country.as_str().eq_ignore_ascii_case(&wanted)
}

/// The search stays above the list while the list scrolls.
fn searchable(s: &State, list: El) -> El {
    col()
        .key("searchable")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(search(s))
        .child(list)
}

pub fn list(s: &State) -> El {
    let Some(online) = s.online() else {
        return offline();
    };
    let inventory = match &online.inventory {
        Ok(inventory) => inventory,
        Err(reason) => return body([unread_remark(reason)]),
    };
    if inventory.countries.is_empty() {
        return body([block("empty")
            .gap(theme().space.s3)
            .child(remark(
                "No countries yet. Add a proxy to populate this list.",
            ))
            .child(
                button("add-proxies", "Add proxies", Kind::Primary, true)
                    .on_press(|s: &mut State, tx: &mut Tx| s.open(Page::Proxies, tx)),
            )]);
    }

    // Reading a login for every country again would be slow with a long list.
    let asking: Vec<bool> = inventory
        .sources
        .iter()
        .map(SourceView::asks_for_country)
        .collect();
    let wanted = s.search.text.trim();
    let entry = |country: CountryCode| {
        let mut entries = inventory.countries.iter();
        entries.find(|entry| entry.country == Some(country))
    };
    let rows = |list: CountryList, entries: Vec<(&CountryEntry, CountryCode)>| {
        let key = match list {
            CountryList::Recent => "recent-countries",
            CountryList::All => "all-countries",
        };
        group(
            key,
            entries.into_iter().flat_map(|(entry, country)| {
                country_rows(s, inventory, &asking, list, entry, country)
            }),
        )
    };

    let mut children = Vec::new();
    let recent: Vec<_> = s
        .recent
        .iter()
        .filter_map(|country| Some((entry(*country)?, *country)))
        .take(SHOWN_RECENT)
        .collect();
    if wanted.is_empty() && !recent.is_empty() {
        children.push(section("Recent").pt(0.0));
        children.push(rows(CountryList::Recent, recent));
    }
    // The daemon sorts them by name.
    let found: Vec<_> = inventory
        .countries
        .iter()
        .filter_map(|entry| Some((entry, entry.country?)))
        .filter(|(_, country)| matches(*country, wanted))
        .collect();
    if !found.is_empty() {
        let heading = section("All countries");
        children.push(if children.is_empty() {
            heading.pt(0.0)
        } else {
            heading
        });
        children.push(rows(CountryList::All, found));
    }
    let mut unplaced = inventory.countries.iter();
    if wanted.is_empty()
        && let Some(entry) = unplaced.find(|entry| entry.country.is_none())
    {
        children.push(group("no-country", [unplaced_row(entry)]));
    }
    if children.is_empty() {
        children.push(remark(format!(
            "No countries match \"{wanted}\". Clear the search to see all."
        )));
    }
    searchable(s, body(children))
}

/// In place of a list that the daemon refused to give.
pub fn unread(reason: &str) -> String {
    format!("Ekorre could not read your proxies. {reason}")
}

pub fn unread_remark(reason: &str) -> El {
    paragraph(unread(reason), theme().label, theme().danger_text)
}

pub fn offline() -> El {
    body([remark(
        "The Ekorre service is not running. Go back and try again.",
    )])
}

/// The row of a country, and its proxies while it is open.
fn country_rows(
    s: &State,
    inventory: &Inventory,
    asking: &[bool],
    list: CountryList,
    entry: &CountryEntry,
    country: CountryCode,
) -> Vec<El> {
    let t = theme();
    let name = country.name();
    // The row stays the one that the user picked, also when websites see another country.
    let state = s.online().map(|online| &online.status.state).filter(
        |state| matches!(state, TunnelState::Connected { country: on, .. } if *on == country),
    );
    let is_connected = state.is_some();
    let seen = state.and_then(TunnelState::disputed_country);
    let sources: Vec<&SourceView> = inventory
        .sources
        .iter()
        .zip(asking)
        .filter(|(source, asks)| **asks || source.countries.contains(&country))
        .map(|(source, _)| source)
        .collect();
    let checked = Health::of_country(&sources, country);
    let health = match seen {
        Some(seen) => Health::Disputed(seen),
        None if is_connected => Health::Connected,
        None => checked,
    };
    let is_open = s.opened.contains(&(list, country));
    // A country can be in both lists, and every key and name must be unique.
    let prefix = match list {
        CountryList::Recent => "recent",
        CountryList::All => "country",
    };

    let connect = pressable(format!("{prefix}-{country}"), "button")
        .label(match seen {
            Some(seen) => format!("{name}, connected, but websites see {}", seen.name()),
            None if is_connected => format!("Connected to {name}"),
            None => format!("Connect to {name}"),
        })
        .description(format!(
            "{}, {}",
            proxies(entry.sources as usize),
            health.words()
        ))
        .grow(1.0)
        .shrink()
        .py(t.space.s2)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if is_connected {
                s.back(tx);
            } else {
                s.connect(country, tx);
            }
        })
        .child(health.mark())
        .child(s.flags.view(country))
        .child(
            paragraph(
                name,
                t.strong,
                if health == Health::Connected {
                    t.success_text
                } else {
                    t.text
                },
            )
            .shrink()
            .a11y_hidden(),
        );
    let expand = inset_ring(
        el().key(format!("{prefix}-{country}-proxies"))
            .role("button")
            .label(format!("Proxies in {name}"))
            .expanded(is_open)
            .w(t.size.row)
            .min_h(t.size.row)
            .self_stretch()
            .center()
            .fill(t.raised)
            .hover_fill(t.raised_hover)
            .on_press(move |s: &mut State, tx: &mut Tx| s.toggle_country(list, country, tx))
            .child(
                icon(if is_open { &CHEVRON_UP } else { &CHEVRON_DOWN }, 18.0)
                    .color(t.text_secondary)
                    .a11y_hidden(),
            ),
    );
    let mut rows = vec![row().w_full().gap(t.border).child(connect).child(expand)];
    if !is_open {
        return rows;
    }
    if matches!(checked, Health::Disputed(_)) {
        rows.push(
            col()
                .w_full()
                .pl(28.0)
                .pr(t.space.s4)
                .py(10.0)
                .fill(t.surface)
                .child(hint(
                    "Exit IP maps to another country. GeoIP databases can lag behind residential \
                     IPs.",
                )),
        );
    }
    rows.extend(sources.into_iter().map(|source| {
        let health = Health::of_source(source, Some(country));
        let detail = format!(
            "{}, {}",
            scheme_name(source.scheme),
            last_check(s, source, Some(country), health)
        );
        source_row(
            format!("{prefix}-{country}-{}", source.id.short()),
            source,
            &detail,
            health,
        )
        .pl(28.0)
        .fill(t.surface)
        .hover_fill(t.surface_hover)
    }));
    rows
}

/// A proxy with the result of its last check. A press opens its page, because the daemon connects by
/// country and not by proxy.
pub fn source_row(key: String, source: &SourceView, detail: &str, health: Health) -> El {
    let t = theme();
    let id = source.id;
    pressable(key, "button")
        .label(source.label.clone())
        .description(detail.to_owned())
        .py(t.space.s2)
        .on_press(move |s: &mut State, tx: &mut Tx| s.open(Page::Proxy(id), tx))
        .child(health.mark())
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(1.0)
                .child(
                    text(source.label.clone())
                        .font(t.mono)
                        .color(t.text)
                        .w_full()
                        .truncate()
                        .help_when_truncated(source.label.clone()),
                )
                .child(hint(detail))
                .a11y_hidden(),
        )
        .child(arrow())
}

/// Proxies without a country cannot be connected to by country. They need one first.
fn unplaced_row(entry: &CountryEntry) -> El {
    let count = proxies(entry.sources as usize);
    link_row("unplaced", "No country", &count)
        .on_press(|s: &mut State, tx: &mut Tx| s.open(Page::Proxies, tx))
}

pub fn picker(s: &State, pick: Pick) -> El {
    let t = theme();
    // What "no country" means depends on what the choice is for.
    let (none, about) = match pick {
        Pick::Proxy(id) if s.source(id).is_some_and(SourceView::asks_for_country) => (
            Some("Not set"),
            "Sets the default country for this proxy. Ekorre can request any country from this \
             provider.",
        ),
        Pick::Proxy(_) => (
            Some("Auto-detect from exit IP"),
            "Overrides the detected country.",
        ),
        Pick::Paste if s.import.asks_for_country() => (
            Some("Not set"),
            "Ekorre asks the provider for this country. You can switch to any other later.",
        ),
        Pick::Paste => (
            Some("Not set"),
            "Where every proxy in this list is. It does not ask your provider for this country.",
        ),
        Pick::Account => (None, "Select the countries included in your plan."),
        Pick::Scope | Pick::AutoConnect => (None, ""),
    };
    let is_chosen = |country: Option<CountryCode>| match (pick, country) {
        (Pick::Proxy(id), country) => s
            .source(id)
            .is_some_and(|source| source.country_override == country),
        (Pick::Paste, country) => s.import.country == country,
        (Pick::Account, Some(country)) => s.account.countries.contains(&country),
        (Pick::Account, None) => false,
        (Pick::Scope, country) => s.launch_country == country,
        (Pick::AutoConnect, country) => s
            .online()
            .and_then(|online| online.settings.as_ref())
            .is_some_and(|settings| settings.auto_connect == country),
    };
    let is_offered = |country: CountryCode| {
        let has_proxy = |inventory: &Inventory| {
            let mut entries = inventory.countries.iter();
            entries.any(|entry| entry.country == Some(country))
        };
        !matches!(pick, Pick::Scope | Pick::AutoConnect) || s.inventory().is_some_and(has_proxy)
    };
    let is_multiple = pick == Pick::Account;
    let role = if is_multiple { "checkbox" } else { "radio" };
    let choice = |key: String, name: &str, country: Option<CountryCode>| {
        let chosen = is_chosen(country);
        let mark = if is_multiple {
            chosen.then(|| icon(&CHECK, t.size.icon).color(t.accent_text).a11y_hidden())
        } else {
            Some(radio_mark(chosen))
        };
        pressable(key, role)
            .label(name.to_owned())
            .checked(chosen)
            .py(t.space.s2)
            .on_press(move |s: &mut State, tx: &mut Tx| s.pick(pick, country, tx))
            .children(country.map(|country| s.flags.view(country)))
            .child(
                paragraph(name, t.strong, t.text)
                    .grow(1.0)
                    .shrink()
                    .a11y_hidden(),
            )
            .children(mark)
    };

    // The search hides most of the list, so the choices so far are above it.
    let chosen: Vec<&str> = s.account.countries.iter().map(|c| c.name()).collect();
    let mut children = Vec::new();
    if is_multiple && !chosen.is_empty() {
        children.push(hint(format!("Chosen: {}", chosen.join(", "))));
    } else if !about.is_empty() {
        children.push(hint(about));
    }
    if let Some(none) = none
        && s.search.text.trim().is_empty()
    {
        children.push(group(
            "no-choice",
            [choice("pick-none".to_owned(), none, None)],
        ));
    }
    let offered = CountryCode::all().iter().copied();
    let found: Vec<El> = offered
        .filter(|country| is_offered(*country))
        .filter(|country| matches(*country, &s.search.text))
        .map(|country| choice(format!("pick-{country}"), country.name(), Some(country)))
        .collect();
    children.push(if found.is_empty() {
        remark(format!(
            "No countries match \"{}\". Check the spelling or use a two-letter code.",
            s.search.text.trim()
        ))
    } else {
        group("choices", found)
    });
    let page = searchable(s, body(children));
    if !is_multiple {
        return page;
    }
    // One choice closes the page. After several, the user has to say when they are done. A name in
    // the search is not a choice yet, so the button waits for one.
    let has_choice = !s.account.countries.is_empty();
    let done = button("picked", "Done", Kind::Primary, has_choice)
        .on_press(|s: &mut State, tx: &mut Tx| s.back(tx));
    with_footer(page, col().child(done))
}
