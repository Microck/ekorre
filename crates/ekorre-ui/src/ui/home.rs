//! The main view: the map with the country in the colour of the state, the squirrel that stands on
//! it, and a panel at the bottom with the state, the details and the buttons.

use std::f32::consts::PI;

use ekorre_core::{CountryCode, SourceId, SourceView, documented_ports_notice};
use rune::{
    Anim, El, Icon, LiveRegion, ScrollSpec, TextCase, Transition, Tx, col, el, icon, row, text,
};

use super::{
    Kind, answers, arrow, asking, bar, button, button_frame, button_text, carries, checking,
    countries::unread,
    hint, icon_button, notice, paragraph,
    squirrel::{circle, disc, ring, ripple, searching, squirrel, tail},
    strip, turning, window_buttons,
};
use crate::{
    banner::{Action, Banner, Connection, SIGN_IN_MINUTES, Second, SwitchRow, Tone},
    map::{MAP_SIZE, has_pin},
    model::{Confirm, Daemon, Page, State},
    service::{Snapshot, Task},
    setup::Change,
    status::{
        CAP_WARNING, cap_warning, closed_ports, cost, exit_country, month_usage, refused_ports,
    },
    theme::{
        ACCOUNT, ALERT, CHEVRON_UP, GEAR, Look, PROXIES, REFRESH, SLIDERS, StatusColors, WIFI,
        theme,
    },
};

/// Where the pin points, from the top of the canvas. The panel is below it in every state of a
/// window of the normal size.
const PIN_Y: f32 = 132.0;
/// The middle of the disc above the pin.
const DISC_Y: f32 = PIN_Y - 58.0;
/// The seconds that a new map gets to reach the graphics card.
const MAP_ARRIVAL: f32 = 0.06;
/// The room on the right of the panel for the button that opens the details.
const CHEVRON_ROOM: f32 = 32.0;

/// The header, the strip below it and the rest.
pub fn view(s: &State, controls: f32) -> (El, Option<El>, El) {
    let banner = s.banner();
    (
        header(s, &banner, controls),
        top_notice(s, &banner),
        canvas(s, &banner),
    )
}

fn header(s: &State, banner: &Banner, controls: f32) -> El {
    let t = theme();
    let link = |key, label, image, page: Page| {
        icon_button(key, label, image).on_press(move |s: &mut State, tx: &mut Tx| s.open(page, tx))
    };
    bar(s, t.space.s3, controls)
        .gap(t.space.s2)
        .child(el().key("logo").child(squirrel(s, banner, 32.0, false)))
        .child(
            text("Ekorre")
                .role("heading")
                .level(1)
                .font(t.wordmark)
                .text_case(TextCase::Uppercase)
                .color(t.text)
                .grow(1.0),
        )
        .child(
            row()
                .children(
                    s.online()
                        .map(|_| link("open-proxies", "Proxies", &PROXIES, Page::Proxies)),
                )
                // Settings also says what this program is and what it cannot do, with or without
                // the service.
                .child(link("open-settings", "Settings", &GEAR, Page::Settings)),
        )
        .children(window_buttons(s))
}

/// The one sentence below the header: the result of the last action, or the first warning.
fn top_notice(s: &State, banner: &Banner) -> Option<El> {
    let t = theme();
    if let Some(notice) = notice(s) {
        return Some(notice);
    }
    let online = s.online()?;
    if let Err(reason) = &online.inventory {
        return Some(strip(&ALERT, t.danger_indicator, &unread(reason)).role("alert"));
    }
    if s.has_update() {
        return Some(update(s));
    }
    let warnings = warnings(online, banner);
    let first = warnings.first()?;
    Some(strip(&ALERT, t.warning_indicator, first).role("status"))
}

/// The app is newer than the service it talks to. Nothing is wrong yet, so the user picks the moment.
fn update(s: &State) -> El {
    let t = theme();
    let (text, label) = if s.is_setting_up() {
        ("Enter your password in the macOS prompt.", "Updating")
    } else {
        (
            "Finish updating Ekorre's background service. Your internet will pause for a few \
             seconds.",
            "Update",
        )
    };
    strip(&ALERT, t.warning_indicator, text)
        .items_center()
        .child(
            button("update-service", label, Kind::Primary, !s.is_setting_up())
                .on_press(|s: &mut State, _: &mut Tx| s.set_up(Change::Install)),
        )
}

/// What will not work, before and during a connection. The most important one comes first.
fn warnings(online: &Snapshot, banner: &Banner) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(name) = &online.other_vpn {
        lines.push(format!(
            "{name} is active too. If Ekorre cannot connect, turn {name} off."
        ));
    }
    let connection = banner.connection.as_ref();
    if let Some(source) = connection.and_then(|on| source(online, on.source)) {
        let mut ports = online.refused_ports.clone();
        ports.extend(source.last_probe.iter().flat_map(closed_ports));
        ports.sort_unstable();
        ports.dedup();
        lines.extend(refused_ports(&ports));
    }
    lines.extend(online.usage.as_ref().and_then(cap_warning));
    // Before connecting, only the provider's own list can warn.
    if let Action::Connect(country) | Action::Reconnect(country) = banner.main {
        let sources = online.inventory.iter().flat_map(|known| &known.sources);
        lines.extend(
            sources
                .filter(|source| source.countries.contains(&country))
                .find_map(|source| {
                    documented_ports_notice(&source.label, &source.documented_ports)
                }),
        );
    }
    lines
}

fn canvas(s: &State, banner: &Banner) -> El {
    let t = theme();
    let shown = s.maps.shown();
    // The map of another country comes a moment later. The pin waits for it, because until then it
    // would stand on the wrong one.
    let place = shown.map_or(banner.place, |(country, _)| country);
    let colors = t
        .status(banner.look)
        .filter(|_| banner.place.is_some_and(has_pin));
    let pin = colors
        .zip(place)
        .map(|(colors, place)| pin(s, banner, colors, place));
    let is_searching = matches!(s.daemon, Daemon::Starting) || s.is_setting_up();
    let searching = (is_searching && pin.is_none()).then(|| {
        el().key("search")
            .absolute_frac(0.5, 0.0)
            .offset(-t.size.pin / 2.0, DISC_Y - t.size.pin / 2.0)
            .child(searching(s))
    });
    landscape(s, 0.0, PIN_Y)
        .clip_corners([0.0; 4])
        .children(
            super::scope::shortcut(s, Page::Scope, "open-scope")
                .map(|chip| chip.absolute(12.0, 12.0)),
        )
        .children(pin)
        .children(searching)
        .child(panel(s, banner))
}

pub(super) fn landscape(s: &State, fraction: f32, offset: f32) -> El {
    let t = theme();
    let ocean = t.ocean;
    let shown = s.maps.shown();
    let map = shown.map(|(_, map)| {
        el().key("map")
            .absolute_frac(0.5, fraction)
            .offset(-MAP_SIZE / 2.0, offset - MAP_SIZE / 2.0)
            .size(MAP_SIZE, MAP_SIZE)
            .a11y_hidden()
            // The same country in the colour of another state does not fade: that colour is news.
            .child_exit_motion(if s.maps.has_moved {
                t.motion.map.into()
            } else {
                Anim::INSTANT
            })
            .child(
                // Rune draws what leaves above what comes, so the old map fades out over the new
                // one. It stays whole for a moment first, because the graphics card needs a few
                // frames to take in a picture of this size.
                el().key(format!("map-{:?}", map.id()))
                    .absolute(0.0, 0.0)
                    .size(MAP_SIZE, MAP_SIZE)
                    .animated_changes()
                    .transition(Transition::opacity())
                    .transition_motion(Anim::INSTANT, Anim::INSTANT)
                    .exit_delay(MAP_ARRIVAL)
                    .pixels(map.pixels()),
            )
    });
    // The land fades into the sea towards the edges, so that the panel and the pin stand out.
    let vignette = el()
        .key("vignette")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .radial_gradient(
            [0.5, 0.25],
            [400.0, 420.0],
            [
                (0.0, ocean.alpha(0.0)),
                (0.45, ocean.alpha(0.0)),
                (0.75, ocean.alpha(0.45)),
                (1.0, ocean),
            ],
        )
        .a11y_hidden();
    el().key("canvas")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(ocean)
        .children(map)
        .child(vignette)
}

/// The squirrel on its country, in a ring with the colour of the state.
fn pin(s: &State, banner: &Banner, colors: &StatusColors, place: CountryCode) -> El {
    const SPOT: f32 = 56.0;
    const TAIL: f32 = 16.0;

    let t = theme();
    let color = colors.indicator;
    let size = t.size.pin;
    let top = DISC_Y - size / 2.0;
    let is_connecting = banner.progress.is_some();
    // Another pending change, or a check of a proxy. The words are in the panel.
    let is_pending = s.is_waiting()
        || banner.look == Look::Connecting
        || s.busy.iter().any(|task| matches!(task, Task::Probe(_)));
    let dot = circle(11.0, if is_connecting { t.sunken } else { color });
    let spot = circle(SPOT, color.alpha(0.25))
        .child(circle(20.0, t.sunken).child(circle(16.0, t.text).child(dot)));
    let below = |size: f32, y: f32| {
        el().absolute((t.size.pin - size) / 2.0, y - size / 2.0 - top)
            .size(size, size)
    };
    // Everything is in one box, so that it moves as one and rounds to the pixels as one.
    let standing = el()
        .key(format!("pin-{place}"))
        .absolute_frac(0.5, 0.0)
        .offset(-size / 2.0, top)
        .size(size, PIN_Y + SPOT / 2.0 - top)
        .animated_changes()
        .transition(Transition::asymmetric(
            Transition::offset(0.0, -18.0).combined(Transition::opacity()),
            // The old one still shows the state from before.
            Transition::none(),
        ))
        .transition_motion(t.motion.drop, Anim::INSTANT)
        .transition_opacity_motion(t.motion.press, Anim::INSTANT);
    // The pin itself moves, but the ring and the spot show the state, so they change at once.
    let parts = el()
        .size(size, PIN_Y + SPOT / 2.0 - top)
        .instant_changes()
        .child(below(SPOT, PIN_Y).children(ripple(s, SPOT, color)))
        .child(below(SPOT, PIN_Y).child(spot))
        .child(below(TAIL, PIN_Y - 26.0).child(tail(TAIL)))
        .child(
            disc()
                .absolute(0.0, 0.0)
                .children(ring(banner.progress, color, is_pending))
                .child(squirrel(s, banner, 42.0, true)),
        );
    el().key("pin")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .a11y_hidden()
        .child(standing.child(parts))
}

fn panel(s: &State, banner: &Banner) -> El {
    let t = theme();
    let is_asking = s.confirm == Some(Confirm::SignIn);
    let sign_in = format!("Allow Wi-Fi sign-in ({SIGN_IN_MINUTES} min)");

    let mut scroll = col()
        .key("scroll")
        // Not `w_full`, which would leave out the margins.
        .self_stretch()
        .min_h(0.0)
        .shrink()
        // Room for the focus rings, which the edge of the scrolling part would cut off.
        .padding(t.space.s1)
        .mx(-t.space.s1)
        .my(-t.space.s1)
        .scroll(ScrollSpec::default())
        .child(status(s, banner));
    if is_asking {
        scroll = scroll.child(
            paragraph(
                format!(
                    "For {SIGN_IN_MINUTES} minutes, web traffic and DNS from any app bypass your \
                     proxy so you can sign in. The network can see sites and servers your device \
                     contacts. Ekorre reconnects automatically."
                ),
                t.label,
                t.text,
            )
            .key("confirm-about")
            .mt(t.space.s1),
        );
    } else {
        scroll = scroll
            .children(banner.countdown.as_ref().map(|countdown| {
                paragraph(countdown.clone(), t.label, t.text_secondary)
                    .key("countdown")
                    .mt(t.space.s1)
            }))
            .children(sign_in_link(s, banner))
            .children(account_link(s, banner));
    }
    let connected = s.online().zip(banner.connection.as_ref());
    if let Some((online, connection)) = connected {
        let details = details(s, online, banner, connection);
        scroll = scroll.child(
            col()
                .key("drawer")
                .w_full()
                .animated_changes()
                // It goes at once with its connection.
                .transition(Transition::none())
                .animated_height_auto(s.details_open, t.motion.disclosure)
                .child(if s.details_open {
                    details
                } else {
                    // It stays in place, so that it can close as it opened. Nothing in it can be
                    // reached until then.
                    details.inert()
                }),
        );
    }

    let actions = col().key("actions").w_full().gap(t.space.s2).pt(t.space.s4);
    let mut card = col()
        .key("panel")
        .w_full()
        .max_w(480.0)
        .min_h(0.0)
        .shrink()
        .padding(t.space.s4)
        .radius(t.radius.panel)
        .backdrop_blur(t.panel_blur)
        .fill(t.panel)
        .border(t.border, t.highlight)
        .box_shadow(t.panel_shadow)
        .child(scroll)
        .children(connected.map(|_| chevron(s)));
    card = if is_asking {
        asking(card, &sign_in).child(actions.children(answers(&sign_in, "Keep blocking")))
    } else {
        card.child(actions.children(buttons(s, banner)))
    };
    // The column fills the canvas and packs the panel to its end, so a long panel scrolls and the
    // buttons stay in view. It has a key because the map and the pin come and go before it, and the
    // keyboard focus must not go with them.
    col()
        .key("panel-frame")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .justify_end()
        .items_center()
        .padding(t.space.s3)
        .child(card)
}

/// The state, the country, and what that means for traffic.
fn status(s: &State, banner: &Banner) -> El {
    let t = theme();
    let title = match (banner.tone, t.status(banner.look)) {
        (Tone::Held, _) => t.text,
        (Tone::Warning, _) => t.warning_text,
        (Tone::Look, Some(colors)) => colors.title,
        (Tone::Unknown, _) | (Tone::Look, None) => t.text_secondary,
    };
    // For the button that opens the details.
    let room = if banner.connection.is_some() {
        CHEVRON_ROOM
    } else {
        0.0
    };
    let mut view = col()
        .key("status")
        .role("status")
        .live_region(if banner.look == Look::Blocked {
            LiveRegion::Assertive
        } else {
            LiveRegion::Polite
        })
        .w_full()
        .child(
            paragraph(banner.title.clone(), t.status_title, title)
                .key("status-title")
                .text_case(TextCase::Uppercase)
                .pr(room),
        )
        .children(banner.place.map(|country| {
            paragraph(country.name(), t.title, t.text)
                .key("status-country")
                .mt(2.0)
                .pr(room)
        }));
    if s.confirm == Some(Confirm::SignIn) {
        return view;
    }
    if let Some(Connection { exit, .. }) = &banner.connection {
        let (address, style) = match exit {
            None => ("Exit address not checked yet".to_owned(), t.label),
            Some(exit) => (exit.ip.to_string(), t.mono),
        };
        view = view.child(
            paragraph(address, style, t.text_secondary)
                .key("status-address")
                .mt(2.0)
                .selectable(true),
        );
    }
    view = view.children(banner.dispute.as_ref().map(|dispute| {
        paragraph(dispute.clone(), t.label, t.warning_text)
            .key("status-dispute")
            .mt(t.space.s1)
    }));
    if banner.look == Look::ProxyBypass {
        return view.child(
            paragraph(banner.lines.join(" "), t.label, t.warning_text)
                .key("status-0")
                .mt(t.space.s2),
        );
    }
    // Blocked traffic and an unknown state stand out.
    let is_strong =
        banner.look == Look::Blocked || matches!(banner.tone, Tone::Held | Tone::Unknown);
    let mut lines = banner.lines.iter().cloned();
    let first = lines.next();
    let mut rest: Vec<String> = lines.collect();
    // A list that the daemon did not give can still hold proxies.
    if banner.main == Action::AddProxies
        && let Some(inventory) = s.inventory()
    {
        rest.push(if inventory.sources.is_empty() {
            "Add a proxy to pick a country.".to_owned()
        } else {
            "Your proxies have no country yet. Set one to connect.".to_owned()
        });
    }
    view.children(first.map(|first| {
        let color = if is_strong { t.text } else { t.text_secondary };
        paragraph(first, t.label, color)
            .key("status-0")
            .mt(t.space.s1)
    }))
    .children((!rest.is_empty()).then(|| {
        paragraph(rest.join(" "), t.label, t.text_secondary)
            .key("status-1")
            .mt(t.space.s1)
    }))
}

fn sign_in_link(s: &State, banner: &Banner) -> Option<El> {
    let action = Action::SignIn;
    banner.sign_in.then(|| {
        text_button("sign-in", action.label(), &WIFI, !s.is_waiting())
            .on_press(move |s: &mut State, tx: &mut Tx| s.act(action, tx))
    })
}

/// The way out of a disputed country, when the proxy goes to a provider that Ekorre knows.
fn account_link(s: &State, banner: &Banner) -> Option<El> {
    banner.dispute.as_ref()?;
    let picked = banner.country?;
    let source = s.source(banner.connection.as_ref()?.source)?;
    s.provider_of(source)?;
    let id = source.id;
    // The page for a new account has the same key for its row, so "Back" returns the focus here.
    Some(
        text_button(
            "open-account",
            "Add account to choose countries",
            &ACCOUNT,
            true,
        )
        .on_press(move |s: &mut State, tx: &mut Tx| s.account_from_source(id, picked, tx)),
    )
}

/// A small button among the sentences of the panel.
fn text_button(key: &'static str, label: &'static str, image: &'static Icon, enabled: bool) -> El {
    let t = theme();
    let color = if enabled {
        t.accent_text
    } else {
        t.text_disabled
    };
    row()
        .key(key)
        .role("button")
        .label(label)
        .disabled(!enabled)
        .min_h(32.0)
        .mt(t.space.s1)
        .gap(t.space.s2)
        .items_center()
        .self_start()
        .radius(6.0)
        .child(icon(image, 18.0).color(color).a11y_hidden())
        .child(text(label).font(t.label).color(color).a11y_hidden())
}

/// It is outside the part that scrolls, which would cut off its focus ring.
fn chevron(s: &State) -> El {
    let t = theme();
    el().key("details")
        .role("button")
        .label("Connection details")
        .expanded(s.details_open)
        .pin(None, Some(5.0), Some(5.0), None)
        .size(t.size.control, t.size.control)
        .center()
        .radius(t.radius.control)
        .hover_fill(t.surface_hover)
        .focus_ring(t.focus_width, -t.focus_width, t.focus)
        .on_press(|s: &mut State| s.details_open = !s.details_open)
        .child(
            icon(&CHEVRON_UP, t.size.icon)
                .icon_rotation(if s.details_open { PI } else { 0.0 })
                .color(t.text)
                .a11y_hidden(),
        )
}

fn source(online: &Snapshot, id: SourceId) -> Option<&SourceView> {
    let inventory = online.inventory.as_ref().ok()?;
    inventory.sources.iter().find(|source| source.id == id)
}

/// What the panel leaves out while it is closed. Nothing here is needed to be safe.
fn details(s: &State, online: &Snapshot, banner: &Banner, connection: &Connection) -> El {
    let t = theme();
    let mut view = col()
        .key("details-content")
        .w_full()
        .gap(t.space.s3)
        .pt(t.space.s3)
        .child(el().w_full().h(t.border).fill(t.separator).a11y_hidden());
    // The strip below the header has room for one.
    let is_strip_taken = s.notice.is_some() || online.inventory.is_err() || s.has_update();
    let others = warnings(online, banner)
        .into_iter()
        .skip(usize::from(!is_strip_taken));
    view = view.children(others.enumerate().map(|(index, warning)| {
        paragraph(warning, t.label, t.warning_text).key(format!("warning-{index}"))
    }));

    let mut facts = col().w_full().gap(t.space.s1);
    let source = source(online, connection.source);
    if let Some(source) = source {
        facts = facts.child(fact("proxy", "Proxy", &source.label));
    }
    let exit = connection.exit.as_ref().map_or_else(
        || "Not checked yet".to_owned(),
        |exit| format!("{}, {}", exit.ip, exit_country(exit)),
    );
    view = view.child(facts.child(fact("exit", "Exit", &exit)));

    if let Some(source) = source {
        view = view.child(match &source.last_probe {
            Some(report) => carries(report),
            None => {
                let id = source.id;
                let country = banner.country;
                let is_checking = s.is_busy(&Task::Probe(id));
                let label = if is_checking {
                    "Checking"
                } else {
                    "Check proxy"
                };
                button("check-active", label, Kind::Secondary, !is_checking)
                    .children(checking(is_checking))
                    .on_press(move |s: &mut State| s.probe(id, country))
            }
        });
    }
    view.children(usage(s, online))
}

fn fact(key: &'static str, label: &str, value: &str) -> El {
    let t = theme();
    row()
        .key(key)
        .w_full()
        .gap(t.space.s3)
        .items_start()
        .child(
            text(label.to_owned())
                .font(t.label)
                .color(t.text_secondary)
                .w(64.0),
        )
        .child(
            text(value.to_owned())
                .font(t.mono)
                .color(t.text)
                .wrap_anywhere()
                .grow(1.0)
                .shrink()
                .selectable(true),
        )
}

fn usage(s: &State, online: &Snapshot) -> Option<El> {
    let t = theme();
    let usage = online.usage.as_ref()?;
    let (month, part) = month_usage(usage);
    let mut view = col().key("usage").w_full().gap(6.0).child(
        row()
            .w_full()
            .gap(t.space.s3)
            .items_center()
            .child(
                text("Data this month")
                    .font(t.label)
                    .color(t.text_secondary),
            )
            .child(
                // It changes while the user looks at it, and in this font its width does not.
                text(month.clone())
                    .key("usage-month")
                    .font(t.mono)
                    .color(t.text)
                    .align(rune::Align::End)
                    .grow(1.0),
            ),
    );
    if let Some(part) = part {
        let color = if usage.cap_reached() {
            t.danger_indicator
        } else if part >= CAP_WARNING {
            t.warning_indicator
        } else {
            t.success_indicator
        };
        let mut track = row()
            .key("usage-bar")
            .role("progressbar")
            .label("Data cap used")
            .a11y_value(format!("{:.0} percent, {month}", part * 100.0))
            .w_full()
            .h(4.0)
            .radius(2.0)
            .fill(t.raised_hover);
        // Grow factors split the track without knowing its width.
        if part > 0.0 {
            track = track.child(el().h(4.0).radius(2.0).grow(part).fill(color));
        }
        view = view.child(track.child(el().grow(1.0 - part)));
    }
    let session = ekorre_core::format_bytes(usage.session.billing_estimate());
    let price = s.price.map_or_else(String::new, |price| {
        format!(
            " Estimated monthly cost: {}.",
            cost(usage.month.billing_estimate(), price)
        )
    });
    Some(view.child(hint(format!(
        "{session} this session. Estimates only. Your provider's meter decides billing.{price}"
    ))))
}

/// From top to bottom: the way to another country, then the main button and "Disconnect".
///
/// The rows have the same keys in every state, so the focus stays on the main button while its word
/// changes from "Connect" to "Cancel" to "Disconnect".
fn buttons(s: &State, banner: &Banner) -> Vec<El> {
    let t = theme();
    let is_waiting = s.is_waiting();
    let line = |key: &'static str| row().key(key).w_full();
    let mut rows = Vec::new();
    rows.extend(banner.switch_row.map(|row| match row {
        SwitchRow::Switch => line("switch-row").child(switch_country()),
        SwitchRow::SwitchOrReconnect(country) => {
            let round = t.radius.control;
            let reconnect = button_frame("reconnect", "Reconnect", Kind::Secondary, !is_waiting)
                .w(44.0)
                .help("Reconnect")
                .on_press(move |s: &mut State, tx: &mut Tx| s.connect(country, tx))
                .child(
                    turning(icon(&REFRESH, t.size.icon), is_waiting)
                        .color(if is_waiting { t.text_disabled } else { t.text })
                        .a11y_hidden(),
                );
            let options = s
                .online()
                .and_then(|online| online.status.session)
                .map(|_| {
                    let settings =
                        button_frame("ip-options", "IP options", Kind::Secondary, !is_waiting)
                            .w(44.0)
                            .help("IP options")
                            .on_press(|s: &mut State, tx: &mut Tx| {
                                s.ip_menu = true;
                                tx.focus("open-session", tx.by_keys());
                            })
                            .child(
                                icon(&SLIDERS, t.size.icon)
                                    .color(if is_waiting { t.text_disabled } else { t.text })
                                    .a11y_hidden(),
                            );
                    segment(settings, [0.0; 4], [1.0, 0.0, 1.0, 0.0])
                });
            line("switch-row")
                .gap(t.border)
                .child(segment(
                    switch_country(),
                    [round, 0.0, 0.0, round],
                    [1.0, 0.0, 1.0, 1.0],
                ))
                .children(options)
                .child(segment(
                    reconnect,
                    [0.0, round, round, 0.0],
                    [1.0, 1.0, 1.0, 0.0],
                ))
        }
    }));

    let press = |key: &str, action: Action| {
        let kind = match action {
            Action::Connect(_) | Action::Retry(_) | Action::Reconnect(_) | Action::FindService => {
                Kind::Connect
            }
            Action::Disconnect | Action::Cancel => Kind::Danger,
            Action::AddProxies | Action::SetUp | Action::Repair | Action::Allow => Kind::Primary,
            _ => Kind::Secondary,
        };
        let is_enabled = banner.main_enabled && !is_waiting;
        let has_proxies = s.inventory().is_some_and(|known| !known.sources.is_empty());
        let label = match action {
            // They have no country, or the button would say "Connect".
            Action::AddProxies if has_proxies => "Set country",
            action => action.label(),
        };
        button(key, label, kind, is_enabled)
            .on_press(move |s: &mut State, tx: &mut Tx| s.act(action, tx))
    };
    let main = press("main-action", banner.main).grow(1.0);
    let disconnect = press("disconnect", Action::Disconnect);
    let main_row = line("main-row").gap(t.space.s2);
    match banner.disconnect {
        None => rows.push(main_row.child(main)),
        Some(Second::Below) => {
            rows.push(main_row.child(main));
            rows.push(disconnect.w_full());
        }
        // "Change data cap" is long, so there it gets the room that "Disconnect" leaves.
        Some(Second::Beside) if banner.main == Action::RaiseCap => rows.push(
            main_row
                .child(main.px(t.space.s2))
                .child(disconnect.px(t.space.s2)),
        ),
        Some(Second::Beside) => rows.push(main_row.child(main).child(disconnect.grow(1.0))),
    }
    rows
}

/// Adjacent controls share the gap as their border. Keep focus rings inside each segment.
/// Border order is top, right, bottom, left.
fn segment(button: El, corners: [f32; 4], edges: [f32; 4]) -> El {
    let t = theme();
    button
        .corners(corners)
        .border_sides(edges.map(|edge| edge * t.border), t.highlight)
        .focus_ring(t.focus_width, -t.focus_width, t.focus)
}

fn switch_country() -> El {
    let t = theme();
    // Leave room for the label at 320 px with both actions beside it.
    let arrow_room = 30.0;
    let action = Action::ChooseCountry;
    button_frame("open-countries", action.label(), Kind::Secondary, true)
        .grow(1.0)
        .pl(arrow_room)
        .on_press(move |s: &mut State, tx: &mut Tx| s.act(action, tx))
        // Balance the trailing chevron without moving it or changing the hit area.
        .child(
            button_text(action.label(), Kind::Secondary, true)
                .grow(1.0)
                .offset(-5.0, 0.0),
        )
        .child(
            el().size(arrow_room, t.size.control)
                .center()
                .child(arrow().color(t.text_secondary)),
        )
}

pub fn ip_menu(s: &State) -> Option<El> {
    let t = theme();
    let status = &s.online()?.status;
    let options = status.session?;
    let ekorre_core::TunnelState::Connected {
        country, source, ..
    } = status.state
    else {
        return None;
    };
    use ekorre_core::SessionMode;
    let sticky = options.mode == SessionMode::Sticky;
    let label = match options.minutes {
        Some(n) if n % 60 == 0 => format!("Sticky · {} h", n / 60),
        Some(n) => format!("Sticky · {n} min"),
        None if sticky => "Sticky IP".to_owned(),
        None => "Rotate IP".to_owned(),
    };
    let dismiss = |s: &mut State, tx: &mut Tx| {
        s.ip_menu = false;
        tx.focus("ip-options", tx.by_keys());
    };
    let heading = row()
        .w_full()
        .items_center()
        .child(el().w(t.size.control))
        .child(
            text("IP options")
                .font(t.heading)
                .color(t.text)
                .grow(1.)
                .align(rune::Align::Center),
        )
        .child(icon_button("close-ip", "Close IP options", &crate::theme::CLOSE).on_press(dismiss));
    Some(
        col()
            .key("ip-sheet")
            .role("dialog")
            .label("IP options")
            .pin(Some(0.), None, Some(0.), Some(0.))
            .fill(t.page)
            .corners([t.radius.surface, t.radius.surface, 0., 0.])
            .padding(t.space.s4)
            .gap(t.space.s2)
            .modal_tx(true, dismiss)
            .transition(Transition::asymmetric(
                Transition::offset(0., 12.).combined(Transition::opacity()),
                Transition::none(),
            ))
            .transition_motion(t.motion.page, Anim::INSTANT)
            .enter_in_instant()
            .child(heading)
            .child(
                button_frame(
                    "open-session",
                    &format!("IP mode, {label}"),
                    Kind::Secondary,
                    true,
                )
                .w_full()
                .px(t.space.s3)
                .gap(t.space.s2)
                .child(button_text("IP mode", Kind::Secondary, true))
                .child(el().grow(1.))
                .child(
                    text(label)
                        .font(t.label)
                        .color(t.text_secondary)
                        .a11y_hidden(),
                )
                .child(arrow())
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.sticky = sticky;
                    s.session_minutes =
                        rune::TextEdit::new(options.minutes.unwrap_or(10).to_string());
                    s.open(Page::Session(source, country), tx);
                }),
            )
            .child(
                button_frame("new-ip", "New IP", Kind::Secondary, true)
                    .w_full()
                    .gap(t.space.s2)
                    .child(icon(&REFRESH, 18.).color(t.text).a11y_hidden())
                    .child(button_text("New IP", Kind::Secondary, true))
                    .on_press(move |s: &mut State| s.change_session(options.mode, options.minutes)),
            )
            .child(hint(format!(
                "Request another IP in {}. Your provider may return the same address.",
                country.name()
            ))),
    )
}

pub fn session(s: &State, id: SourceId, country: CountryCode) -> El {
    use super::{FieldSpec, body, field, section, segments, with_footer};
    use ekorre_core::{SessionMode, TunnelState};
    let options = s.online().and_then(|online| match online.status.state {
        TunnelState::Connected {
            source,
            country: place,
            ..
        } if (source, place) == (id, country) => online.status.session,
        _ => None,
    });
    let Some(options) = options else {
        return body([hint(
            "The connection changed. Go back to choose an IP mode.",
        )]);
    };
    let mut parts = vec![
        segments(
            "ip-mode",
            "Exit IP mode",
            &["Rotate IP", "Sticky IP"],
            Some(usize::from(s.sticky)),
            |s, i| s.sticky = i == 1,
        ),
        hint(if s.sticky {
            "Keep the same session until you disconnect or switch countries. The provider may change your IP sooner."
        } else {
            "Let the provider rotate your IP between connections."
        }),
    ];
    let mut minutes = None;
    let mut valid = true;
    if let (true, Some([min, max])) = (s.sticky, options.limits) {
        const TIMES: [u16; 4] = [10, 30, 60, 1440];
        minutes = s
            .session_minutes
            .text
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|n| (min..=max).contains(n));
        valid = minutes.is_some();
        parts.push(section("Session duration"));
        parts.push(segments(
            "duration",
            "Session duration",
            &["10m", "30m", "1h", "24h"],
            TIMES.iter().position(|&n| Some(n) == minutes),
            |s, i| s.session_minutes = rune::TextEdit::new(TIMES[i].to_string()),
        ));
        let error = format!("Enter {min} to {max} minutes.");
        parts.push(field(
            FieldSpec {
                key: "custom-duration",
                label: "Custom duration (minutes)",
                placeholder: "Minutes",
                error: (!valid).then_some(error.as_str()),
            },
            &s.session_minutes,
            |s| &mut s.session_minutes,
        ));
    }
    parts.push(hint(
        "Applying starts a new session in the same country. A different IP is not guaranteed.",
    ));
    let mode = if s.sticky {
        SessionMode::Sticky
    } else {
        SessionMode::Rotating
    };
    with_footer(
        body(parts),
        col().child(
            button(
                "apply-session",
                "Apply and reconnect",
                Kind::Primary,
                valid && !s.is_waiting(),
            )
            .on_press(move |s: &mut State| s.change_session(mode, minutes)),
        ),
    )
}
