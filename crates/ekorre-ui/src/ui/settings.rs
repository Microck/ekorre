//! Settings, and what the user should know about this program. The switches are on one page, and
//! each form has a page of its own.

use ekorre_core::{Mode, Settings, TunnelState};
use rune::{El, FileDialogOptions, SurfaceFit, Tx, col, el, row};

use super::{
    FieldSpec, Kind, block, body, button, field, group, hint, link_row, paragraph, question, radio,
    remark, remove_button, section, segments, sunken, switch, web_link,
};
use crate::{
    model::{Confirm, Field, LOGO_SIZE, Page, Pick, State, Unit},
    service::{BrowserCommand, Task},
    setup::{Change, Setup},
    status::month_usage,
    theme::theme,
};

const EXPORT_NAME: &str = "ekorre-config.json";

pub fn view(s: &State) -> El {
    let settings = s.online().and_then(|online| online.settings.as_ref());
    let mut children = Vec::new();
    match settings {
        Some(settings) => {
            children.push(
                link_row("open-scope", "Separate windows", "")
                    .on_press(|s: &mut State, tx: &mut Tx| s.open(Page::Scope, tx)),
            );
            children.extend(routing(s, settings));
            children.extend(connection(s, settings));
            children.extend(network(s, settings));
        }
        None => children.push(no_settings(s)),
    }
    children.push(pages(s, settings.is_some()));
    body(children)
}

fn no_settings(s: &State) -> El {
    remark(if s.online().is_some() {
        "The Ekorre service cannot read its configuration, so there is nothing to change here. The \
         main view says what is wrong."
    } else {
        "The Ekorre service is not running, so its settings are not available. Go back and try \
         again."
    })
}

/// The rows that open the other pages. Without the service, only those that do not need it.
fn pages(s: &State, has_settings: bool) -> El {
    let open = |key: &str, label: &str, value: &str, page: Page| {
        link_row(key, label, value).on_press(move |s: &mut State, tx: &mut Tx| s.open(page, tx))
    };
    let mut rows = Vec::new();
    if has_settings {
        let usage = s.online().and_then(|online| online.usage.as_ref());
        let used = usage.map_or_else(String::new, |usage| month_usage(usage).0);
        rows.push(open("open-data", "Data", &used, Page::Data));
        rows.push(open("open-exit-check", "Exit check", "", Page::ExitCheck));
    }
    rows.push(open("open-browser", "Browser extension", "", Page::Browser));
    if s.online().is_some() {
        rows.push(open(
            "open-configuration",
            "Configuration file",
            "",
            Page::Configuration,
        ));
    }
    if has_service(s) {
        let version = s.online().map(|online| online.daemon_version.as_str());
        rows.push(open(
            "open-service",
            "Background service",
            version.unwrap_or("Stopped"),
            Page::Service,
        ));
    }
    let newer = s
        .newer_release()
        .map(|version| format!("{version} available"));
    let version = newer.as_deref().unwrap_or(env!("CARGO_PKG_VERSION"));
    rows.push(open("open-about", "About", version, Page::About));
    group("pages", rows).mt(theme().space.s3)
}

fn routing(s: &State, settings: &Settings) -> Vec<El> {
    let is_connected = s.online().is_some_and(|online| {
        matches!(
            online.status.state,
            TunnelState::Connected { .. } | TunnelState::Connecting { .. }
        )
    });
    let mode = |key: &str, mode: Mode, label: &str, about: &str| {
        radio(key, label, about, settings.mode == mode).on_press(
            move |s: &mut State, tx: &mut Tx| {
                tx.instant();
                s.change_settings(|settings| settings.mode = mode);
            },
        )
    };
    let modes = group(
        "mode",
        [
            mode(
                "mode-tunnel",
                Mode::Tunnel,
                "Whole device",
                "Routes device traffic through your proxy and blocks internet traffic if it drops.",
            ),
            mode(
                "mode-proxy",
                Mode::SystemProxy,
                "System proxy only",
                "Apps that ignore the system proxy connect directly, with no kill switch.",
            ),
        ],
    )
    .role("radiogroup")
    .label("Routing")
    .focus_group();
    let mut parts = vec![section("Routing").pt(0.0), modes];
    if is_connected {
        parts.push(hint("Changing routing reconnects."));
    }
    parts
}

fn connection(s: &State, settings: &Settings) -> Vec<El> {
    let is_free = !s.is_busy(&Task::SaveSettings);
    let country = settings.auto_connect;
    // The switch starts with the country that "Connect" would use, so there must be one.
    let can_start = country.or(s.target()).is_some();
    let about_start = if !can_start && s.inventory().is_none() {
        "Ekorre could not read your proxies."
    } else if !can_start {
        "Add a proxy first."
    } else if settings.can_block_while_idle() && !cfg!(target_os = "macos") {
        "Connects automatically at startup. Internet traffic is blocked until connected."
    } else {
        "Connects automatically at startup. Apps connect directly until connected."
    };
    let start = switch(
        "auto-connect",
        "Connect at startup",
        &[about_start],
        country.is_some(),
        can_start && is_free,
    )
    .on_press(|s: &mut State, tx: &mut Tx| {
        tx.instant();
        let target = s.target();
        s.change_settings(|settings| {
            settings.auto_connect = match settings.auto_connect {
                Some(_) => None,
                None => target,
            };
        });
    });
    let start_country = country.map(|country| {
        link_row("open-pick", "Startup country", country.name())
            .on_press(|s: &mut State, tx: &mut Tx| s.open(Page::Pick(Pick::AutoConnect), tx))
    });
    let failover = switch(
        "failover",
        "Fail over within country",
        &[
            "Switches to another proxy in the same country if the active one fails. Does not \
             apply to sticky IP accounts.",
        ],
        settings.failover,
        is_free,
    )
    .on_press(|s: &mut State, tx: &mut Tx| {
        tx.instant();
        s.change_settings(|settings| settings.failover = !settings.failover);
    });
    vec![
        section("Connection"),
        group(
            "connection",
            [Some(start), start_country, Some(failover)]
                .into_iter()
                .flatten(),
        ),
    ]
}

fn network(s: &State, settings: &Settings) -> Vec<El> {
    let is_free = !s.is_busy(&Task::SaveSettings);
    let can_block = settings.can_block_while_idle();
    let about_block = if can_block {
        "Blocks internet traffic until you connect. The kill switch while connected is always on."
    } else {
        "Requires whole-device mode. System proxy mode cannot block traffic."
    };
    let block = switch(
        "block-idle",
        "Block when disconnected",
        &[about_block],
        settings.block_when_disconnected && can_block,
        can_block && is_free,
    )
    .on_press(|s: &mut State, tx: &mut Tx| {
        tx.instant();
        s.change_settings(|settings| {
            settings.block_when_disconnected = !settings.block_when_disconnected;
        });
    });
    let lan = switch(
        "allow-lan",
        "Allow local network",
        &[
            "Reach printers and shared folders directly. Use IP addresses for local devices \
             because DNS still routes through the proxy.",
            "10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 169.254.0.0/16, 224.0.0.0/4, \
             255.255.255.255/32, fc00::/7, fe80::/10, ff02::/16",
        ],
        settings.allow_lan,
        is_free,
    )
    .on_press(|s: &mut State, tx: &mut Tx| {
        tx.instant();
        s.change_settings(|settings| settings.allow_lan = !settings.allow_lan);
    });
    vec![section("Network"), group("network", [block, lan])]
}

/// The message for `field`, when it is the one that failed.
fn error(s: &State, field: Field) -> Option<&str> {
    match &s.settings.error {
        Some((failed, message)) if *failed == field => Some(message),
        _ => None,
    }
}

fn has_settings(s: &State) -> bool {
    s.online().is_some_and(|online| online.settings.is_some())
}

pub fn data(s: &State) -> El {
    // The service can go away while a page is open.
    let Some(settings) = s.online().and_then(|online| online.settings.as_ref()) else {
        return body([no_settings(s)]);
    };
    let cap_hint = match settings.mode {
        Mode::Tunnel => {
            "Blocks internet traffic once local byte counts reach this cap. Because counts are \
             estimates, set the cap slightly below your plan limit."
        }
        Mode::SystemProxy => {
            "Stops proxy traffic once local byte counts reach this cap. Apps that ignore the \
             system proxy still connect directly. Because counts are estimates, set the cap \
             slightly below your plan limit."
        }
    };
    let t = theme();
    let form = &s.settings;
    let cap = block("data")
        .gap(t.space.s3)
        .child(
            field(
                FieldSpec {
                    key: "cap",
                    label: "Monthly cap",
                    placeholder: "No cap",
                    error: error(s, Field::Cap),
                },
                &form.cap,
                |s| &mut s.settings.cap,
            )
            .on_submit(|s: &mut State, _| s.save_cap()),
        )
        .child(segments(
            "cap-unit",
            "Unit of the monthly cap",
            &["MB", "GB"],
            Some(usize::from(form.unit == Unit::Gb)),
            |s, index| s.settings.unit = [Unit::Mb, Unit::Gb][index],
        ))
        .child(hint(cap_hint))
        .child(
            button(
                "save-cap",
                "Save cap",
                Kind::Secondary,
                !s.is_busy(&Task::SaveSettings),
            )
            .on_press(|s: &mut State, tx: &mut Tx| {
                tx.instant();
                s.save_cap();
            }),
        );
    let price = block("price-block")
        .gap(t.space.s3)
        .pt(t.space.s4)
        .child(field(
            FieldSpec {
                key: "price",
                label: "Price per GB (optional)",
                placeholder: "3.00",
                error: error(s, Field::Price),
            },
            &form.price,
            |s| &mut s.settings.price,
        ))
        .child(hint("Estimates monthly spend in your provider's currency."))
        .child(
            button("save-price", "Save price", Kind::Secondary, true).on_press(
                |s: &mut State, tx: &mut Tx| {
                    tx.instant();
                    s.save_price(tx);
                },
            ),
        );
    body([cap, price])
}

pub fn exit_check(s: &State) -> El {
    if !has_settings(s) {
        return body([no_settings(s)]);
    }
    let t = theme();
    body([block("exit-check")
        .gap(t.space.s3)
        .child(field(
            FieldSpec {
                key: "exit-url",
                label: "Exit check URL",
                placeholder: "https://www.cloudflare.com/cdn-cgi/trace",
                error: error(s, Field::ExitCheck),
            },
            &s.settings.exit_check,
            |s| &mut s.settings.exit_check,
        ))
        .child(hint(
            "Ekorre requests this URL through your proxy to detect the exit IP.",
        ))
        .child(
            button(
                "save-exit",
                "Save URL",
                Kind::Secondary,
                !s.is_busy(&Task::SaveSettings),
            )
            .on_press(|s: &mut State, tx: &mut Tx| {
                tx.instant();
                s.save_exit_check();
            }),
        )])
}

fn dialog(title: &str) -> FileDialogOptions {
    FileDialogOptions {
        title: title.to_owned(),
        filters: vec![("JSON".to_owned(), vec!["json".to_owned()])],
        // The file names the user's proxies, which other programs need not know about.
        add_to_recent: false,
        ..FileDialogOptions::default()
    }
}

pub fn configuration(s: &State) -> El {
    if s.online().is_none() {
        return body([no_settings(s)]);
    }
    if let Some(Confirm::ReplaceConfig(document)) = &s.confirm {
        let count = document.config.sources.len();
        let passwords = if document.secrets.is_some() {
            "The file also holds their passwords."
        } else {
            "The file holds no passwords, so proxies that need one do not work until you add them \
             again."
        };
        return body([question(
            &format!(
                "This replaces all proxies, accounts, and settings with the {} in this file. \
                 {passwords}",
                crate::import::proxies(count)
            ),
            "Replace config",
            "Cancel",
        )]);
    }
    body([block("configuration")
        .gap(theme().space.s3)
        .child(hint(
            "Exports proxies, accounts, usernames, and settings. Passwords are excluded.",
        ))
        .child(
            button(
                "export",
                "Export config",
                Kind::Secondary,
                !s.is_busy(&Task::Export),
            )
            .on_press(|_: &mut State, tx: &mut Tx| {
                let options = FileDialogOptions {
                    file_name: Some(EXPORT_NAME.to_owned()),
                    ..dialog("Export configuration")
                };
                tx.save_file(options, |s: &mut State, answer, tx| match answer {
                    Ok(Some(path)) => s.export(path),
                    Ok(None) => {}
                    Err(error) => s.fail(no_dialog(&error.0), tx),
                });
            }),
        )
        .child(
            button(
                "import-config",
                "Import config",
                Kind::Secondary,
                !s.is_busy(&Task::ImportConfig),
            )
            .on_press(|_: &mut State, tx: &mut Tx| {
                tx.open_file(
                    dialog("Import configuration"),
                    |s: &mut State, answer, tx| match answer {
                        Ok(Some(path)) => s.read_config(path),
                        Ok(None) => {}
                        Err(error) => s.fail(no_dialog(&error.0), tx),
                    },
                );
            }),
        )])
}

pub(super) fn no_dialog(error: &str) -> String {
    if cfg!(target_os = "linux") {
        format!(
            "The file dialog did not open: {error}. On Linux it needs a desktop portal, such as \
             xdg-desktop-portal-gtk."
        )
    } else {
        format!("The file dialog did not open: {error}.")
    }
}

pub fn browser(s: &State) -> El {
    let t = theme();
    let is_free = !s.is_busy(&Task::BrowserLink);
    let run = |key: &'static str, label: &'static str, command: BrowserCommand| {
        button(key, label, Kind::Secondary, is_free)
            .grow(1.0)
            .on_press(move |s: &mut State| s.browser_link(command))
    };
    let mut view = block("browser")
        .gap(t.space.s3)
        .child(hint(
            "Route browser traffic through a different country from the rest of this device. \
             Install the native host once, then pick a country in the extension. Extension \
             traffic counts toward your monthly cap.",
        ))
        .child(
            row()
                .w_full()
                .gap(t.space.s2)
                .child(run("link-install", "Install host", BrowserCommand::Install))
                .child(run("link-status", "Check status", BrowserCommand::Status)),
        );
    if let Some(output) = &s.browser {
        view = view.child(
            sunken("browser-output")
                .child(paragraph(output.clone(), t.mono_small, t.text).selectable(true)),
        );
    }
    body([view])
}

/// Whether there is a service that this app put there, running or not.
fn has_service(s: &State) -> bool {
    match s.setup {
        Setup::Ready { is_installed } => is_installed || s.online().is_some(),
        Setup::Elsewhere | Setup::MoveFirst => false,
    }
}

pub fn service(s: &State) -> El {
    // It can be removed while the page is open.
    if !has_service(s) {
        return body([remark("Ekorre has no background service on this Mac.")]);
    }
    if s.confirm == Some(Confirm::RemoveService) {
        return body([question(
            "Ekorre will disconnect, and apps will connect directly. Your saved proxies and \
             passwords stay on this Mac. Cancel and remove them in Proxies first if you want them \
             deleted.",
            "Remove service",
            "Cancel",
        )]);
    }
    let t = theme();
    let is_free = !s.is_setting_up();
    let state = match s.online() {
        Some(online) => format!("Version {} is running.", online.daemon_version),
        None => "Background service is not running.".to_owned(),
    };
    let label = if s.has_update() {
        "Update service"
    } else {
        "Repair service"
    };
    body([
        block("service")
            .gap(t.space.s3)
            .child(remark(state))
            .child(hint(
                "Routes your traffic and blocks it if a proxy fails, even when this window is \
                 closed.",
            ))
            .child(
                button("repair-service", label, Kind::Secondary, is_free)
                    .on_press(|s: &mut State, _: &mut Tx| s.set_up(Change::Install)),
            )
            .child(hint(if is_free {
                "Reinstalls the service from this app and keeps your proxies. Your internet will \
                 pause for a few seconds, and macOS will ask for your password."
            } else {
                "Enter your password in the macOS prompt. Setup can take a minute."
            })),
        section("Uninstall"),
        block("uninstall")
            .gap(t.space.s3)
            .child(hint(
                "Remove the service before you move Ekorre to the Trash. Otherwise it keeps \
                 running.",
            ))
            .child(
                remove_button("remove-service", "Remove service", is_free).on_press(
                    |s: &mut State, tx: &mut Tx| {
                        tx.instant();
                        s.notice = None;
                        s.confirm = Some(Confirm::RemoveService);
                        tx.focus("confirm-no", tx.by_keys());
                    },
                ),
            ),
    ])
}

/// The limits that `docs/ARCHITECTURE.md` says the app must state, for this system.
fn limits() -> Vec<&'static str> {
    let mut limits = vec![
        "Your proxy provider can see every site and server that you connect to.",
        "Ping and other non-TCP, non-UDP traffic does not work while connected.",
    ];
    if cfg!(target_os = "macos") {
        limits.push("Nothing is protected before the Ekorre service starts, right after a boot.");
    }
    if cfg!(windows) {
        limits.push(
            "Windows Sandbox, Hyper-V machines, and WSL on Windows 10 can bypass the firewall.",
        );
    }
    if cfg!(target_os = "linux") {
        limits.push(
            "Proxy passwords are stored in a root-only file without extra encryption. Use \
             full-disk encryption to protect them if your device is stolen.",
        );
    }
    limits
}

fn updates(s: &State) -> El {
    let action = if s.updates.installing.is_some() {
        button("install-update", "Updating", Kind::Primary, false)
    } else if s.newer_release().is_some() && s.can_install_update() {
        button("install-update", "Update", Kind::Primary, true)
            .on_press(|s: &mut State, _: &mut Tx| s.install_update())
    } else if s.newer_release().is_some() {
        button("download-update", "Download", Kind::Secondary, true)
            .on_press(|s: &mut State, tx: &mut Tx| s.open_release(tx))
    } else {
        let is_free = s.can_check_for_update() && !s.is_busy(&Task::CheckForUpdate);
        button("check-for-update", "Check now", Kind::Secondary, is_free)
            .on_press(|s: &mut State, _: &mut Tx| s.check_for_update())
    };
    let daily = switch(
        "check-updates",
        "Check for updates",
        &[
            "Asks GitHub once a day: through your proxy while connected, and directly while \
             disconnected.",
        ],
        s.updates.is_automatic,
        true,
    )
    .on_press(|s: &mut State, tx: &mut Tx| {
        tx.instant();
        s.toggle_update_checks();
    });
    block("updates")
        .gap(theme().space.s3)
        .child(group("update-checks", [daily]))
        .child(remark(s.update_status()))
        .child(action)
}

pub fn about(s: &State) -> El {
    let t = theme();
    let banner = s.banner();
    let squirrel = row().w_full().justify_center().py(t.space.s2).child(
        el().key("squirrel")
            .size(LOGO_SIZE, LOGO_SIZE)
            .pixels_fit(s.logo(banner.logo).pixels(), SurfaceFit::Fit)
            .a11y_hidden(),
    );
    let mut facts = col().key("limits").w_full().gap(t.space.s2);
    for limit in limits() {
        facts = facts.child(remark(limit));
    }
    if s.tray_shown == Some(false) {
        facts = facts.child(remark(
            "This desktop does not show tray icons. If you close this window, reopen Ekorre from \
             your app launcher.",
        ));
    }
    body([
        squirrel,
        remark(concat!("Ekorre ", env!("CARGO_PKG_VERSION"), ", AGPL-3.0")),
        // The licence of the country database asks for this credit and link.
        web_link(
            "db-ip",
            "IP Geolocation by DB-IP",
            t.label,
            "https://db-ip.com".to_owned(),
        ),
        section("Updates"),
        updates(s),
        section("What to know"),
        facts,
    ])
}
