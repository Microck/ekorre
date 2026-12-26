use super::{Kind, arrow, body, button, hint, home, paragraph, squirrel::circle};
use crate::{
    launch::{Browser, Target},
    model::{Page, Pick, State},
    service::Task,
    theme::{CHEVRON_DOWN, PLUS, theme},
};
use ekorre_core::TunnelState;
use rune::{El, FileDialogOptions, ScrollSpec, Tx, col, el, icon, row, text};

fn unavailable(s: &State) -> Option<String> {
    let Some(online) = s.online() else {
        return Some("The Ekorre service is not running. Go back and try again.".to_owned());
    };
    match &online.status.state {
        TunnelState::Disconnected {
            blocking: false,
            resume: None,
        } => {}
        TunnelState::Disconnected {
            blocking: true,
            resume: None,
        } => {
            return Some(
                "Turn off \"Block when disconnected\" in Settings to open a separate window."
                    .to_owned(),
            );
        }
        TunnelState::Error { .. } => {
            return Some(
                "Resolve the service error on the main screen to open a separate window."
                    .to_owned(),
            );
        }
        _ if online.settings.as_ref().is_some_and(|settings| {
            settings.block_when_disconnected && settings.can_block_while_idle()
        }) =>
        {
            return Some(
                "Disconnect and turn off \"Block when disconnected\" to open a separate window."
                    .to_owned(),
            );
        }
        _ => return Some("Disconnect to open a separate window.".to_owned()),
    }
    let inventory = match &online.inventory {
        Ok(inventory) => inventory,
        Err(reason) => return Some(super::countries::unread(reason)),
    };
    (!inventory
        .countries
        .iter()
        .any(|entry| entry.country.is_some()))
    .then(|| "Add a proxy with a country to open a separate window.".to_owned())
}

pub fn shortcut(s: &State, page: Page, key: &'static str) -> Option<El> {
    let count = s.launches.len();
    let t = theme();
    (count > 0).then(|| {
        row()
            .key(key)
            .role("button")
            .label(format!("Separate windows, {count} open"))
            .min_h(t.size.control)
            .center()
            .px(10.0)
            .gap(6.0)
            .radius(t.radius.control)
            .fill(t.sunken)
            .hover_fill(t.raised_hover)
            .child(circle(7.0, t.success_indicator).a11y_hidden())
            .child(
                text(if count == 1 {
                    "1 window".to_owned()
                } else {
                    format!("{count} windows")
                })
                .font(t.label)
                .color(t.text)
                .a11y_hidden(),
            )
            .child(arrow())
            .on_press(move |s: &mut State, tx: &mut Tx| s.open(page, tx))
    })
}

fn tile(key: &str, name: &str, short: &str, image: El, selected: bool) -> El {
    let t = theme();
    col()
        .key(key.to_owned())
        .role("button")
        .label(name.to_owned())
        .help(name.to_owned())
        .grow(1.0)
        .w(0.0)
        .min_h(62.0)
        .center()
        .gap(4.0)
        .radius(t.radius.control)
        .fill(if selected {
            t.raised
        } else {
            t.panel.alpha(0.0)
        })
        .hover_fill(t.raised_hover)
        .child(image.a11y_hidden())
        .child(
            text(short.to_owned())
                .font(t.caption)
                .color(t.text)
                .truncate()
                .help_when_truncated(name.to_owned())
                .a11y_hidden(),
        )
}

fn browser_tile(s: &State, b: Browser) -> El {
    let (key, short) = match b {
        Browser::Firefox => ("firefox", "Firefox"),
        Browser::Chrome => ("chrome", "Chrome"),
        Browser::Chromium => ("chromium", "Chromium"),
        Browser::Edge => ("edge", "Edge"),
    };
    let selected = s.window_browser == Some(b);
    let image = el()
        .size(24.0, 24.0)
        .pixels(s.browser_icons[b as usize].pixels());
    tile(key, b.name(), short, image, selected)
        .role("radio")
        .checked(selected)
        .disabled(s.is_busy(&Task::Launch))
        .on_press(move |s: &mut State, _: &mut Tx| s.window_browser = Some(b))
}

pub fn view(s: &State) -> El {
    let t = theme();
    if let Some(reason) = unavailable(s) {
        return body(
            shortcut(s, Page::Routes, "open-routes")
                .into_iter()
                .chain([hint(reason)]),
        );
    }
    let country = s.window_country();
    let label = country.map_or("Choose a country", |c| c.name());
    let busy = s.is_busy(&Task::Launch);
    let ready = !busy && !s.is_waiting();
    let pick = row()
        .key("open-pick")
        .disabled(busy)
        .role("button")
        .label(country.map_or_else(
            || "Choose a country".to_owned(),
            |c| format!("Country: {}", c.name()),
        ))
        .w_full()
        .min_h(t.size.control)
        .items_center()
        .gap(t.space.s2)
        .radius(t.radius.control)
        .hover_fill(t.raised_hover)
        .child(
            paragraph(label, t.title, t.text)
                .shrink()
                .grow(1.0)
                .a11y_hidden(),
        )
        .child(
            icon(&CHEVRON_DOWN, 18.0)
                .color(t.text_secondary)
                .a11y_hidden(),
        )
        .on_press(|s: &mut State, tx: &mut Tx| s.open(Page::Pick(Pick::Scope), tx));
    let mut choices = col().w_full().gap(t.space.s2).child(pick);
    let other = |s: &mut State, tx: &mut Tx| s.open(Page::OtherApp, tx);
    if let Some(browser) = s.window_browser {
        let mut tiles = row()
            .w_full()
            .gap(2.0)
            .children(s.browsers.iter().map(|&b| browser_tile(s, b)));
        if s.browsers.len() < Browser::ALL.len() {
            tiles = tiles.child(
                tile(
                    "other-app",
                    "Other app",
                    "Other app",
                    icon(&PLUS, 24.0).color(t.text),
                    false,
                )
                .disabled(busy)
                .on_press(other),
            );
        }
        let open = if busy {
            "Opening".to_owned()
        } else {
            format!("Open {}", browser.name())
        };
        choices = choices.child(tiles).child(
            button(
                "launch-browser",
                &open,
                Kind::Primary,
                ready && country.is_some(),
            )
            .on_press(move |s: &mut State, _: &mut Tx| {
                if let Some(place) = s.window_country() {
                    s.start(Task::Launch, |service| {
                        service.launch(place, Target::Browser(browser))
                    });
                }
            }),
        );
        if s.browsers.len() == Browser::ALL.len() {
            choices = choices
                .child(button("other-app", "Other app", Kind::Secondary, !busy).on_press(other));
        }
        choices = choices.child(hint(
            "Opens a temporary, signed-out profile. No kill switch. Other apps and users on this \
             device can use its proxy port. Quitting Ekorre ends the route.",
        ));
    } else {
        let missing = "No supported browser found. Install Chrome, Chromium, Edge, or Firefox and \
                       restart Ekorre.";
        choices = choices
            .child(hint(missing))
            .child(button("other-app", "Other app", Kind::Primary, !busy).on_press(other));
    }
    let card = col()
        .key("window-panel")
        .w_full()
        .max_w(480.0)
        .min_h(0.0)
        .shrink()
        .padding(t.space.s4)
        .radius(t.radius.panel)
        .fill(t.panel)
        .border(t.border, t.highlight)
        .box_shadow(t.panel_shadow)
        .child(choices.min_h(0.0).shrink().scroll(ScrollSpec::default()));
    let pin = country
        .filter(|c| s.maps.shown().is_some_and(|(shown, _)| shown == Some(*c)))
        .map(|_| {
            el().key("window-pin")
                .absolute_frac(0.5, 0.5)
                .offset(-10.0, -10.0)
                .size(20.0, 20.0)
                .a11y_hidden()
                .child(
                    circle(20.0, t.sunken)
                        .child(circle(16.0, t.text).child(circle(10.0, t.primary.bg))),
                )
        });
    // Keep the map centred in the space left by the panel, even when the title wraps.
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .clip_corners([0.0; 4])
        .fill(t.ocean)
        .child(
            home::landscape(s, 0.5, 0.0)
                .min_h(t.size.control + 2.0 * t.space.s3)
                .children(pin)
                .children(
                    shortcut(s, Page::Routes, "open-routes")
                        .map(|control| control.absolute(t.space.s3, t.space.s3)),
                ),
        )
        .child(
            col()
                .w_full()
                .min_h(0.0)
                .shrink()
                .px(t.space.s3)
                .pb(t.space.s3)
                .items_center()
                .child(card),
        )
}

pub fn routes(s: &State) -> El {
    const PAGE: usize = 12;
    let t = theme();
    let total = s.launches.len();
    if total == 0 {
        return body([hint("No separate windows are open.")]);
    }
    let start = s.route_offset.min((total - 1) / PAGE * PAGE);
    let end = (start + PAGE).min(total);
    let mut parts = vec![hint(
        "Close an app to end its route. Quitting Ekorre ends all open routes.",
    )];
    if total > PAGE {
        parts.push(
            row()
                .gap(t.space.s2)
                .items_center()
                .child(
                    button("previous-routes", "Previous", Kind::Secondary, start > 0).on_press(
                        move |s: &mut State, _: &mut Tx| {
                            s.route_offset = start.saturating_sub(PAGE)
                        },
                    ),
                )
                .child(
                    text(format!("{}-{end} of {total}", start + 1))
                        .font(t.caption)
                        .grow(1.0),
                )
                .child(
                    button("next-routes", "Next", Kind::Secondary, end < total)
                        .on_press(move |s: &mut State, _: &mut Tx| s.route_offset = end),
                ),
        );
    }
    for (_, country, name) in s.launches.iter().rev().skip(start).take(PAGE) {
        parts.push(
            col()
                .w_full()
                .py(t.space.s2)
                .child(paragraph(name, t.strong, t.text))
                .child(hint(country.name())),
        );
    }
    body(parts)
}

pub fn other_app(s: &State) -> El {
    if s.picking_window.is_some() {
        return body([
            hint("Click a window to identify its app. Press Esc to cancel, or wait 15 seconds."),
            button("cancel-pick", "Cancel", Kind::Secondary, true)
                .on_press(|s: &mut State, _: &mut Tx| s.picking_window = None),
        ]);
    }
    let country = s.window_country();
    let busy = s.is_busy(&Task::Launch);
    if let Some(reason) = unavailable(s) {
        return body([hint(reason)]);
    }
    let ready = country.is_some() && !busy && !s.is_waiting();
    let mut parts = vec![hint(
        "Only open apps you trust. An app may ignore the proxy or reuse a window that's already \
         open. No kill switch.",
    )];
    let country_label = country.map_or_else(
        || "Choose a country".to_owned(),
        |c| format!("Country: {}", c.name()),
    );
    parts.push(
        button("open-pick", &country_label, Kind::Secondary, !busy)
            .on_press(|s: &mut State, tx: &mut Tx| s.open(Page::Pick(Pick::Scope), tx)),
    );
    if s.can_pick_window {
        parts.push(
            button(
                "point-window",
                "Point at an open window",
                Kind::Secondary,
                !busy && !s.is_busy(&Task::PickWindow),
            )
            .on_press(|s: &mut State, _: &mut Tx| {
                let owner = std::sync::Arc::new(());
                s.executable = None;
                s.start(Task::PickWindow, |service| {
                    service.pick_window(std::sync::Arc::downgrade(&owner))
                });
                s.picking_window = Some(owner);
            }),
        );
    }
    parts.push(
        button("choose-app", "Choose app file", Kind::Secondary, !busy).on_press(
            |_: &mut State, tx: &mut Tx| {
                tx.open_file(
                    FileDialogOptions {
                        title: "Choose an app file".to_owned(),
                        add_to_recent: false,
                        ..Default::default()
                    },
                    |s: &mut State, answer, tx| match answer {
                        Ok(Some(path)) => s.select_program(path, tx),
                        Ok(None) => {}
                        Err(error) => s.fail(super::settings::no_dialog(&error.0), tx),
                    },
                );
            },
        ),
    );
    if let Some(path) = &s.executable {
        parts.push(hint(path.display().to_string()));
        parts.push(
            button(
                "launch-app",
                if busy { "Opening" } else { "Open this app" },
                Kind::Primary,
                ready,
            )
            .on_press(move |s: &mut State, _: &mut Tx| {
                if let (Some(place), Some(path)) = (country, s.executable.clone()) {
                    s.start(Task::Launch, |service| {
                        service.launch(place, Target::App(path))
                    });
                }
            }),
        );
    }
    body(parts)
}
