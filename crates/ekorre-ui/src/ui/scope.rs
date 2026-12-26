use super::{Kind, body, button, hint, section};
use crate::{
    launch::{Browser, Target},
    model::{Page, Pick, State},
    service::Task,
};
use ekorre_core::TunnelState;
use rune::{El, FileDialogOptions, Tx};

pub fn available(s: &State) -> bool {
    s.online().is_some_and(|o| {
        matches!(
            o.status.state,
            TunnelState::Disconnected {
                blocking: false,
                resume: None
            }
        )
    }) && s
        .inventory()
        .is_some_and(|i| i.countries.iter().any(|entry| entry.country.is_some()))
}

pub fn view(s: &State) -> El {
    if !available(s) {
        return body([hint(
            "Disconnect and add a proxy with a country before launching an app. Device blocking must be off.",
        )]);
    }
    let country = s.launch_country.filter(|&c| {
        s.inventory()
            .is_some_and(|i| i.countries.iter().any(|entry| entry.country == Some(c)))
    });
    let ready = country.is_some() && !s.is_busy(&Task::Launch);
    let mut parts = vec![
        button(
            "device-scope",
            if s.online()
                .and_then(|o| o.settings.as_ref())
                .is_some_and(|set| set.mode == ekorre_core::Mode::SystemProxy)
            {
                "Back to system proxy"
            } else {
                "Back to whole device"
            },
            Kind::Secondary,
            true,
        )
        .on_press(|s: &mut State, tx: &mut Tx| s.back(tx)),
    ];
    if !s.launches.is_empty() {
        parts.push(section("Open routes"));
        for (_, place, name) in &s.launches {
            parts.push(hint(format!("{name} · {}", place.name())));
        }
        parts.push(hint(
            "Close each app to end its route. Keep Ekorre running.",
        ));
    }
    parts.push(
        button(
            "open-pick",
            country.map_or("Choose a country", |c| c.name()),
            Kind::Secondary,
            true,
        )
        .on_press(|s: &mut State, tx: &mut Tx| s.open(Page::Pick(Pick::Scope), tx)),
    );
    parts.push(section("Launch isolated window"));
    parts.push(hint("Each launch gets a temporary profile. Only browser web traffic uses the proxy. Other local users can use its port. No kill switch."));
    for (key, kind) in [
        ("chrome", Browser::Chrome),
        ("edge", Browser::Edge),
        ("chromium", Browser::Chromium),
        ("firefox", Browser::Firefox),
    ] {
        parts.push(button(key, kind.name(), Kind::Secondary, ready).on_press(
            move |s: &mut State, _: &mut Tx| {
                if let Some(place) = country {
                    s.start(Task::Launch, |service| {
                        service.launch(place, Target::Browser(kind))
                    });
                }
            },
        ));
    }
    parts.push(section("Selected apps"));
    parts.push(hint("Choose a trusted executable that honors proxy environment variables. Apps can connect directly or reuse an existing process."));
    parts.push(
        button("choose-app", "Choose executable", Kind::Secondary, true).on_press(
            |_: &mut State, tx: &mut Tx| {
                tx.open_file(
                    FileDialogOptions {
                        title: "Choose an executable".to_owned(),
                        add_to_recent: false,
                        ..Default::default()
                    },
                    |s: &mut State, answer, tx| match answer {
                        Ok(path) => s.executable = path,
                        Err(error) => s.fail(error.0.to_string(), tx),
                    },
                );
            },
        ),
    );
    if let Some(path) = &s.executable {
        parts.push(hint(path.display().to_string()));
        parts.push(
            button("launch-app", "Launch app", Kind::Secondary, ready).on_press(
                move |s: &mut State, _: &mut Tx| {
                    if let (Some(place), Some(path)) = (country, s.executable.clone()) {
                        s.start(Task::Launch, |service| {
                            service.launch(place, Target::App(path))
                        });
                    }
                },
            ),
        );
    }
    body(parts)
}
