//! Proxy passwords, by source. Nothing here logs, and errors name no source.

use std::{collections::BTreeMap, io, path::Path};

use ekorre_core::{Secret, SourceId};

pub use store::SecretStore;

/// A change to several passwords at once.
pub type Secrets = BTreeMap<SourceId, Secret>;

/// One file with every password. Linux relies on its mode: 0600, owned by root. That keeps out
/// other users and not someone who reads the disk, and the app says so. Windows also encrypts it
/// for the account of the service.
#[cfg(not(target_os = "macos"))]
mod store {
    use std::{fs, path::PathBuf};

    use ekorre_net::write_private_file;
    use zeroize::Zeroizing;

    use super::{Path, Secret, Secrets, SourceId, io};

    pub struct SecretStore {
        path: PathBuf,
        secrets: Secrets,
    }

    impl SecretStore {
        pub fn open(state_dir: &Path) -> io::Result<Self> {
            let path = state_dir.join("secrets.json");
            let secrets = match fs::read(&path) {
                Ok(sealed) => {
                    let text = unseal(Zeroizing::new(sealed))?;
                    // The error of the parser would quote a password.
                    serde_json::from_slice(&text).map_err(|_| io::ErrorKind::InvalidData)?
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => Secrets::new(),
                Err(error) => return Err(error),
            };
            Ok(Self { path, secrets })
        }

        pub fn get(&self, source: SourceId) -> io::Result<Option<Secret>> {
            Ok(self.secrets.get(&source).cloned())
        }

        pub fn put(&mut self, secrets: Secrets) -> io::Result<()> {
            let mut all = self.secrets.clone();
            all.extend(secrets);
            self.save(all)
        }

        pub fn delete(&mut self, sources: &[SourceId]) -> io::Result<()> {
            let mut all = self.secrets.clone();
            all.retain(|source, _| !sources.contains(source));
            self.save(all)
        }

        /// Memory follows the file, never the other way round.
        fn save(&mut self, secrets: Secrets) -> io::Result<()> {
            let text = Zeroizing::new(serde_json::to_vec(&secrets).map_err(io::Error::other)?);
            write_private_file(&self.path, &seal(text)?)?;
            self.secrets = secrets;
            Ok(())
        }
    }

    #[cfg(unix)]
    fn seal(text: Zeroizing<Vec<u8>>) -> io::Result<Zeroizing<Vec<u8>>> {
        Ok(text)
    }

    #[cfg(unix)]
    use seal as unseal;

    #[cfg(windows)]
    use crate::windows::{seal, unseal};
}

/// The System keychain, which root can open before anyone logs in.
#[cfg(target_os = "macos")]
mod store {
    use security_framework::os::macos::keychain::SecKeychain;

    use super::{Path, Secret, Secrets, SourceId, io};

    const KEYCHAIN: &str = "/Library/Keychains/System.keychain";
    const SERVICE: &str = "dev.micr.ekorre";
    /// `errSecItemNotFound`
    const NOT_FOUND: i32 = -25300;

    pub struct SecretStore(SecKeychain);

    impl SecretStore {
        pub fn open(_: &Path) -> io::Result<Self> {
            SecKeychain::open(KEYCHAIN)
                .map(Self)
                .map_err(io::Error::other)
        }

        pub fn get(&self, source: SourceId) -> io::Result<Option<Secret>> {
            match self.0.find_generic_password(SERVICE, &source.0.to_string()) {
                Ok((password, _)) => {
                    let password = std::str::from_utf8(password.as_ref())
                        .map_err(|_| io::ErrorKind::InvalidData)?;
                    Ok(Some(Secret::new(password)))
                }
                Err(error) if error.code() == NOT_FOUND => Ok(None),
                Err(error) => Err(io::Error::other(error)),
            }
        }

        pub fn put(&mut self, secrets: Secrets) -> io::Result<()> {
            for (source, secret) in secrets {
                self.0
                    .set_generic_password(
                        SERVICE,
                        &source.0.to_string(),
                        secret.expose().as_bytes(),
                    )
                    .map_err(io::Error::other)?;
            }
            Ok(())
        }

        pub fn delete(&mut self, sources: &[SourceId]) -> io::Result<()> {
            for source in sources {
                match self.0.find_generic_password(SERVICE, &source.0.to_string()) {
                    Ok((_, item)) => item.delete(),
                    Err(error) if error.code() == NOT_FOUND => {}
                    Err(error) => return Err(io::Error::other(error)),
                }
            }
            Ok(())
        }
    }
}
