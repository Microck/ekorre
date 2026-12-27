//! The proxies that the user has, and the two ways to add more.

use ekorre_core::{
    ParsedOutcome, ParsedRow, Scheme, SessionMode, SourceId, SourceView, documented_ports_notice,
    random_country_notice,
};
use rune::{El, Icon, TextEdit, Tx, col, icon, row, secret_input, text, text_input};

use super::{
    FieldSpec, Kind, arrow, block, body, button, carries,
    countries::{Health, last_check, offline, source_row, unread_remark},
    field, framed, group, hint, link_row, paragraph, pressable, question, radio, remark,
    remove_button, section, segments, sunken, web_link, with_footer,
};
use crate::{
    account::{AccountForm, CustomForm, PLACEHOLDERS},
    import::{SCHEMES, describe, endpoint, proxies, scheme_name, summary},
    model::{Confirm, Page, Pick, State},
    service::Task,
    status::{ago, closed_ports, exit_country, probe_failure, refused_ports},
    theme::{ACCOUNT, ALERT, CHECK, PASTE, theme},
};

pub fn list(s: &State) -> El {
    let t = theme();
    let Some(online) = s.online() else {
        return offline();
    };
    let add = |key: &'static str, label: &'static str, image: &'static Icon, page: Page| {
        pressable(key, "button")
            .label(label)
            .on_press(move |s: &mut State, tx: &mut Tx| s.open(page, tx))
            .child(icon(image, t.size.icon).color(t.accent_text).a11y_hidden())
            .child(
                text(label)
                    .font(t.strong)
                    .color(t.text)
                    .grow(1.0)
                    .a11y_hidden(),
            )
            .child(arrow())
    };
    let mut children = vec![group(
        "add",
        [
            add("open-paste", "Paste a list", &PASTE, Page::Paste),
            add("open-account", "Add account", &ACCOUNT, Page::Account),
        ],
    )];
    match &online.inventory {
        Err(reason) => children.push(unread_remark(reason)),
        Ok(inventory) if inventory.sources.is_empty() => children.push(remark(
            "No proxies yet. Paste a proxy list or add a provider account.",
        )),
        Ok(inventory) => {
            children.push(section("Saved proxies"));
            children.push(group(
                "sources",
                inventory.sources.iter().map(|source| {
                    let health = Health::of_source(source, None);
                    let detail = format!(
                        "{}, {}, {}",
                        scheme_name(source.scheme),
                        places(source),
                        last_check(s, source, None, health)
                    );
                    source_row(
                        format!("proxy-{}", source.id.short()),
                        source,
                        &detail,
                        health,
                    )
                    .min_h(56.0)
                }),
            ));
        }
    }
    body(children)
}

fn places(source: &SourceView) -> String {
    match &source.countries[..] {
        _ if source.asks_for_country() => "any country".to_owned(),
        [] => "country not set".to_owned(),
        [only] => only.name().to_owned(),
        many => format!("{} countries", many.len()),
    }
}

pub fn detail(s: &State, id: SourceId) -> El {
    let t = theme();
    if let Some(Err(reason)) = s.online().map(|online| &online.inventory) {
        return body([unread_remark(reason)]);
    }
    let Some(source) = s.source(id) else {
        return body([remark("This proxy was removed.")]);
    };
    let is_checking = s.is_busy(&Task::Probe(id));
    let asks = source.asks_for_country();

    let mut facts = block("facts").child(paragraph(
        match &source.username {
            Some(username) => format!("{}, as {username}", scheme_name(source.scheme)),
            None => format!("{}, no login", scheme_name(source.scheme)),
        },
        t.label,
        t.text_secondary,
    ));
    if source.is_account {
        let names: Vec<&str> = source.countries.iter().map(|c| c.name()).collect();
        facts = facts.child(paragraph(names.join(", "), t.label, t.text));
    }
    facts = facts.children(
        documented_ports_notice(&source.label, &source.documented_ports)
            .map(|warning| paragraph(warning, t.label, t.warning_text)),
    );
    let mut children = vec![facts];

    // An account has no country of its own to set.
    if !source.is_account {
        let value = match (source.country_override, source.countries.first()) {
            (Some(country), _) => country.name().to_owned(),
            (None, Some(country)) if asks => country.name().to_owned(),
            (None, Some(country)) => format!("{} (detected)", country.name()),
            (None, None) => "Not set".to_owned(),
        };
        children.push(group(
            "country",
            [link_row("open-pick", "Country", &value).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    s.open(Page::Pick(Pick::Proxy(id)), tx);
                },
            )],
        ));
        if asks {
            children.push(hint(
                "Ekorre asks your provider for the country you choose. Availability varies.",
            ));
        }
    }

    // An account can have several countries. The one in use is the most useful one.
    let in_use = s.chosen.filter(|chosen| source.countries.contains(chosen));
    let place = in_use.or(source.countries.first().copied());
    let connected = s.online().and_then(|online| online.status.state.country());
    // A check that finds the country does not connect, so the way to do that is here too.
    children.extend(
        place
            .filter(|place| connected != Some(*place))
            .map(|place| {
                let label = format!("Connect to {}", place.name());
                button("connect", &label, Kind::Connect, !s.is_waiting())
                    .on_press(move |s: &mut State, tx: &mut Tx| s.connect(place, tx))
            }),
    );

    children.push(section("Check"));
    let mut check = block("check");
    match &source.last_probe {
        None => {
            check = check.child(hint(
                "Tests TCP, DNS, UDP, and exit IP through this proxy. Uses a small amount of \
                 proxy data.",
            ));
        }
        Some(report) => {
            check = check.child(hint(format!("Checked {}.", ago(report.checked_at, s.now))));
            if let Some(failure) = probe_failure(report) {
                check = check.child(paragraph(failure, t.label, t.danger_text));
            } else {
                check = check.child(carries(report));
            }
            if let Some(exit) = &report.exit {
                check = check.child(
                    paragraph(
                        format!("{}, {}", exit.ip, exit_country(exit)),
                        t.mono,
                        t.text,
                    )
                    .selectable(true),
                );
            }
            check = check.children(
                refused_ports(&closed_ports(report))
                    .map(|warning| paragraph(warning, t.label, t.warning_text)),
            );
        }
    }
    // Only a proxy that is asked for a country needs one to check.
    let country = place.filter(|_| source.is_account || asks);
    let label = match (is_checking, country) {
        (true, _) => "Checking".to_owned(),
        (false, Some(country)) => format!("Check {}", country.name()),
        (false, None) => "Check proxy".to_owned(),
    };
    children.push(
        check.child(
            button("check", &label, Kind::Secondary, !is_checking)
                .children(super::checking(is_checking))
                .mt(t.space.s1)
                .on_press(move |s: &mut State| s.probe(id, country)),
        ),
    );

    children.push(if s.confirm == Some(Confirm::Remove(id)) {
        question(
            "Ekorre removes this proxy and its saved password. You will need both to add it again.",
            "Remove proxy",
            "Cancel",
        )
        .mt(t.space.s3)
    } else {
        remove_button("remove-proxy", "Remove proxy", !s.is_busy(&Task::Remove))
            .w_full()
            .mt(t.space.s3)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                tx.instant();
                s.confirm = Some(Confirm::Remove(id));
                tx.focus("confirm-no", tx.by_keys());
            })
    });
    body(children)
}

pub fn paste(s: &State) -> El {
    let t = theme();
    let form = &s.import;
    let is_busy = s.is_busy(&Task::Import);
    let counts = form.counts();

    let input = text_input(&form.text, t.mono)
        .min_h(104.0)
        .return_inserts_newline(true)
        .spellcheck(false)
        .on_edit(|s: &mut State| -> &mut TextEdit { &mut s.import.text })
        .on_input_change(|s: &mut State, _| s.import.refresh())
        .wrap_anywhere()
        .disabled(is_busy);
    let input = framed(
        FieldSpec {
            key: "paste",
            label: "One proxy per line",
            placeholder: "203.0.113.7:8080:user:password",
            error: None,
        },
        input,
    )
    .key("paste-field");
    let chosen = SCHEMES.iter().position(|scheme| *scheme == form.scheme);
    let names = SCHEMES.map(scheme_name);
    let mut children = vec![block("list").child(input).child(hint(
        "host:port, host:port:user:password, user:password@host:port, or socks5://host:port",
    ))];
    if let Some((preset, _)) = form.random_country(&s.account.presets) {
        let provider = &s.account.presets[preset].name;
        children.push(
            sunken("random-country")
                .role("status")
                .child(paragraph(
                    format!(
                        "{} Add your account to choose countries.",
                        random_country_notice(provider)
                    ),
                    t.label,
                    t.warning_text,
                ))
                .child(
                    button("open-account", "Add account", Kind::Secondary, !is_busy)
                        .mt(t.space.s1)
                        .on_press(|s: &mut State, tx: &mut Tx| s.account_from_paste(tx)),
                ),
        );
    }
    let (country_label, about) = if form.asks_for_country() {
        (
            "Country",
            "Ekorre asks the provider for this country. You can switch to any other later.",
        )
    } else {
        (
            "Proxies are in",
            "Only a label. It does not ask your provider for this country.",
        )
    };
    children.extend([
        group(
            "country",
            [link_row(
                "open-pick",
                country_label,
                form.country.map_or("Choose a country", |c| c.name()),
            )
            .on_press(|s: &mut State, tx: &mut Tx| s.open(Page::Pick(Pick::Paste), tx))],
        ),
        hint(about),
        section("Default protocol"),
        segments("scheme", "Default protocol", &names, chosen, |s, index| {
            s.import.scheme = SCHEMES[index];
            s.import.refresh();
        }),
    ]);

    let (rows, hidden) = form.preview();
    if !rows.is_empty() {
        children.push(section(&summary(counts)).key("summary"));
        children.push(group(
            "preview",
            rows.into_iter().map(|row| preview(row, is_busy)),
        ));
    }
    if hidden > 0 {
        children.push(hint(format!("{hidden} more lines are ready.")));
    }

    let label = match (is_busy, counts.ready) {
        (true, _) => "Adding".to_owned(),
        (false, 0) => "Add".to_owned(),
        (false, ready) => format!("Add {}", proxies(ready)),
    };
    let add = button("add-pasted", &label, Kind::Primary, !is_busy)
        .on_press(|s: &mut State, tx: &mut Tx| s.add_pasted(tx));
    with_footer(body(children), col().child(add))
}

/// One line of the pasted list. A line that reads in two ways has a button for each reading.
fn preview(row: &ParsedRow, is_busy: bool) -> El {
    let t = theme();
    let (name, detail) = describe(row);
    let is_ready = matches!(row.outcome, ParsedOutcome::Parsed(_));
    let (mark, color, detail_color) = if is_ready {
        (&CHECK, t.success_text, t.text_secondary)
    } else {
        (&ALERT, t.warning_text, t.warning_text)
    };
    let mut words = col()
        .grow(1.0)
        .shrink()
        .gap(1.0)
        .child(paragraph(name, t.mono, t.text))
        .child(paragraph(detail, t.caption, detail_color));
    if let ParsedOutcome::Ambiguous { readings } = &row.outcome {
        let line = row.line;
        let choices = readings.iter().map(endpoint).enumerate();
        let choices = choices.map(|(index, reading)| {
            button(
                &format!("line-{line}-{index}"),
                &reading,
                Kind::Secondary,
                !is_busy,
            )
            .label(format!("Line {line}: use {reading}"))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                tx.instant();
                s.import.choose(line, index);
            })
        });
        words = words.child(
            col()
                .w_full()
                .gap(t.space.s2)
                .py(t.space.s2)
                .children(choices),
        );
    }
    self::row()
        .key(format!("line-{}", row.line))
        .w_full()
        .px(t.space.s4)
        .py(10.0)
        .gap(t.space.s3)
        .items_start()
        .fill(t.surface)
        .child(icon(mark, 16.0).color(color).mt(1.0).a11y_hidden())
        .child(words)
}

pub fn account(s: &State) -> El {
    let t = theme();
    let form = &s.account;
    let is_busy = s.is_busy(&Task::AddAccount);
    let choices = form
        .presets
        .iter()
        .enumerate()
        .map(|(index, preset)| (Some(index), preset.name.as_str()))
        .chain([(None, "Another provider")]);
    let providers = group(
        "providers",
        choices.map(|(preset, name)| {
            let key = preset.map_or_else(
                || "provider-custom".to_owned(),
                |index| format!("provider-{index}"),
            );
            radio(&key, name, "", form.preset == preset).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    tx.instant();
                    s.account.choose_preset(preset);
                    s.account_error = None;
                },
            )
        }),
    )
    .role("radiogroup")
    .label("Provider")
    .focus_group();
    let mut children = vec![section("Provider").pt(0.0), providers];

    let template = form.template();
    children.extend(
        template
            .docs_url
            .clone()
            .map(|url| web_link("docs", "Provider setup docs", t.label, url)),
    );
    children.extend(
        documented_ports_notice(&template.name, &template.documented_ports)
            .map(|warning| paragraph(warning, t.label, t.warning_text)),
    );

    // Only the fields that this provider has a use for.
    let username = template.uses_username().then(|| {
        field(
            spec("account-username", "Username", ""),
            &form.username,
            |s| &mut s.account.username,
        )
    });
    let password = template.uses_password().then(|| {
        framed(
            spec("account-password", "Password", ""),
            secret_input(&form.password, t.body)
                .on_secret_edit(|s: &mut State| &mut s.account.password),
        )
    });
    if username.is_some() || password.is_some() {
        children.push(section("Login"));
        let login = block("login").gap(t.space.s3);
        children.push(login.children(username).children(password));
    }

    if form.preset.is_none() {
        children.extend(custom(form));
    }
    children.extend(connection(form, template.uses_port()));

    let picked = match form.countries.len() {
        0 => "None yet".to_owned(),
        1 => form.countries.iter().map(|c| c.name()).collect(),
        count => format!("{count} chosen"),
    };
    children.push(group(
        "countries",
        [link_row("open-pick", "Countries", &picked)
            .on_press(|s: &mut State, tx: &mut Tx| s.open(Page::Pick(Pick::Account), tx))],
    ));
    children.extend(form.example().map(|example| {
        sunken("example")
            .child(hint("Ekorre sends"))
            .child(paragraph(example, t.mono, t.text).selectable(true))
    }));

    let mut footer = col().gap(t.space.s2);
    if let Some(error) = &s.account_error {
        footer = footer.child(
            paragraph(error.clone(), t.label, t.danger_text)
                .key("account-error")
                .role("alert"),
        );
    }
    footer = footer.child(
        button(
            "add-account",
            if is_busy { "Adding" } else { "Add account" },
            Kind::Primary,
            !is_busy,
        )
        .on_press(|s: &mut State| s.add_account()),
    );
    with_footer(body(children), footer)
}

/// How to reach the provider. Empty when it leaves nothing to choose.
fn connection(form: &AccountForm, uses_port: bool) -> Vec<El> {
    let mut parts = Vec::new();
    let schemes = form.schemes();
    // One choice is no choice.
    if schemes.len() > 1 {
        let names: Vec<String> = schemes.iter().copied().map(scheme_name).collect();
        let chosen = schemes.iter().position(|scheme| *scheme == form.scheme);
        parts.push(segments(
            "account-scheme",
            "Protocol",
            &names,
            chosen,
            |s, index| {
                let scheme: Scheme = s.account.schemes()[index];
                s.account.scheme = scheme;
            },
        ));
    }
    if form.has_sticky() {
        parts.push(segments(
            "session",
            "Exit IP mode",
            &["Rotate IP", "Sticky IP"],
            Some(usize::from(form.session == SessionMode::Sticky)),
            |s, index| {
                s.account.session = [SessionMode::Rotating, SessionMode::Sticky][index];
            },
        ));
        parts.push(hint(
            "Use Sticky IP for sites that sign you out when your IP changes. Ekorre keeps the \
             same session until you disconnect or switch countries, within your provider's limit.",
        ));
    }
    if uses_port {
        parts.push(field(
            spec("account-port", "Port", "7000"),
            &form.port,
            |s| &mut s.account.port,
        ));
    }
    if !parts.is_empty() {
        parts.insert(0, section("Connection"));
    }
    parts
}

fn spec<'a>(key: &'static str, label: &'a str, placeholder: &'a str) -> FieldSpec<'a> {
    FieldSpec {
        key,
        label,
        placeholder,
        error: None,
    }
}

/// The user's own template: the same three texts that every preset has.
fn custom(form: &AccountForm) -> Vec<El> {
    let t = theme();
    let mut help = col().w_full().gap(t.space.s1);
    for (name, value) in PLACEHOLDERS {
        help = help.child(
            row()
                .w_full()
                .gap(t.space.s2)
                .child(text(name).font(t.mono_small).color(t.text).w(116.0))
                .child(hint(value).shrink()),
        );
    }
    let mut parts = vec![
        section("Template"),
        block("template")
            .gap(t.space.s3)
            .child(field(
                spec("custom-name", "Provider name", ""),
                &form.custom.name,
                |s| &mut s.account.custom.name,
            ))
            .child(hint("Available placeholders:"))
            .child(help)
            .children(template_fields(
                ["custom-endpoint", "custom-username", "custom-password"],
                &form.custom.rotating,
                |s| &mut s.account.custom.rotating,
            )),
    ];
    if form.session == SessionMode::Sticky {
        parts.push(section("Sticky IP template"));
        parts.push(block("sticky").gap(t.space.s3).children(template_fields(
            ["sticky-endpoint", "sticky-username", "sticky-password"],
            &form.custom.sticky,
            |s| &mut s.account.custom.sticky,
        )));
    }
    parts
}

fn template_fields(
    keys: [&'static str; 3],
    form: &CustomForm,
    lens: fn(&mut State) -> &mut CustomForm,
) -> [El; 3] {
    [
        field(
            spec(keys[0], "Host and port", "gate.example.com:7000"),
            &form.endpoint,
            move |s| &mut lens(s).endpoint,
        ),
        field(
            spec(keys[1], "Proxy username template", ""),
            &form.username,
            move |s| &mut lens(s).username,
        ),
        field(
            spec(keys[2], "Proxy password template", ""),
            &form.password,
            move |s| &mut lens(s).password,
        ),
    ]
}
