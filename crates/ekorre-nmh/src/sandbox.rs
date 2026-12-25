//! Snap and Flatpak keep Firefox from starting programs, so pairing needs a bridge outside the
//! sandbox. Ekorre reports what is there. It never loosens a sandbox by itself.

use std::path::PathBuf;

use crate::browsers::Folders;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Flatpak,
    Snap,
}

/// What can start the host for a sandboxed Firefox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), expect(dead_code))]
enum Bridge {
    /// `xdg-native-messaging-proxy`, which Firefox uses from version 157.
    NativeMessagingProxy,
    /// The older portal that Ubuntu ships.
    WebExtensionsPortal,
    Missing,
}

/// The folders that exist only when Firefox is installed as a Flatpak or a Snap.
pub fn firefox_folders(folders: &Folders) -> impl Iterator<Item = (Kind, PathBuf)> {
    [
        (
            Kind::Flatpak,
            folders
                .home
                .join(".local/share/flatpak/app/org.mozilla.firefox"),
        ),
        (
            Kind::Flatpak,
            folders.root.join("var/lib/flatpak/app/org.mozilla.firefox"),
        ),
        (Kind::Snap, folders.root.join("snap/firefox")),
        (Kind::Snap, folders.root.join("var/lib/snapd/snap/firefox")),
    ]
    .into_iter()
}

/// What a person with a sandboxed Firefox needs to know, or `None` without one.
pub fn guidance(folders: &Folders) -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let (kind, _) = firefox_folders(folders).find(|(_, path)| path.exists())?;
    Some(describe(kind, find_bridge()))
}

fn describe(kind: Kind, bridge: Bridge) -> String {
    let kind = match kind {
        Kind::Flatpak => "Flatpak",
        Kind::Snap => "Snap",
    };
    match bridge {
        Bridge::NativeMessagingProxy => format!(
            "Firefox is installed as a {kind}. Pairing works on Firefox 157+ via this system's xdg-native-messaging-proxy."
        ),
        Bridge::WebExtensionsPortal => format!(
            "Firefox is installed as a {kind}. Pairing works via this system's WebExtensions portal. Firefox asks for permission the first time."
        ),
        Bridge::Missing => format!(
            "Firefox is installed as a {kind}. Its sandbox blocks ekorre-nmh, so desktop pairing will not work.
To fix this, choose one option:
  - Install xdg-native-messaging-proxy from your distribution and use Firefox 157 or later.
  - Install Firefox as a native system package.
  - Import your proxies directly into the extension and use it standalone."
        ),
    }
}

#[cfg(not(target_os = "linux"))]
fn find_bridge() -> Bridge {
    Bridge::Missing
}

/// A system without a session bus has no bridge either.
#[cfg(target_os = "linux")]
fn find_bridge() -> Bridge {
    use std::time::Duration;

    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return Bridge::Missing;
    };
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(3), ask_session_bus())
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(Bridge::Missing)
    })
}

#[cfg(target_os = "linux")]
async fn ask_session_bus() -> zbus::Result<Bridge> {
    const PROXY: &str = "org.freedesktop.NativeMessagingProxy";

    let connection = zbus::Connection::session().await?;
    // A service that D-Bus can start counts, whether or not it runs now.
    for method in ["ListNames", "ListActivatableNames"] {
        let reply = connection
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                method,
                &(),
            )
            .await?;
        let names: Vec<String> = reply.body().deserialize()?;
        if names.iter().any(|name| name == PROXY) {
            return Ok(Bridge::NativeMessagingProxy);
        }
    }
    let portal = connection
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.freedesktop.portal.WebExtensions", "version"),
        )
        .await;
    Ok(if portal.is_ok() {
        Bridge::WebExtensionsPortal
    } else {
        Bridge::Missing
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::browsers::{Browser, Os, Scope, tests::folders};

    #[test]
    fn a_sandboxed_firefox_is_found_and_explained() {
        let root = tempfile::tempdir().unwrap();
        let folders = folders(root.path());
        assert_eq!(guidance(&folders), None);
        assert!(!Browser::Firefox.is_found(Os::Linux, Scope::User, &folders));

        std::fs::create_dir_all(root.path().join("snap/firefox")).unwrap();
        assert!(Browser::Firefox.is_found(Os::Linux, Scope::User, &folders));
        assert!(guidance(&folders).unwrap().contains("installed as a Snap"));
    }

    #[test]
    fn without_a_bridge_the_text_names_the_ways_out() {
        let text = describe(Kind::Flatpak, Bridge::Missing);
        assert!(text.contains("desktop pairing will not work"));
        assert!(text.contains("xdg-native-messaging-proxy") && text.contains("Firefox 157"));
        for bridge in [Bridge::NativeMessagingProxy, Bridge::WebExtensionsPortal] {
            assert!(describe(Kind::Snap, bridge).contains("Pairing works"));
        }
    }
}
