//! Adding, checking and removing proxies and accounts.

use super::*;

#[test]
fn a_pasted_list_shows_problems_at_once_and_adds_only_what_is_clear() {
    let mut window = open("paste-empty", NORMAL);
    window.click("paste");
    window.paste("203.0.113.7:8080:alice:s3cret\nproxy.example.com:8080:alice:12345\n203.0.113.8");
    window.frame(0.0);
    let text = words(&window);
    assert!(text.contains("1 ready, 1 to choose, 1 skipped"), "{text}");
    assert!(text.contains("Line 3") && text.contains("The port is missing."));
    assert!(text.contains("Add 1 proxy"));

    scroll_and_click(&mut window, "line-2-0");
    assert_eq!(window.state.import.counts().ready, 2);
    window.click("add-pasted");
    assert!(window.state.is_busy(&Task::Import));

    // The daemon saves what is clear. The bad line stays, and so does the page.
    let rows = parse_list(&window.state.import.text.text, window.state.import.scheme)
        .iter()
        .map(ImportRow::from)
        .collect();
    apply(
        &mut window,
        Update::Reply(Task::Import, Ok(Reply::Imported(rows))),
    );
    assert_eq!(window.state.import.text.text, "203.0.113.8");
    assert_eq!(window.state.page(), Some(Page::Paste));
    assert!(words(&window).contains("Added 2 proxies. The lines below were not added."));
}

#[test]
fn an_empty_list_says_what_is_missing() {
    let mut window = open("paste-empty", NORMAL);
    window.click("add-pasted");
    assert!(words(&window).contains("Paste at least one proxy."));
    assert!(!window.state.is_busy(&Task::Import));
}

#[test]
fn an_account_is_sent_only_when_it_is_complete() {
    let mut window = open("account", NORMAL);
    window.update(|state, _| state.account.countries.clear());
    window.click("add-account");
    assert!(words(&window).contains("Choose at least one country."));

    scroll_and_click(&mut window, "open-pick");
    assert_eq!(window.state.page(), Some(Page::Pick(Pick::Account)));
    window.click("search");
    type_text(&mut window, "swed");
    assert!(element(&window, "picked").disabled);
    window.click("pick-SE");
    assert!(words(&window).contains("Chosen: Sweden"));
    window.click("picked");
    assert_eq!(window.state.page(), Some(Page::Account));
    let [_, top, _, height] = element(&window, "open-pick").rect;
    assert!(
        top + height <= NORMAL.1,
        "the choice is out of view at {top}"
    );
    assert!(!words(&window).contains("Choose at least one country."));
    window.click("add-account");
    assert!(window.state.is_busy(&Task::AddAccount));

    apply(
        &mut window,
        Update::Reply(Task::AddAccount, Ok(Reply::Done)),
    );
    assert!(window.state.account.password.is_empty());
    // The main view, where "Connect" is.
    assert_eq!(window.state.page(), None);

    // If the user navigated elsewhere before AddAccount finishes, stay on that page.
    let mut away = open("account", NORMAL);
    away.update(|state, tx| state.open(Page::Settings, tx));
    apply(&mut away, Update::Reply(Task::AddAccount, Ok(Reply::Done)));
    assert_eq!(away.state.page(), Some(Page::Settings));
}

#[test]
fn after_adding_the_next_step_is_on_screen() {
    let add = |line: &str, chosen: Option<&str>| {
        let mut window = open("paste-empty", NORMAL);
        window.update(|state, _| {
            state.import.text = TextEdit::new(line);
            state.import.country = chosen.map(country);
            state.import.refresh();
        });
        window.click("add-pasted");
        let rows = parse_list(&window.state.import.text.text, window.state.import.scheme)
            .iter()
            .map(ImportRow::from)
            .collect();
        apply(
            &mut window,
            Update::Reply(Task::Import, Ok(Reply::Imported(rows))),
        );
        (window.state.page(), words(&window))
    };
    let plain = "203.0.113.7:8080:alice:s3cret";
    let (page, text) = add(plain, Some("SE"));
    assert_eq!(page, None);
    assert!(text.contains("Added 1 proxy."), "{text}");
    let asking = "gate.decodo.com:10001:alice:s3cret";
    assert_eq!(add(asking, None).0, Some(Page::Countries));
    let (page, text) = add(plain, None);
    assert_eq!(page, Some(Page::Proxies));
    assert!(
        text.contains("Added 1 proxy. Set a country to connect."),
        "{text}"
    );
}

#[test]
fn only_a_single_proxy_can_have_its_country_set() {
    let mut single = open("proxy", NORMAL);
    single.click("open-pick");
    assert_eq!(single.state.page(), Some(Page::Pick(Pick::Proxy(id(1)))));
    single.click("pick-none");
    assert!(single.state.is_busy(&Task::SetCountry));

    let account = open("proxy-account", NORMAL);
    assert!(account.find("open-pick").is_none());
}

#[test]
fn a_proxy_with_a_country_can_be_connected_from_its_page() {
    let mut window = open("proxy", NORMAL);
    assert!(words(&window).contains("Connect to Sweden"));
    window.click("connect");
    assert!(window.state.is_busy(&Task::Connect));
    assert_eq!(window.state.page(), None);
    // This one has no country yet.
    assert!(open("proxy-failed", NORMAL).find("connect").is_none());
}

#[test]
fn removing_a_proxy_needs_an_answer_first() {
    let mut window = open("remove-question", NORMAL);
    // Escape answers the question. It does not also leave the page.
    key(&mut window, Key::Escape);
    assert_eq!(window.state.confirm, None);
    assert_eq!(window.state.page(), Some(Page::Proxy(id(1))));
    scroll_and_click(&mut window, "remove-proxy");
    scroll_and_click(&mut window, "confirm-no");
    assert!(!window.state.is_busy(&Task::Remove));
    scroll_and_click(&mut window, "remove-proxy");
    scroll_and_click(&mut window, "confirm-yes");
    assert!(window.state.is_busy(&Task::Remove));
    apply(
        &mut window,
        Update::Reply(Task::Remove, Err("There is no such proxy.".to_owned())),
    );
    let text = words(&window);
    assert!(text.contains("The proxy was not removed. There is no such proxy."));
}

/// A field that the provider has no use for would only raise questions.
#[test]
fn an_account_shows_only_the_fields_that_its_provider_uses() {
    let fields = |window: &Window| {
        ["account-username", "account-password", "account-port"]
            .map(|key| window.find(key).is_some())
    };
    let mut window = open("account", NORMAL);
    assert_eq!(fields(&window), [true, true, false]);

    let mut open_gateway = open("account-no-login", NORMAL);
    assert_eq!(fields(&open_gateway), [false, false, false]);
    let text = words(&open_gateway);
    assert!(!text.contains("Login"), "{text}");
    assert!(
        text.contains("se.gate.example.com:7000, no login"),
        "{text}"
    );
    // It has no sticky form either.
    assert!(open_gateway.find("session").is_none());
    open_gateway.click("add-account");
    assert!(open_gateway.state.is_busy(&Task::AddAccount));

    // The user's own template decides while it is typed.
    window.update(|state, _| {
        state.account.choose_preset(None);
        let form = &mut state.account.custom.rotating;
        form.endpoint = TextEdit::new("gate.example.com:{port}");
        form.password = TextEdit::new("");
    });
    window.frame(0.0);
    assert_eq!(fields(&window), [true, false, true]);
    assert!(window.find("session").is_some());
}

/// Bright Data takes SOCKS5 on a port of its own.
#[test]
fn the_example_shows_the_endpoint_of_the_chosen_type() {
    let mut window = open("account", NORMAL);
    window.update(|state, _| {
        let mut presets = state.account.presets.iter();
        let index = presets.position(|preset| preset.id == "brightdata-residential");
        state.account.choose_preset(index);
    });
    window.frame(0.0);
    assert!(words(&window).contains("brd.superproxy.io:44445 as "));
    // HTTP, HTTPS, SOCKS5.
    scroll_and_click(&mut window, "account-scheme-2");
    window.frame(0.0);
    assert!(words(&window).contains("brd.superproxy.io:22228 as "));
}

#[test]
fn lines_whose_country_the_provider_picks_lead_to_a_filled_account_form() {
    let mut window = open("paste-random-country", NORMAL);
    let notice = "Oxylabs residential picks a random country for these lines. Add your account to \
                  choose countries.";
    assert!(words(&window).contains(notice));
    scroll_and_click(&mut window, "open-account");
    window.frame(0.0);
    assert_eq!(window.state.page(), Some(Page::Account));

    let form = &window.state.account;
    assert_eq!(form.template().id, "oxylabs-residential");
    assert_eq!(form.scheme, ekorre_core::Scheme::Http);
    assert_eq!(form.username.text, "alice");
    assert_eq!(form.countries, [country("IL")].into());
    let account = form.build().unwrap();
    assert_eq!(account.password.expose(), "s3cret");
    // Neither on screen nor for a screen reader.
    assert!(!words(&window).contains("s3cret"));
    assert!(!format!("{:?}", window.elements()).contains("s3cret"));
    assert!(!window.accessibility_json().to_string().contains("s3cret"));

    key(&mut window, Key::Escape);
    assert_eq!(window.state.page(), Some(Page::Paste));
    assert_eq!(focused(&window).as_deref(), Some("open-account"));
}

#[test]
fn lines_that_choose_their_country_get_no_notice() {
    let mut window = open("paste-random-country", NORMAL);
    for line in [
        "pr.oxylabs.io:7777:customer-alice-cc-IL:s3cret",
        "gate.decodo.com:10001:alice:s3cret",
        "203.0.113.7:8080:alice:s3cret",
    ] {
        window.update(|state, _| {
            state.import.text = TextEdit::new(line);
            state.import.refresh();
        });
        window.frame(0.0);
        assert!(window.find("open-account").is_none(), "{line}");
    }
}

#[test]
fn a_pasted_country_is_asked_for_and_becomes_the_one_to_connect_to() {
    let mut window = open("paste-any-country", NORMAL);
    let text = words(&window);
    assert!(
        text.contains("Ekorre asks the provider for this country."),
        "{text}"
    );
    assert!(!text.contains("Only a label."), "{text}");
    // One other proxy in the list, and the country is only a label again.
    window.update(|state, _| {
        let list = format!("{}203.0.113.7:8080", state.import.text.text);
        state.import.text = TextEdit::new(list);
        state.import.refresh();
    });
    window.frame(0.0);
    assert!(words(&window).contains("Only a label."));

    let rows = parse_list(&window.state.import.text.text, window.state.import.scheme)
        .iter()
        .map(ImportRow::from)
        .collect();
    apply(
        &mut window,
        Update::Reply(Task::Import, Ok(Reply::Imported(rows))),
    );
    assert_eq!(window.state.chosen, Some(country("IL")));
}
