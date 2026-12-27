//! The paste form. `ekorre-core` reads the lines, so the window, the CLI and the daemon agree on
//! every one of them. This module only counts and orders the results and applies the user's choice
//! for a line that reads in two ways.

use ekorre_core::{
    CountryCode, ImportError, ImportOutcome, ImportRow, ParsedOutcome, ParsedRow, ProviderTemplate,
    Scheme, Secret, UpstreamProxy, format_endpoint,
    ipc::{Client, ClientError},
    parse_list, sentence,
};
use rune::TextEdit;

/// The most rows to draw. Problems come first, so a long list never hides one behind good rows.
pub const SHOWN_ROWS: usize = 100;

pub const SCHEMES: [Scheme; 4] = [Scheme::Http, Scheme::Https, Scheme::Socks4, Scheme::Socks5];

/// "HTTP", as the user knows it.
pub fn scheme_name(scheme: Scheme) -> String {
    scheme.as_str().to_uppercase()
}

/// The way to a proxy without its login, as every list shows it.
pub fn endpoint(proxy: &UpstreamProxy) -> String {
    format_endpoint(&proxy.host, proxy.port)
}

pub struct ImportForm {
    pub text: TextEdit,
    /// For lines that name no scheme.
    pub scheme: Scheme,
    /// The country to ask for where [`Self::asks_for_country`]. For any other proxy it only says
    /// where that proxy is.
    pub country: Option<CountryCode>,
    /// What core reads in `text`. It holds the passwords, and [`describe`] leaves them out. Call
    /// [`Self::refresh`] after each change.
    rows: Vec<ParsedRow>,
}

impl Default for ImportForm {
    fn default() -> Self {
        Self {
            text: TextEdit::default(),
            scheme: Scheme::Http,
            country: None,
            rows: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub ready: usize,
    pub unclear: usize,
    pub wrong: usize,
}

impl ImportForm {
    pub fn refresh(&mut self) {
        self.rows = parse_list(&self.text.text, self.scheme);
    }

    pub fn counts(&self) -> Counts {
        let mut counts = Counts::default();
        for row in &self.rows {
            match row.outcome {
                ParsedOutcome::Parsed(_) => counts.ready += 1,
                ParsedOutcome::Ambiguous { .. } => counts.unclear += 1,
                ParsedOutcome::Invalid { .. } => counts.wrong += 1,
            }
        }
        counts
    }

    /// Whether Ekorre can ask for any country through every proxy in the list.
    pub fn asks_for_country(&self) -> bool {
        let mut ready = self.ready().peekable();
        ready.peek().is_some() && ready.all(UpstreamProxy::asks_for_country)
    }

    /// Every proxy that a line reads as in exactly one way.
    fn ready(&self) -> impl Iterator<Item = &UpstreamProxy> {
        self.rows.iter().filter_map(|row| match &row.outcome {
            ParsedOutcome::Parsed(proxy) => Some(proxy),
            ParsedOutcome::Ambiguous { .. } | ParsedOutcome::Invalid { .. } => None,
        })
    }

    /// The first line whose country the provider will pick, and which of `presets` that provider is.
    /// The country of this form cannot change where such a line comes out.
    pub fn random_country(&self, presets: &[ProviderTemplate]) -> Option<(usize, &UpstreamProxy)> {
        self.ready().find_map(|proxy| {
            let is_its = |preset: &ProviderTemplate| preset.picks_country_for(proxy);
            Some((presets.iter().position(is_its)?, proxy))
        })
    }

    /// The rows to draw, those that need the user first, and how many are left out.
    pub fn preview(&self) -> (Vec<&ParsedRow>, usize) {
        let (ready, problems): (Vec<_>, Vec<_>) = self
            .rows
            .iter()
            .partition(|row| matches!(row.outcome, ParsedOutcome::Parsed(_)));
        let shown: Vec<_> = problems.into_iter().chain(ready).take(SHOWN_ROWS).collect();
        let hidden = self.rows.len() - shown.len();
        (shown, hidden)
    }

    /// Rewrites a line that reads in two ways as the reading that the user picked, which is one of
    /// those in its row.
    pub fn choose(&mut self, line: u32, reading: usize) {
        let row = self.rows.iter().find(|row| row.line == line);
        let Some(ParsedOutcome::Ambiguous { readings }) = row.map(|row| &row.outcome) else {
            return;
        };
        let Some(proxy) = readings.get(reading) else {
            return;
        };
        let clear = proxy.to_uri();
        let lines: Vec<&str> = (1..)
            .zip(self.text.text.lines())
            .map(|(number, text)| if number == line { &clear } else { text })
            .collect();
        let text = lines.join("\n");
        self.text.replace_text(text);
        self.refresh();
    }

    /// Saves every line that reads in exactly one way.
    pub fn request(
        &self,
    ) -> impl FnOnce(&Client) -> Result<Vec<ImportRow>, ClientError> + Send + use<> {
        let text = Secret::new(self.text.text.clone());
        let (scheme, country) = (self.scheme, self.country);
        move |client| client.import(text, scheme, country, false)
    }

    /// Drops the lines that the daemon saved, so that only those that still need work remain. The
    /// list holds passwords, and `replace_text` wipes the old text and its undo history.
    pub fn keep_unsaved(&mut self, saved: &[ImportRow]) {
        let is_saved = |number: usize| {
            saved.iter().any(|row| {
                row.line as usize == number
                    && matches!(
                        row.outcome,
                        ImportOutcome::Parsed { .. }
                            | ImportOutcome::Invalid {
                                reason: ImportError::Duplicate,
                            }
                    )
            })
        };
        let rest: Vec<&str> = (1..)
            .zip(self.text.text.lines())
            .filter(|(number, _)| !is_saved(*number))
            .map(|(_, line)| line)
            .collect();
        let rest = rest.join("\n");
        self.text.replace_text(rest);
        self.refresh();
        if self.rows.is_empty() {
            self.text.replace_text(String::new());
            self.country = None;
        }
    }
}

/// One preview row in words: what it is, and for a problem, what is wrong with it. Never a password.
pub fn describe(row: &ParsedRow) -> (String, String) {
    match &row.outcome {
        ParsedOutcome::Parsed(proxy) => {
            let login = match &proxy.credentials {
                None => "no login".to_owned(),
                Some(login) if login.password.expose().is_empty() => {
                    format!("{}, no password", login.username)
                }
                Some(login) => format!("{}, with a password", login.username),
            };
            (
                endpoint(proxy),
                format!("{}, {login}", scheme_name(proxy.scheme)),
            )
        }
        ParsedOutcome::Ambiguous { .. } => (
            format!("Line {}", row.line),
            "This line is ambiguous. Choose the proxy address:".to_owned(),
        ),
        ParsedOutcome::Invalid {
            reason: ImportError::MissingPort,
        } => (
            format!("Line {}", row.line),
            "The port is missing. Check your provider's proxy address for the port number."
                .to_owned(),
        ),
        ParsedOutcome::Invalid { reason } => {
            (format!("Line {}", row.line), sentence(&reason.to_string()))
        }
    }
}

/// "3 ready, 1 to choose, 2 skipped".
pub fn summary(counts: Counts) -> String {
    let parts: Vec<String> = [
        (counts.ready, "ready"),
        (counts.unclear, "to choose"),
        (counts.wrong, "skipped"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, word)| format!("{count} {word}"))
    .collect();
    parts.join(", ")
}

pub fn proxies(count: usize) -> String {
    match count {
        1 => "1 proxy".to_owned(),
        _ => format!("{count} proxies"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(text: &str) -> ImportForm {
        let mut form = ImportForm {
            text: TextEdit::new(text),
            ..ImportForm::default()
        };
        form.refresh();
        form
    }

    #[test]
    fn the_preview_counts_each_kind_and_names_the_exact_line() {
        let form = form(
            "# my list\n\
             203.0.113.7:8080:alice:s3cret\n\
             \n\
             203.0.113.8\n\
             proxy.example.com:8080:alice:12345\n\
             ftp://203.0.113.9:21",
        );
        let counts = form.counts();
        assert_eq!(
            counts,
            Counts {
                ready: 1,
                unclear: 1,
                wrong: 2
            }
        );
        assert_eq!(summary(counts), "1 ready, 1 to choose, 2 skipped");

        let (rows, hidden) = form.preview();
        assert_eq!(hidden, 0);
        let described: Vec<_> = rows.iter().map(|row| describe(row)).collect();
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(
            described,
            [
                pair(
                    "Line 4",
                    "The port is missing. Check your provider's proxy address for the port number."
                ),
                pair(
                    "Line 5",
                    "This line is ambiguous. Choose the proxy address:"
                ),
                pair("Line 6", "Use http, https, socks4 or socks5."),
                pair("203.0.113.7:8080", "HTTP, alice, with a password"),
            ]
        );
    }

    #[test]
    fn the_preview_never_shows_a_password() {
        let form = form(
            "203.0.113.7:8080:alice:s3cret\nproxy.example.com:8080:s3cret:12345\n\
             http://alice:s3cret%@203.0.113.7:80",
        );
        assert_eq!(form.rows.len(), 3);
        for row in &form.rows {
            assert!(!format!("{:?} {row:?}", describe(row)).contains("s3cret"));
        }
    }

    #[test]
    fn a_long_list_shows_its_problems_first() {
        let mut text: String = (1..=300)
            .map(|port| format!("203.0.113.7:{port}\n"))
            .collect();
        text.push_str("nonsense");
        let form = form(&text);
        let (rows, hidden) = form.preview();
        assert_eq!(rows.len(), SHOWN_ROWS);
        assert_eq!(hidden, 201);
        assert_eq!(
            rows[0].outcome,
            ParsedOutcome::Invalid {
                reason: ImportError::MissingPort
            }
        );
    }

    /// Every unclear line in the shared fixtures, resolved both ways.
    #[test]
    fn the_user_can_settle_every_unclear_line_and_nothing_else_does() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../../../fixtures/import-cases.json")).unwrap();
        let mut settled = 0;
        for case in cases.as_array().unwrap() {
            let input = case["input"].as_str().unwrap();
            let scheme: Scheme = serde_json::from_value(case["default_scheme"].clone()).unwrap();
            for expected in case["expected"].as_array().unwrap() {
                let Some(readings) = expected["outcome"]["readings"].as_array() else {
                    continue;
                };
                let line = u32::try_from(expected["line"].as_u64().unwrap()).unwrap();
                for (index, reading) in readings.iter().enumerate() {
                    let mut form = form(input);
                    form.scheme = scheme;
                    form.refresh();
                    assert_eq!(form.counts().unclear, 1, "{input}");
                    let row = form.rows.iter().find(|row| row.line == line).unwrap();
                    let ParsedOutcome::Ambiguous { readings } = &row.outcome else {
                        panic!("{input} is clear")
                    };
                    let picked = readings[index].clone();
                    form.choose(line, index);
                    // The line now reads as that proxy, login and all, and in no other way.
                    let row = form.rows.iter().find(|row| row.line == line).unwrap();
                    assert_eq!(row.outcome, ParsedOutcome::Parsed(picked), "{input}");
                    assert_eq!(form.counts().unclear, 0, "{input} as {reading}");
                    settled += 1;
                }
            }
        }
        assert!(settled >= 8, "only {settled} readings in the fixtures");
    }

    #[test]
    fn a_choice_keeps_the_login_of_its_reading() {
        let mut first = form("proxy.example.com:8080:alice:p@203.0.113.7:3128");
        first.choose(1, 0);
        assert_eq!(
            first.text.text,
            "http://alice:p%40203.0.113.7%3A3128@proxy.example.com:8080"
        );

        let mut second = form("proxy.example.com:8080:alice:p@203.0.113.7:3128");
        second.choose(1, 1);
        assert_eq!(
            second.text.text,
            "http://proxy.example.com:8080%3Aalice%3Ap@203.0.113.7:3128"
        );
    }

    #[test]
    fn a_choice_that_is_not_one_of_the_readings_changes_nothing() {
        let text = "proxy.example.com:8080:alice:12345";
        let mut form = form(text);
        for (line, reading) in [(1, 2), (2, 0)] {
            form.choose(line, reading);
            assert_eq!(form.text.text, text);
        }
    }

    fn saved(form: &ImportForm) -> Vec<ImportRow> {
        form.rows.iter().map(ImportRow::from).collect()
    }

    #[test]
    fn saved_lines_are_forgotten() {
        let mut form = form("# mine\n203.0.113.7:8080:alice:s3cret\n203.0.113.8");
        form.country = Some("SE".parse().unwrap());
        form.keep_unsaved(&saved(&form));
        assert_eq!(form.text.text, "# mine\n203.0.113.8");
        assert_eq!(form.counts().wrong, 1);

        form.text = TextEdit::new("# mine\n203.0.113.8:80");
        form.refresh();
        form.keep_unsaved(&saved(&form));
        assert!(form.text.text.is_empty());
        assert_eq!(form.country, None);
        assert_eq!(form.counts(), Counts::default());
    }

    #[test]
    fn duplicate_lines_are_also_dropped_by_keep_unsaved() {
        let mut form = form("203.0.113.7:8080:alice:s3cret\n203.0.113.8");
        let rows = vec![
            ImportRow {
                line: 1,
                outcome: ImportOutcome::Invalid {
                    reason: ImportError::Duplicate,
                },
            },
            ImportRow {
                line: 2,
                outcome: ImportOutcome::Invalid {
                    reason: ImportError::MissingPort,
                },
            },
        ];
        form.keep_unsaved(&rows);
        assert_eq!(form.text.text, "203.0.113.8");
        assert_eq!(form.counts().ready, 0);
        assert_eq!(form.counts().wrong, 1);
    }
}
