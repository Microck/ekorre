//! The window: a frame around the current page, and the controls that the pages share.
//!
//! Words, status colours and buttons change at once. A program that reports on protection must not
//! ease from "blocked" to "connected". The root sets that rule, and a part that moves lifts it for
//! itself with `animated_changes`. "Reduce motion" leaves at most a short fade.

mod countries;
mod home;
mod proxies;
mod scope;
mod settings;
mod squirrel;

use ekorre_core::ProbeReport;
use rune::{
    Anim, Color, Cursor, Cx, El, Icon, LiveRegion, LoopSpec, ScrollSpec, Spring, TextEdit,
    TextStyle, Transition, Tx, col, el, icon, row, text, text_input,
};

use crate::{
    model::{Page, Pick, State, Travel},
    status::{Outcome, capabilities},
    theme::{
        ALERT, ButtonColors, CHECK, CHEVRON_LEFT, CHEVRON_RIGHT, CLOSE, EXTERNAL, MINIMIZE,
        REFRESH, SEARCH, TRASH, theme,
    },
};

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = theme();
    cx.foreground(t.text);
    cx.focus_ring(t.focus_width, 2.0, t.focus);
    cx.press_cursor(Cursor::Pointer);
    // Tab reaches every control, and Return presses it as Space does.
    cx.web_focus();
    cx.press_on_return();
    cx.tab_into_view();

    let root = col()
        .key("window")
        .role("main")
        .label("Ekorre")
        .w_full()
        .h_full()
        .fill(t.page)
        .instant_changes()
        // Colours do not follow `instant_changes`, and a hover would fade out.
        .motion(Spring::NONE)
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT);
    // The buttons of a macOS window lie over the header.
    let mut controls = cx.chrome_insets().leading;
    if controls > 0.0 {
        controls += t.space.s2;
    }
    let (header, notice, content) = match s.page() {
        None => home::view(s, controls),
        Some(page) => (
            header(s, &title(s, page), controls),
            notice(s),
            match page {
                Page::Session(id, country) => home::session(s, id, country),
                Page::Countries => countries::list(s),
                Page::Pick(pick) => countries::picker(s, pick),
                Page::Proxies => proxies::list(s),
                Page::Proxy(id) => proxies::detail(s, id),
                Page::Paste => proxies::paste(s),
                Page::Account => proxies::account(s),
                Page::Settings => settings::view(s),
                Page::Data => settings::data(s),
                Page::ExitCheck => settings::exit_check(s),
                Page::Browser => settings::browser(s),
                Page::Configuration => settings::configuration(s),
                Page::Service => settings::service(s),
                Page::Scope => scope::view(s),
                Page::Routes => scope::routes(s),
                Page::OtherApp => scope::other_app(s),
                Page::About => settings::about(s),
            },
        ),
    };
    let root = root
        .child(header)
        .child(notice_slot(notice))
        .child(travelling(s, content));
    if s.ip_menu
        && let Some(sheet) = home::ip_menu(s)
    {
        return root
            .child(
                el().absolute(0., 0.)
                    .w_full()
                    .h_full()
                    .fill(Color::BLACK.alpha(0.45))
                    .a11y_hidden(),
            )
            .child(sheet);
    }
    if s.page().is_some() {
        root.on_escape(|s: &mut State, tx| s.back(tx))
    } else {
        root
    }
}

/// Everything below the header. A new page comes from the side that it is on, and the old one goes at
/// once, so that the two never lie on each other.
fn travelling(s: &State, content: El) -> El {
    const WAY: f32 = 16.0;

    let from = match s.travel {
        Some(Travel::In) => Some(WAY),
        Some(Travel::Out) => Some(-WAY),
        None => None,
    };
    let enter = from.map_or_else(Transition::none, |x| {
        Transition::offset(x, 0.0).combined(Transition::opacity())
    });
    let speed = from.map_or(Anim::INSTANT, |_| theme().motion.page.into());
    col()
        .key(
            s.page()
                .map_or_else(|| "home".to_owned(), |page| format!("{page:?}")),
        )
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .animated_changes()
        .transition(Transition::asymmetric(enter, Transition::none()))
        .transition_motion(speed, Anim::INSTANT)
        .enter_in_instant()
        // What is on the page comes with it.
        .child(content.instant_changes().mount_whole())
}

/// The strip below the header opens and closes like a drawer, and the page follows its edge.
fn notice_slot(notice: Option<El>) -> El {
    let motion = &theme().motion;
    col()
        .key("notice-slot")
        .w_full()
        .animated_changes()
        .animated_height_auto(notice.is_some(), motion.notice)
        .children(notice.map(|notice| {
            notice
                .transition(Transition::offset(0.0, -8.0).combined(Transition::opacity()))
                .transition_motion(motion.notice, motion.notice)
        }))
}

fn title(s: &State, page: Page) -> String {
    match page {
        Page::Session(..) => "IP mode",
        Page::Countries => "Switch country",
        Page::Proxies => "Proxies",
        Page::Proxy(id) => s.source(id).map_or("Proxy", |source| &source.label),
        Page::Paste => "Paste a list",
        Page::Account => "Add account",
        Page::Pick(Pick::Account) => "Choose countries",
        Page::Pick(_) => "Choose a country",
        Page::Settings => "Settings",
        Page::Data => "Data",
        Page::ExitCheck => "Exit check",
        Page::Browser => "Browser extension",
        Page::Configuration => "Configuration file",
        Page::Service => "Background service",
        Page::Scope => "Separate windows",
        Page::Routes => "Open now",
        Page::OtherApp => "Other app",
        Page::About => "About",
    }
    .to_owned()
}

/// The brown bar at the top of every page. It moves the window where there is no title bar, and its
/// content starts to the right of the window's own buttons.
fn bar(s: &State, padding: f32, controls: f32) -> El {
    let t = theme();
    let bar = row()
        .key("header")
        .w_full()
        .h(t.size.header)
        .fill(t.header)
        .pl(padding.max(controls))
        .pr(t.space.s2)
        .items_center();
    if controls > 0.0 || s.draws_window_buttons {
        bar.window_drag()
    } else {
        bar
    }
}

/// The buttons at the end of the header where the window has none of its own. Closing leaves the tray
/// icon and the connection, as the button of a native title bar does.
fn window_buttons(s: &State) -> Option<El> {
    s.draws_window_buttons.then(|| {
        row()
            .key("window-buttons")
            .child(
                icon_button("minimize", "Minimize", &MINIMIZE)
                    .on_press(|_: &mut State, tx: &mut Tx| tx.minimize()),
            )
            .child(
                icon_button("close", "Close", &CLOSE)
                    .on_press(|_: &mut State, tx: &mut Tx| tx.close_window()),
            )
    })
}

fn header(s: &State, title: &str, controls: f32) -> El {
    let t = theme();
    let session = matches!(s.page(), Some(Page::Session(..)));
    let mut bar = bar(s, t.space.s2, controls);
    let mut heading = text(title.to_owned())
        .key("title")
        .role("heading")
        .level(1)
        .font(t.heading)
        .color(t.text)
        .truncate()
        .grow(1.0)
        .help_when_truncated(title.to_owned());
    if session {
        let left = controls.max(t.space.s2) + t.size.control;
        let right = t.space.s2
            + if s.draws_window_buttons {
                2. * t.size.control
            } else {
                0.
            };
        heading = heading
            .align(rune::Align::Center)
            .pl((right - left).max(0.))
            .pr((left - right).max(0.));
        bar = bar.gap(0.);
    } else {
        bar = bar.gap(t.space.s1);
    }
    bar.child(
        icon_button("back", "Back", &CHEVRON_LEFT)
            .on_press(|s: &mut State, tx: &mut Tx| s.back(tx)),
    )
    .child(heading)
    .children(window_buttons(s))
}

/// A button in the header.
fn icon_button(key: &'static str, label: &'static str, image: &'static Icon) -> El {
    let t = theme();
    el().key(key)
        .role("button")
        .label(label)
        // The picture alone does not say where the button leads.
        .help(label)
        .size(t.size.control, t.size.control)
        .center()
        .radius(t.radius.control)
        .hover_fill(t.header_hover)
        .press_scale(0.92)
        .press_motion(t.motion.press, t.motion.press)
        .child(icon(image, t.size.icon).color(t.text).a11y_hidden())
}

/// The scrolling part of a page.
fn body(children: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    col()
        .key("scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(t.space.s3)
        .pt(t.space.s3)
        .pb(t.space.s6)
        .gap(t.space.s2)
        .scroll(ScrollSpec::default())
        .scroll_margin(t.space.s4)
        .children(children)
}

/// The page's main button stays in view below the part that scrolls.
fn with_footer(page: El, footer: El) -> El {
    let t = theme();
    col()
        .key("with-footer")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(page)
        .child(
            footer
                .w_full()
                .padding(t.space.s3)
                .fill(t.page)
                .border_sides([t.border, 0.0, 0.0, 0.0], t.separator),
        )
}

/// The result of the last action. It stays above the part that scrolls, in view.
fn notice(s: &State) -> Option<El> {
    let t = theme();
    let notice = s.notice.as_ref()?;
    let (image, color, role) = if notice.is_error {
        (&ALERT, t.danger_indicator, "alert")
    } else {
        (&CHECK, t.success_text, "status")
    };
    Some(strip(image, color, &notice.text).role(role))
}

/// One sentence across the window, below the header.
fn strip(image: &'static Icon, color: Color, sentence: &str) -> El {
    let t = theme();
    row()
        .key("notice")
        .w_full()
        .px(t.space.s4)
        .py(10.0)
        .gap(10.0)
        .items_start()
        .fill(t.sunken)
        .child(icon(image, 16.0).color(color).mt(1.0).a11y_hidden())
        .child(
            paragraph(sentence, t.label, t.text)
                .shrink()
                .selectable(true),
        )
}

/// Text that wraps at the width of its parent. Rune keeps text on one line otherwise.
fn paragraph(content: impl Into<String>, style: TextStyle, color: Color) -> El {
    text(content.into())
        .font(style)
        .color(color)
        .wrap_anywhere()
        .w_full()
}

/// A small explanation below a control or a heading.
fn hint(content: impl Into<String>) -> El {
    paragraph(content, theme().caption, theme().text_secondary)
}

/// A sentence in place of content, such as an empty list.
fn remark(content: impl Into<String>) -> El {
    paragraph(content, theme().label, theme().text_secondary)
}

fn section(title: &str) -> El {
    let t = theme();
    paragraph(title, t.strong, t.text)
        .role("heading")
        .level(2)
        .pt(t.space.s3)
}

/// A block of page content that belongs together.
fn block(key: &'static str) -> El {
    col().key(key).w_full().gap(theme().space.s2)
}

/// Rows in one rounded surface. The page shows through the gaps as hairlines.
///
/// It needs a key. Rune counts elements without one, so a sentence that comes in above would make
/// this another group, and a row in it would lose the keyboard focus.
fn group(key: &'static str, rows: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    col()
        .key(key)
        .w_full()
        .gap(t.border)
        .radius(t.radius.surface)
        .clip_rounded(t.radius.surface)
        .children(rows)
}

/// A box that is not a control, for output and examples.
fn sunken(key: &'static str) -> El {
    let t = theme();
    col()
        .key(key)
        .w_full()
        .padding(t.space.s3)
        .gap(t.space.s1)
        .radius(t.radius.surface)
        .fill(t.sunken)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Primary,
    Connect,
    Danger,
    Secondary,
}

impl Kind {
    fn colors(self) -> ButtonColors {
        let t = theme();
        match self {
            Self::Primary => t.primary,
            Self::Connect => t.connect,
            Self::Danger => t.danger,
            Self::Secondary => t.secondary,
        }
    }
}

/// The shape and the fills of a button, without a word in it.
fn button_frame(key: &str, label: &str, kind: Kind, enabled: bool) -> El {
    let t = theme();
    let frame = row()
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .min_h(t.size.control)
        .center()
        .radius(t.radius.control);
    if !enabled {
        return frame.fill(t.surface).disabled(true);
    }
    let colors = kind.colors();
    let frame = frame
        .fill(colors.bg)
        .hover_fill(colors.hover)
        .press_fill(colors.active)
        .press_scale(0.97)
        .press_motion(t.motion.press, t.motion.press);
    if kind == Kind::Secondary {
        frame.border(t.border, t.highlight)
    } else {
        frame
    }
}

fn button_text(label: &str, kind: Kind, enabled: bool) -> El {
    let t = theme();
    text(label.to_owned())
        .font(t.button)
        .color(if enabled {
            kind.colors().text
        } else {
            t.text_disabled
        })
        .wrap()
        .align(rune::Align::Center)
        .shrink()
        .a11y_hidden()
}

fn button(key: &str, label: &str, kind: Kind, enabled: bool) -> El {
    let t = theme();
    button_frame(key, label, kind, enabled)
        .px(t.space.s4)
        .py(t.space.s2)
        .gap(t.space.s2)
        .child(button_text(label, kind, enabled))
}

/// A button that takes something away. Its question comes after the press.
fn remove_button(key: &str, label: &str, enabled: bool) -> El {
    let t = theme();
    let color = if enabled {
        t.text_secondary
    } else {
        t.text_disabled
    };
    button_frame(key, label, Kind::Secondary, enabled)
        .px(t.space.s4)
        .gap(t.space.s2)
        .child(icon(&TRASH, 18.0).color(color).a11y_hidden())
        .child(button_text(label, Kind::Secondary, enabled))
}

/// The frame of every full-width row that can be pressed.
fn pressable(key: impl Into<String>, role: &'static str) -> El {
    let t = theme();
    inset_ring(
        row()
            .key(key.into())
            .role(role)
            .w_full()
            .min_h(t.size.row)
            .px(t.space.s4)
            .gap(t.space.s3)
            .items_center()
            .fill(t.raised)
            .hover_fill(t.raised_hover),
    )
}

/// The focus ring of a row. A group cuts off what is outside its rounded edge, so the ring lies
/// inside the row and follows the same corners.
fn inset_ring(control: El) -> El {
    let t = theme();
    control
        .focus_ring(t.focus_width, -t.focus_width, t.focus)
        .focus_ring_radius(t.radius.surface)
}

/// Turns an icon for as long as its work runs.
fn turning(icon: El, is_running: bool) -> El {
    let motion = &theme().motion;
    if is_running {
        icon.looping(LoopSpec::rotation(motion.sweep).fps(motion.waiting_rate))
    } else {
        icon
    }
}

/// The mark in a button while a proxy is checked.
fn checking(is_running: bool) -> Option<El> {
    let color = theme().text_disabled;
    is_running.then(|| {
        turning(icon(&REFRESH, 16.0), true)
            .color(color)
            .a11y_hidden()
    })
}

/// The arrow of a row that opens a page.
fn arrow() -> El {
    icon(&CHEVRON_RIGHT, 16.0)
        .color(theme().text_tertiary)
        .a11y_hidden()
}

/// What a check found that a proxy carries. The words say it, and the icon and its colour only
/// repeat it.
fn carries(report: &ProbeReport) -> El {
    let t = theme();
    row()
        .w_full()
        .flex_wrap()
        .gap(6.0)
        .children(capabilities(report).map(|(label, outcome)| {
            let mark = match outcome {
                Outcome::Good => icon(&CHECK, 14.0).color(t.success_text),
                Outcome::Bad => icon(&ALERT, 14.0).color(t.warning_text),
                Outcome::Untested => ring(),
            };
            row()
                .h(24.0)
                .px(t.space.s2)
                .gap(t.space.s1)
                .items_center()
                .radius(6.0)
                .fill(t.surface_hover)
                .child(mark.a11y_hidden())
                .child(text(label).font(t.caption).color(t.text))
        }))
}

/// The mark for something that no check has looked at.
fn ring() -> El {
    el().size(8.0, 8.0)
        .radius(4.0)
        .border(1.5, theme().text_tertiary)
}

/// Opens a page in the browser. If that fails, the user still gets the address.
fn web_link(key: &'static str, label: &str, style: TextStyle, url: String) -> El {
    let t = theme();
    row()
        .key(key)
        .role("link")
        .label(label.to_owned())
        .min_h(24.0)
        .gap(6.0)
        .items_center()
        .self_start()
        .radius(t.radius.control)
        .on_press(move |s: &mut State, tx: &mut Tx| s.visit(&url, tx))
        .child(
            text(label.to_owned())
                .font(style)
                .color(t.accent_text)
                .a11y_hidden(),
        )
        .child(icon(&EXTERNAL, 14.0).color(t.accent_text).a11y_hidden())
}

/// A row that opens a page. The value is what is chosen now, and can be empty.
fn link_row(key: &str, label: &str, value: &str) -> El {
    let t = theme();
    let name = if value.is_empty() {
        label.to_owned()
    } else {
        format!("{label}: {value}")
    };
    pressable(key, "button")
        .label(name)
        .child(
            text(label.to_owned())
                .font(t.strong)
                .color(t.text)
                .a11y_hidden(),
        )
        .child(
            text(value.to_owned())
                .font(t.label)
                .color(t.text_secondary)
                .align(rune::Align::End)
                .truncate()
                .help_when_truncated(value.to_owned())
                .grow(1.0)
                .a11y_hidden(),
        )
        .child(arrow())
}

/// The name of a setting and the text that explains it.
fn explained(label: &str, about: &[&str], enabled: bool) -> El {
    let t = theme();
    let color = if enabled { t.text } else { t.text_disabled };
    col()
        .grow(1.0)
        .shrink()
        .gap(2.0)
        .child(paragraph(label, t.strong, color))
        .children(about.iter().map(|about| hint(*about)))
        .a11y_hidden()
}

/// A switch with its explanation. Pressing anywhere on the row flips it.
fn switch(key: &str, label: &str, about: &[&str], on: bool, enabled: bool) -> El {
    let t = theme();
    let track = if on && enabled {
        t.success_solid
    } else {
        t.sunken
    };
    let knob = if enabled { t.text } else { t.text_disabled };
    pressable(key, "switch")
        .label(label.to_owned())
        .description(about.join(" "))
        .checked(on)
        .disabled(!enabled)
        .py(t.space.s3)
        .items_start()
        .child(explained(label, about, enabled))
        .child(
            row()
                .size(40.0, 24.0)
                .items_center()
                .radius(12.0)
                .fill(track)
                .border(t.border, t.edge)
                .child(
                    el().size(16.0, 16.0)
                        .radius(8.0)
                        .fill(knob)
                        // 4 from every edge. The border does not take room.
                        .ml(if on { 20.0 } else { 4.0 }),
                )
                // The track is 4 higher than a line of the name, and the row aligns their tops.
                .mt(-2.0)
                .a11y_hidden(),
        )
}

/// The mark of a choice where only one can be on.
fn radio_mark(chosen: bool) -> El {
    let t = theme();
    let mark = el().size(20.0, 20.0).radius(10.0).center().a11y_hidden();
    if chosen {
        mark.border(2.0, t.accent_text)
            .child(el().size(10.0, 10.0).radius(5.0).fill(t.accent_text))
    } else {
        mark.border(t.border, t.edge)
    }
}

/// One of a group of choices. `about` can be empty.
fn radio(key: &str, label: &str, about: &str, chosen: bool) -> El {
    let t = theme();
    let explanation: &[&str] = if about.is_empty() { &[] } else { &[about] };
    let row = pressable(key, "radio")
        .label(label.to_owned())
        .description(about.to_owned())
        .checked(chosen)
        .py(t.space.s3);
    // Beside an explanation, the mark belongs to the name. A name alone is in the middle.
    let row = if about.is_empty() {
        row
    } else {
        row.items_start()
    };
    row.child(explained(label, explanation, true))
        .child(radio_mark(chosen))
}

/// A row of short choices. `choose` gets the index of the pressed one.
fn segments(
    key: &'static str,
    label: &str,
    options: &[impl AsRef<str>],
    chosen: Option<usize>,
    choose: impl Fn(&mut State, usize) + Clone + 'static,
) -> El {
    let t = theme();
    let mut group = row()
        .key(key)
        .role("radiogroup")
        .label(label.to_owned())
        .w_full()
        .min_h(t.size.control)
        .padding(2.0)
        .gap(2.0)
        .radius(t.radius.control)
        .fill(t.sunken)
        .border(t.border, t.edge)
        .focus_group();
    for (index, option) in options.iter().map(AsRef::as_ref).enumerate() {
        let is_chosen = chosen == Some(index);
        let choose = choose.clone();
        group = group.child(
            row()
                .key(format!("{key}-{index}"))
                .role("radio")
                .label(option.to_owned())
                .checked(is_chosen)
                .grow(1.0)
                .min_h(34.0)
                .px(t.space.s1)
                .gap(t.space.s1)
                .center()
                .radius(5.0)
                .fill(if is_chosen {
                    t.secondary.bg
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(if is_chosen {
                    t.secondary.bg
                } else {
                    t.surface_hover
                })
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    tx.instant();
                    choose(s, index);
                })
                // The fill of the chosen one is less than 3:1 against the others, so a mark tells
                // it apart as well.
                .children(is_chosen.then(|| {
                    el().absolute_frac(0.5, 1.0)
                        .offset(-6., -5.)
                        .size(12., 2.)
                        .radius(1.)
                        .fill(t.accent_text)
                        .a11y_hidden()
                }))
                .child(
                    text(option.to_owned())
                        .font(t.label)
                        .color(if is_chosen { t.text } else { t.text_secondary })
                        .a11y_hidden(),
                ),
        );
    }
    group
}

/// The box of an input. One line of text and the padding of the input make it as high as a button.
fn input_box(content: El, has_error: bool) -> El {
    let t = theme();
    content
        .w_full()
        .px(t.space.s3)
        .radius(t.radius.control)
        .fill(t.sunken)
        .border(
            t.border,
            if has_error {
                t.danger_indicator
            } else {
                t.edge
            },
        )
        .focus_within_ring(t.focus_width, 0.0, t.focus)
}

/// The search above a list of countries. It does not scroll with the list.
fn search(s: &State) -> El {
    let t = theme();
    let input = text_input(&s.search, t.body)
        .single_line()
        .spellcheck(false)
        .on_edit(|s: &mut State| -> &mut TextEdit { &mut s.search })
        .key("search")
        .label("Search countries")
        .placeholder("Sweden or SE", t.text_tertiary)
        .caret(t.text, t.selection)
        .color(t.text)
        .grow(1.0)
        .py(10.0);
    col()
        .w_full()
        .px(t.space.s3)
        .pt(t.space.s3)
        .child(input_box(
            row()
                .key("search-box")
                .gap(t.space.s2)
                .items_center()
                .child(icon(&SEARCH, 16.0).color(t.text_tertiary).a11y_hidden())
                .child(input),
            false,
        ))
}

/// A labelled text field for one line.
struct FieldSpec<'a> {
    key: &'static str,
    label: &'a str,
    placeholder: &'a str,
    error: Option<&'a str>,
}

fn field(
    spec: FieldSpec<'_>,
    edit: &TextEdit,
    lens: impl for<'a> Fn(&'a mut State) -> &'a mut TextEdit + 'static,
) -> El {
    let input = text_input(edit, theme().body)
        .single_line()
        .spellcheck(false)
        .on_edit(lens);
    framed(spec, input)
}

/// The label above, the box around the input, and the error below.
fn framed(spec: FieldSpec<'_>, input: El) -> El {
    let t = theme();
    let error_key = format!("{}-error", spec.key);
    let mut input = input_box(
        input
            .key(spec.key)
            .label(spec.label.to_owned())
            .placeholder(spec.placeholder.to_owned(), t.text_tertiary)
            .caret(t.text, t.selection)
            .color(t.text)
            .py(10.0),
        spec.error.is_some(),
    );
    if spec.error.is_some() {
        input = input.invalid(true).described_by(error_key.clone());
    }
    let mut frame = col()
        .key(format!("{}-field", spec.key))
        .w_full()
        .gap(6.0)
        .child(
            text(spec.label.to_owned())
                .font(t.label)
                .color(t.text_secondary)
                .a11y_hidden(),
        )
        .child(input);
    if let Some(error) = spec.error {
        frame = frame.child(
            paragraph(error, t.caption, t.danger_text)
                .key(error_key)
                .live_region(LiveRegion::Assertive),
        );
    }
    frame
}

/// Makes `view` the question before something that is hard to undo. It needs a text with the key
/// "confirm-about" and the buttons from [`answers`].
fn asking(view: El, yes: &str) -> El {
    view.role("alertdialog")
        .label(yes.to_owned())
        .described_by("confirm-about")
        .on_escape(|s: &mut State, tx: &mut Tx| {
            tx.instant();
            s.confirm = None;
        })
}

fn answers(yes: &str, no: &str) -> [El; 2] {
    [
        button("confirm-yes", yes, Kind::Danger, true)
            .on_press(|s: &mut State, tx: &mut Tx| s.confirm(tx)),
        button("confirm-no", no, Kind::Secondary, true).on_press(|s: &mut State, tx: &mut Tx| {
            tx.instant();
            s.confirm = None;
        }),
    ]
}

/// A question inside a page: what happens, then both answers.
fn question(about: &str, yes: &str, no: &str) -> El {
    let t = theme();
    let card = col()
        .key("confirm")
        .w_full()
        .padding(t.space.s4)
        .gap(t.space.s2)
        .radius(t.radius.surface)
        .fill(t.raised);
    asking(card, yes)
        .child(
            paragraph(about, t.label, t.text)
                .key("confirm-about")
                .pb(t.space.s2),
        )
        .children(answers(yes, no))
}

#[cfg(test)]
mod tests;
