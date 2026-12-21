use std::{
    io::Write,
    path::{Path, PathBuf},
};

use async_trait::async_trait;
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::super::{application::Profiles, domain::*};

const SERVICE: &str = "dev.rowlark.app.database";
const ITEM_NOT_FOUND: i32 = -25300;

pub struct FileProfiles {
    file: PathBuf,
    lock: Mutex<()>,
}

impl FileProfiles {
    pub fn new(folder: &Path) -> Self {
        Self {
            file: folder.join("connections.json"),
            lock: Mutex::new(()),
        }
    }

    fn read(&self) -> Result<Vec<Profile>> {
        match std::fs::read(&self.file) {
            Ok(content) => serde_json::from_slice(&content)
                .map_err(|error| Failure::new("storage", error.to_string())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(Failure::new("storage", error.to_string())),
        }
    }

    fn write(&self, profiles: &[Profile]) -> Result<()> {
        let parent = self.file.parent().expect("profiles folder");
        std::fs::create_dir_all(parent).map_err(io_error)?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(io_error)?;
        serde_json::to_writer_pretty(&mut temporary, profiles)
            .map_err(|error| Failure::new("storage", error.to_string()))?;
        temporary.flush().map_err(io_error)?;
        temporary.as_file().sync_all().map_err(io_error)?;
        temporary
            .persist(&self.file)
            .map_err(|error| io_error(error.error))?;
        Ok(())
    }
}

fn io_error(error: std::io::Error) -> Failure {
    Failure::new("storage", error.to_string())
}

fn keychain_error(error: security_framework::base::Error) -> Failure {
    Failure::new(
        "keychain",
        format!("Could not access the macOS Keychain ({error})."),
    )
}

fn get_password(id: &str) -> Result<Option<Vec<u8>>> {
    match get_generic_password(SERVICE, id) {
        Ok(password) => Ok(Some(password)),
        Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
        Err(error) => Err(keychain_error(error)),
    }
}

fn store_password(id: &str, password: Option<&[u8]>) -> Result<()> {
    match password {
        Some(password) if !password.is_empty() => {
            set_generic_password(SERVICE, id, password).map_err(keychain_error)
        }
        _ => match delete_generic_password(SERVICE, id) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
            Err(error) => Err(keychain_error(error)),
        },
    }
}

#[async_trait]
impl Profiles for FileProfiles {
    async fn list(&self) -> Result<Vec<Profile>> {
        let _lock = self.lock.lock().await;
        self.read()
    }

    async fn get(&self, id: &str) -> Result<(Profile, String)> {
        let _lock = self.lock.lock().await;
        let profile = self
            .read()?
            .into_iter()
            .find(|profile| profile.id == id)
            .ok_or_else(|| Failure::new("notFound", "The connection no longer exists."))?;
        let password = if profile.engine.uses_password() {
            String::from_utf8(get_password(id)?.unwrap_or_default()).map_err(|_| {
                Failure::new("keychain", "The saved Keychain password is not valid text.")
            })?
        } else {
            String::new()
        };
        Ok((profile, password))
    }

    async fn save(&self, profile: Profile, password: Option<String>) -> Result<()> {
        if Uuid::parse_str(&profile.id).is_err() {
            return Err(Failure::new("validation", "Invalid connection ID."));
        }
        let _lock = self.lock.lock().await;
        let mut profiles = self.read()?;
        let id = profile.id.clone();
        let saved = profiles.iter_mut().find(|saved| saved.id == id);
        let new_secret = if profile.engine.uses_password() {
            password
        } else if saved.as_ref().is_some_and(|saved| saved.engine.uses_password()) {
            Some(String::new())
        } else {
            None
        };
        let previous = if new_secret.is_some() {
            get_password(&id)?
        } else {
            None
        };
        if let Some(password) = &new_secret {
            store_password(&id, Some(password.as_bytes()))?;
        }
        if let Some(saved) = saved {
            *saved = profile;
        } else {
            profiles.push(profile);
        }
        if let Err(error) = self.write(&profiles) {
            if new_secret.is_some() {
                store_password(&id, previous.as_deref())?;
            }
            return Err(error);
        }
        Ok(())
    }

    async fn remove(&self, id: &str) -> Result<()> {
        let _lock = self.lock.lock().await;
        let original = self.read()?;
        let Some(removed) = original.iter().find(|profile| profile.id == id) else {
            return Ok(());
        };
        let profiles: Vec<_> = original
            .iter()
            .filter(|profile| profile.id != id)
            .cloned()
            .collect();
        self.write(&profiles)?;
        if removed.engine.uses_password() {
            if let Err(error) = store_password(id, None) {
                self.write(&original)?;
                return Err(error);
            }
        }
        Ok(())
    }
}
