//! The form for a provider account. Every provider comes from the presets in `ekorre-core` or from
//! the user's own template. Core checks both in the same way.

use std::collections::{BTreeMap, BTreeSet};

use ekorre_core::{
    AccountSpec, CountryCode, EndpointTemplate, ProviderTemplate, Scheme, Secret, SessionMode,
    SessionToken, ipc::NewAccount, provider_presets, sentence,
};
use rune::{SecretInput, TextEdit};

use crate::import::{SCHEMES, endpoint};

pub struct AccountForm {
    pub presets: Vec<ProviderTemplate>,
    /// Into `presets`. `None` is the user's own template.
    pub preset: Option<usize>,
    pub custom: CustomTemplate,
    pub scheme: Scheme,
    pub username: TextEdit,
    pub password: SecretInput,
    pub port: TextEdit,
    pub countries: BTreeSet<CountryCode>,
    pub session: SessionMode,
}

/// The fields of the user's own template. Core needs the rotating form in every template, so the
/// sticky form comes on top of it.
pub struct CustomTemplate {
    pub name: TextEdit,
    pub rotating: CustomForm,
    pub sticky: CustomForm,
}

impl CustomTemplate {
    fn has_control_chars(&self, include_sticky: bool) -> bool {
        let form_has_control = |form: &CustomForm| {
            [
                &form.endpoint.text,
                &form.username.text,
                &form.password.text,
            ]
            .into_iter()
            .any(|text| text.chars().any(char::is_control))
        };
        self.name.text.chars().any(char::is_control)
            || form_has_control(&self.rotating)
            || (include_sticky && form_has_control(&self.sticky))
    }
}

pub struct CustomForm {
    pub endpoint: TextEdit,
    pub username: TextEdit,
    pub password: TextEdit,
}

impl CustomForm {
    fn new(endpoint: &str, username: &str, password: &str) -> Self {
        Self {
            endpoint: TextEdit::new(endpoint),
            username: TextEdit::new(username),
            password: TextEdit::new(password),
        }
    }

    fn template(&self) -> EndpointTemplate {
        let text = |field: &TextEdit| field.text.trim().to_owned();
        EndpointTemplate {
            endpoint: text(&self.endpoint),
            // The user's own template has one scheme only.
            scheme_endpoints: BTreeMap::new(),
            username: text(&self.username),
            password: text(&self.password),
        }
    }
}

impl Default for AccountForm {
    fn default() -> Self {
        Self {
            presets: provider_presets(),
            preset: Some(0),
            custom: CustomTemplate {
                name: TextEdit::default(),
                rotating: CustomForm::new("", "{username}-country-{country}", "{password}"),
                sticky: CustomForm::new(
                    "",
                    "{username}-country-{country}-session-{session}",
                    "{password}",
                ),
            },
            scheme: Scheme::Http,
            username: TextEdit::default(),
            password: SecretInput::empty(),
            port: TextEdit::default(),
            countries: BTreeSet::new(),
            session: SessionMode::Rotating,
        }
    }
}

impl AccountForm {
    /// Starts over with what a single proxy of this provider says about the account behind it.
    /// `password` is empty for a saved proxy, because the daemon never gives one out.
    pub fn start_from(
        &mut self,
        preset: usize,
        scheme: Scheme,
        username: &str,
        password: &str,
        country: Option<CountryCode>,
    ) {
        self.clear();
        self.scheme = scheme;
        self.choose_preset(Some(preset));
        let provider = &self.presets[preset];
        self.username = TextEdit::new(provider.plain_username(username));
        self.password = SecretInput::new(provider.plain_password(password).to_owned());
        self.countries.extend(country);
    }

    pub fn choose_preset(&mut self, preset: Option<usize>) {
        self.preset = preset;
        // Keep the user's choices where the new provider allows them.
        let schemes = self.schemes();
        if !schemes.contains(&self.scheme) {
            self.scheme = schemes[0];
        }
        if !self.has_sticky() {
            self.session = SessionMode::Rotating;
        }
    }

    pub fn schemes(&self) -> Vec<Scheme> {
        match self.preset {
            Some(index) => self.presets[index].schemes.clone(),
            None => SCHEMES.to_vec(),
        }
    }

    pub fn has_sticky(&self) -> bool {
        self.preset
            .is_none_or(|index| self.presets[index].sticky.is_some())
    }

    pub fn template(&self) -> ProviderTemplate {
        if let Some(index) = self.preset {
            return self.presets[index].clone();
        }
        let sticky = self.session == SessionMode::Sticky;
        ProviderTemplate {
            id: "custom".to_owned(),
            name: self.custom.name.text.trim().to_owned(),
            schemes: vec![self.scheme],
            rotating: self.custom.rotating.template(),
            sticky: sticky.then(|| self.custom.sticky.template()),
            documented_ports: Vec::new(),
            docs_url: None,
        }
    }

    /// The account to send, or the first thing that is wrong with the form. A field that the template
    /// has no use for is not on screen, so it is neither asked for nor sent.
    pub fn build(&self) -> Result<NewAccount, String> {
        if self.preset.is_none()
            && self
                .custom
                .has_control_chars(self.session == SessionMode::Sticky)
        {
            return Err("Template fields cannot contain control characters.".to_owned());
        }
        let template = self.template();
        if template.name.is_empty() {
            return Err("Enter a provider name.".to_owned());
        }
        let needs_username = template.uses_username();
        let needs_password = template.uses_password();
        if needs_username && self.username.text.chars().any(char::is_control) {
            return Err("The username cannot contain control characters.".to_owned());
        }
        let username = self.username.text.trim();
        if needs_username && username.is_empty() {
            return Err("Enter the username.".to_owned());
        }
        if needs_password && self.password.is_empty() {
            return Err("Enter the password.".to_owned());
        }
        if needs_password
            && self
                .password
                .expose_secret(|text| text.chars().any(char::is_control))
        {
            return Err("The password cannot contain control characters.".to_owned());
        }
        let username = if needs_username { username } else { "" };
        let spec = self.spec(template, username.to_owned())?;
        spec.validate()
            .map_err(|error| sentence(&error.to_string()))?;
        let password = if needs_password {
            self.password.expose_secret(|text| Secret::new(text))
        } else {
            Secret::new("")
        };
        Ok(NewAccount { spec, password })
    }

    /// What Ekorre will send to the proxy, to compare with the provider's own instructions: the
    /// endpoint of the chosen scheme and the login. The password stays out of it.
    pub fn example(&self) -> Option<String> {
        let username = match self.username.text.trim() {
            "" => "USERNAME",
            name => name,
        };
        let spec = self.spec(self.template(), username.to_owned()).ok()?;
        let country = *spec.countries.first()?;
        let session: SessionToken = "12345678".parse().expect("eight digits");
        let proxy = spec
            .resolve(country, &session, &Secret::new("PASSWORD"))
            .ok()?;
        let endpoint = endpoint(&proxy);
        Some(match proxy.credentials {
            Some(login) => format!("{endpoint} as {}", login.username),
            None => format!("{endpoint}, no login"),
        })
    }

    fn spec(&self, template: ProviderTemplate, username: String) -> Result<AccountSpec, String> {
        let port = match self.port.text.trim() {
            _ if !template.uses_port() => None,
            "" => return Err("Enter the port.".to_owned()),
            text => match text.parse() {
                Ok(0) | Err(_) => {
                    return Err("The port must be a number from 1 to 65535.".to_owned());
                }
                Ok(port) => Some(port),
            },
        };
        Ok(AccountSpec {
            template,
            scheme: self.scheme,
            username,
            port,
            countries: self.countries.iter().copied().collect(),
            session: self.session,
        })
    }

    /// After saving. The password goes first, and the rest would only invite a second copy.
    pub fn clear(&mut self) {
        self.password.clear_and_hide();
        *self = Self::default();
    }
}

/// Which placeholders a template may use, and what they become.
pub const PLACEHOLDERS: [(&str, &str); 6] = [
    ("{username}", "account username"),
    ("{password}", "account password"),
    ("{country}", "se"),
    ("{country_upper}", "SE"),
    ("{session}", "8-digit sticky session token"),
    ("{port}", "account port"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(preset: Option<usize>) -> AccountForm {
        let mut form = AccountForm::default();
        form.choose_preset(preset);
        form.username = TextEdit::new("alice");
        form.password = SecretInput::new("s3cret".to_owned());
        form.countries.insert("SE".parse().unwrap());
        form
    }

    fn custom() -> AccountForm {
        let mut form = filled(None);
        form.custom.name = TextEdit::new("My provider");
        form.custom.rotating.endpoint = TextEdit::new("gate.example.com:{port}");
        form.port = TextEdit::new("7000");
        form
    }

    #[test]
    fn every_preset_builds_an_account_in_both_session_modes() {
        let presets = provider_presets();
        assert_eq!(presets.len(), 5);
        for (index, preset) in presets.iter().enumerate() {
            for session in [SessionMode::Rotating, SessionMode::Sticky] {
                let mut form = filled(Some(index));
                form.session = session;
                let account = form.build().unwrap();
                assert_eq!(account.spec.template, *preset);
                assert_eq!(account.password.expose(), "s3cret");
                assert_eq!(account.spec.session, session);
            }
        }
    }

    #[test]
    fn the_example_shows_the_login_that_the_proxy_gets() {
        let mut form = filled(Some(0));
        form.session = SessionMode::Sticky;
        assert_eq!(
            form.example().unwrap(),
            "gate.decodo.com:7000 as user-alice-country-se-session-12345678-sessionduration-1440"
        );
        form.countries.clear();
        assert_eq!(form.example(), None);
    }

    /// Bright Data has another port for SOCKS5.
    #[test]
    fn the_example_follows_the_endpoint_of_the_chosen_scheme() {
        let presets = provider_presets();
        let index = presets
            .iter()
            .position(|preset| !preset.rotating.scheme_endpoints.is_empty())
            .unwrap();
        let EndpointTemplate {
            endpoint,
            scheme_endpoints,
            ..
        } = &presets[index].rotating;
        let mut form = filled(Some(index));
        for scheme in form.schemes() {
            form.scheme = scheme;
            let expected = scheme_endpoints.get(&scheme).unwrap_or(endpoint);
            let example = form.example().unwrap();
            assert!(example.starts_with(&format!("{expected} as ")), "{example}");
        }
    }

    /// Such a provider knows its users by their address.
    #[test]
    fn a_provider_without_a_login_asks_for_none_and_gets_none() {
        let mut form = custom();
        form.custom.rotating = CustomForm::new("{country}.gate.example.com:7000", "", "");
        // Typed for another provider before, and no longer on screen.
        assert_eq!(form.username.text, "alice");
        let account = form.build().unwrap();
        assert_eq!(account.spec.username, "");
        assert_eq!(account.password.expose(), "");
        assert_eq!(account.spec.port, None);
        assert_eq!(
            form.example().unwrap(),
            "se.gate.example.com:7000, no login"
        );

        form.username.clear();
        form.password.clear();
        assert!(form.build().is_ok());
    }

    #[test]
    fn a_custom_template_goes_through_the_same_checks() {
        let account = custom().build().unwrap();
        assert_eq!(account.spec.template.name, "My provider");
        assert_eq!(account.spec.port, Some(7000));

        let mut unknown = custom();
        unknown.custom.rotating.username = TextEdit::new("{user}-{country}");
        assert_eq!(
            unknown.build().unwrap_err(),
            "The template uses {user}, which is not a placeholder."
        );

        let mut sticky = custom();
        sticky.session = SessionMode::Sticky;
        sticky.custom.sticky.endpoint = TextEdit::new("gate.example.com:7001");
        assert!(sticky.build().unwrap().spec.template.sticky.is_some());
    }

    #[test]
    fn each_empty_field_has_its_own_message() {
        let error = |change: fn(&mut AccountForm)| {
            let mut form = custom();
            change(&mut form);
            form.build().unwrap_err()
        };
        assert_eq!(
            error(|form| form.custom.name.clear()),
            "Enter a provider name."
        );
        assert_eq!(error(|form| form.username.clear()), "Enter the username.");
        assert_eq!(error(|form| form.password.clear()), "Enter the password.");
        assert_eq!(error(|form| form.port.clear()), "Enter the port.");
        assert_eq!(
            error(|form| form.port = TextEdit::new("70000")),
            "The port must be a number from 1 to 65535."
        );
        assert_eq!(
            error(|form| form.countries.clear()),
            "Choose at least one country."
        );
    }

    #[test]
    fn another_provider_keeps_only_the_choices_it_allows() {
        let mut form = filled(Some(0));
        form.scheme = Scheme::Https;
        let without_https = form
            .presets
            .iter()
            .position(|preset| !preset.schemes.contains(&Scheme::Https))
            .unwrap();
        form.choose_preset(Some(without_https));
        assert_eq!(form.scheme, form.presets[without_https].schemes[0]);
        assert_eq!(form.username.text, "alice");
    }

    /// SOCKS4 is in no preset, and a pasted login can already have what the template adds.
    #[test]
    fn a_form_from_a_pasted_proxy_builds_the_login_that_a_typed_one_does() {
        let mut form = AccountForm::default();
        let iproyal = form
            .presets
            .iter()
            .position(|preset| preset.id == "iproyal-residential");
        form.start_from(
            iproyal.unwrap(),
            Scheme::Socks4,
            "alice",
            "s3cret_session-abc_lifetime-1h",
            Some("IL".parse().unwrap()),
        );
        let account = form.build().unwrap();
        assert_eq!(account.spec.scheme, form.schemes()[0]);
        assert_eq!(account.spec.username, "alice");
        assert_eq!(account.password.expose(), "s3cret");
    }

    #[test]
    fn clearing_forgets_the_login() {
        let mut form = filled(Some(1));
        form.clear();
        assert!(form.password.is_empty());
        assert!(form.username.text.is_empty());
        assert!(form.countries.is_empty());
    }

    #[test]
    fn control_characters_are_rejected_in_custom_template_and_login_fields() {
        let mut bad_name = custom();
        bad_name.custom.name = TextEdit::new("My\nprovider");
        assert!(bad_name.build().is_err());

        let mut bad_endpoint = custom();
        bad_endpoint.custom.rotating.endpoint = TextEdit::new("gate.example.com:{port}\r");
        assert!(bad_endpoint.build().is_err());

        let mut bad_password = filled(Some(0));
        bad_password.password = SecretInput::new("s3\ncret".to_owned());
        assert!(bad_password.build().is_err());
    }
}
