//! Storage service: a thread of its own that does all the disk and keyring I/O.
//!
//! With a single thread the operations are applied in order, and a slow keyring (or one that asks
//! the user for permission) never freezes the interface or takes up a tokio thread.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use crate::error::{CoreError, UiError};
use crate::history::History;
use crate::layout::Layout;
use crate::link::{Closed, Emitter, RequestId, UiLink, Waker, WorkerLink, link};
use crate::profile::{Profile, ProfileId};
use crate::secrets::{Secret, SecretStore};
use crate::settings::Settings;
use crate::store::{self, Loaded};
use crate::text::{Lang, Text};

const SAVE_FAILED: Text = Text::new(
    "No se ha podido guardar",
    "No s'ha pogut desar",
    "Could not save",
);
const LOAD_FAILED: Text = Text::new(
    "No se ha podido leer la configuración",
    "No s'ha pogut llegir la configuració",
    "Could not read the settings",
);
const CORRUPT: Text = Text::new(
    "Un archivo de configuración estaba dañado y se ha apartado",
    "Un fitxer de configuració estava malmès i s'ha apartat",
    "A settings file was damaged and has been set aside",
);
const KEYRING_FAILED: Text = Text::new(
    "No se ha podido usar el llavero del sistema",
    "No s'ha pogut fer servir el clauer del sistema",
    "Could not use the system keyring",
);

#[derive(Debug)]
pub enum StorageCmd {
    /// `first_lang` is the language if no settings have been saved yet.
    Load {
        first_lang: Lang,
    },
    SaveSettings(Settings),
    /// `secrets` carries only the ones that change: `None` deletes the saved one.
    SaveProfile {
        profile: Profile,
        secrets: BTreeMap<String, Option<Secret>>,
    },
    DeleteProfile(ProfileId),
    /// Saves the profiles in this order (as dragged in the sidebar). Those missing go last.
    ReorderProfiles(Vec<ProfileId>),
    LoadSecrets(ProfileId),
    LoadHistory(ProfileId),
    SaveHistory(ProfileId, History),
    LoadLayout(ProfileId),
    SaveLayout(ProfileId, Layout),
}

#[derive(Debug)]
pub enum StorageEvt {
    Loaded {
        settings: Settings,
        profiles: Vec<Profile>,
    },
    ProfileSaved(Profile),
    ProfileDeleted(ProfileId),
    Secrets(ProfileId, HashMap<String, Secret>),
    History(ProfileId, History),
    Layout(ProfileId, Layout),
    Failed(UiError),
}

pub struct Storage {
    pub link: UiLink<StorageCmd, StorageEvt>,
    done: mpsc::Receiver<()>,
}

/// `%APPDATA%\ThunderDB\config`, `~/.config/thunderdb` or `~/Library/Application Support/ThunderDB`.
pub fn default_dir() -> Result<PathBuf, CoreError> {
    directories::ProjectDirs::from("", "", "ThunderDB")
        .map(|d| d.config_dir().to_owned())
        .ok_or(CoreError::NoConfigDir)
}

impl Storage {
    pub fn start(
        dir: PathBuf,
        secrets: Arc<dyn SecretStore>,
        waker: Waker,
    ) -> std::io::Result<Self> {
        let (ui, worker) = link(64, waker);
        let (done_tx, done) = mpsc::channel();
        std::thread::Builder::new()
            .name("storage".into())
            .spawn(move || {
                Service { dir, secrets }.run(worker);
                let _ = done_tx.send(());
            })?;
        Ok(Self { link: ui, done })
    }

    /// Waits for pending writes, with a limit in case the keyring doesn't answer.
    pub fn shutdown(self, timeout: Duration) {
        drop(self.link);
        if self.done.recv_timeout(timeout) == Err(RecvTimeoutError::Timeout) {
            log::error!("storage did not finish in time");
        }
    }
}

struct Service {
    dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
}

impl Service {
    fn run(&self, mut worker: WorkerLink<StorageCmd, StorageEvt>) {
        let out = worker.emitter();
        while let Some(request) = worker.blocking_recv() {
            // If the interface is gone, the pending writes are still applied.
            let _ = self.handle(request.id, request.cmd, &out);
        }
    }

    fn handle(
        &self,
        id: RequestId,
        cmd: StorageCmd,
        out: &Emitter<StorageEvt>,
    ) -> Result<(), Closed> {
        let fail = |title: Text, e: CoreError| {
            log::error!("{}: {e}", title.es);
            out.blocking_send(id, StorageEvt::Failed(UiError::new(title, e)))
        };
        match cmd {
            StorageCmd::Load { first_lang } => {
                let mut settings = Settings {
                    lang: first_lang,
                    ..Settings::default()
                };
                let mut profiles = Vec::new();
                match store::load_json::<Settings>(&self.settings_path()) {
                    Ok(Loaded::Ok(s)) => settings = s.sanitized(),
                    Ok(Loaded::Missing) => {}
                    Ok(Loaded::Corrupt { moved_to }) => self.warn_corrupt(id, &moved_to, out)?,
                    Err(e) => fail(LOAD_FAILED, e)?,
                }
                match store::load_json::<Vec<Profile>>(&self.profiles_path()) {
                    Ok(Loaded::Ok(p)) => profiles = p,
                    Ok(Loaded::Missing) => {}
                    Ok(Loaded::Corrupt { moved_to }) => self.warn_corrupt(id, &moved_to, out)?,
                    Err(e) => fail(LOAD_FAILED, e)?,
                }
                out.blocking_send(id, StorageEvt::Loaded { settings, profiles })
            }
            StorageCmd::SaveSettings(settings) => {
                match store::save_json(&self.settings_path(), &settings) {
                    Ok(()) => Ok(()),
                    Err(e) => fail(SAVE_FAILED, e),
                }
            }
            StorageCmd::SaveProfile {
                mut profile,
                secrets,
            } => {
                for (key, value) in secrets {
                    let result = match &value {
                        Some(secret) => self.secrets.set(profile.id, &key, secret),
                        None => self.secrets.delete(profile.id, &key),
                    };
                    match result {
                        Ok(()) if value.is_some() => {
                            profile.secrets.insert(key);
                        }
                        Ok(()) => {
                            profile.secrets.remove(&key);
                        }
                        // The rest of the profile is saved anyway so nothing typed is lost.
                        Err(e) => fail(KEYRING_FAILED, e)?,
                    }
                }
                let saved = profile.clone();
                match self.update_profiles(|all| match all.iter_mut().find(|p| p.id == saved.id) {
                    Some(existing) => *existing = saved,
                    None => all.push(saved),
                }) {
                    Ok(()) => out.blocking_send(id, StorageEvt::ProfileSaved(profile)),
                    Err(e) => fail(SAVE_FAILED, e),
                }
            }
            StorageCmd::DeleteProfile(profile) => {
                let mut keys = Default::default();
                if let Err(e) = self.update_profiles(|all| {
                    if let Some(i) = all.iter().position(|p| p.id == profile) {
                        keys = all.remove(i).secrets;
                    }
                }) {
                    return fail(SAVE_FAILED, e);
                }
                for key in keys {
                    if let Err(e) = self.secrets.delete(profile, &key) {
                        fail(KEYRING_FAILED, e)?;
                    }
                }
                for path in [self.history_path(profile), self.layout_path(profile)] {
                    if path.exists()
                        && let Err(e) = std::fs::remove_file(&path)
                    {
                        fail(SAVE_FAILED, CoreError::io(path, e))?;
                    }
                }
                out.blocking_send(id, StorageEvt::ProfileDeleted(profile))
            }
            StorageCmd::ReorderProfiles(order) => {
                let position = |id: &ProfileId| order.iter().position(|o| o == id);
                match self.update_profiles(|all| {
                    all.sort_by_key(|p| position(&p.id).unwrap_or(usize::MAX))
                }) {
                    Ok(()) => Ok(()),
                    Err(e) => fail(SAVE_FAILED, e),
                }
            }
            StorageCmd::LoadSecrets(profile) => {
                let keys = match store::load_json::<Vec<Profile>>(&self.profiles_path()) {
                    Ok(Loaded::Ok(all)) => all
                        .into_iter()
                        .find(|p| p.id == profile)
                        .map(|p| p.secrets)
                        .unwrap_or_default(),
                    Ok(_) => Default::default(),
                    Err(e) => return fail(LOAD_FAILED, e),
                };
                let mut values = HashMap::new();
                for key in keys {
                    match self.secrets.get(profile, &key) {
                        Ok(Some(secret)) => {
                            values.insert(key, secret);
                        }
                        Ok(None) => log::warn!("a secret is missing from the keyring: {key}"),
                        Err(e) => return fail(KEYRING_FAILED, e),
                    }
                }
                out.blocking_send(id, StorageEvt::Secrets(profile, values))
            }
            StorageCmd::LoadHistory(profile) => {
                let history = match store::load_json(&self.history_path(profile)) {
                    Ok(Loaded::Ok(h)) => h,
                    Ok(_) => History::default(),
                    Err(e) => return fail(LOAD_FAILED, e),
                };
                out.blocking_send(id, StorageEvt::History(profile, history))
            }
            StorageCmd::SaveHistory(profile, history) => {
                match store::save_json(&self.history_path(profile), &history) {
                    Ok(()) => Ok(()),
                    Err(e) => fail(SAVE_FAILED, e),
                }
            }
            StorageCmd::LoadLayout(profile) => {
                let layout = match store::load_json(&self.layout_path(profile)) {
                    Ok(Loaded::Ok(l)) => l,
                    Ok(_) => Layout::default(),
                    Err(e) => return fail(LOAD_FAILED, e),
                };
                out.blocking_send(id, StorageEvt::Layout(profile, layout))
            }
            StorageCmd::SaveLayout(profile, layout) => {
                match store::save_json(&self.layout_path(profile), &layout) {
                    Ok(()) => Ok(()),
                    Err(e) => fail(SAVE_FAILED, e),
                }
            }
        }
    }

    /// Reads the file again before changing it so as not to overwrite what another window saved.
    fn update_profiles(&self, change: impl FnOnce(&mut Vec<Profile>)) -> Result<(), CoreError> {
        let path = self.profiles_path();
        let mut profiles = match store::load_json(&path)? {
            Loaded::Ok(profiles) => profiles,
            Loaded::Missing | Loaded::Corrupt { .. } => Vec::new(),
        };
        change(&mut profiles);
        store::save_json(&path, &profiles)
    }

    fn warn_corrupt(
        &self,
        id: RequestId,
        moved_to: &Path,
        out: &Emitter<StorageEvt>,
    ) -> Result<(), Closed> {
        let error = UiError::new(CORRUPT, moved_to.display());
        out.blocking_send(id, StorageEvt::Failed(error))
    }

    fn settings_path(&self) -> PathBuf {
        self.dir.join("settings.json")
    }

    fn profiles_path(&self) -> PathBuf {
        self.dir.join("profiles.json")
    }

    fn history_path(&self, profile: ProfileId) -> PathBuf {
        self.dir.join("history").join(format!("{profile}.json"))
    }

    fn layout_path(&self, profile: ProfileId) -> PathBuf {
        self.dir.join("layout").join(format!("{profile}.json"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::{Config, ModuleId};
    use crate::secrets::MemoryStore;
    use std::time::Instant;

    fn profile(name: &str) -> Profile {
        Profile {
            id: ProfileId::random(),
            module: ModuleId::new("redis"),
            name: name.into(),
            config: Config::new(),
            secrets: Default::default(),
            favorite: false,
            folder: String::new(),
        }
    }

    fn wait(storage: &mut Storage) -> StorageEvt {
        let limit = Instant::now() + Duration::from_secs(10);
        let mut got = None;
        while got.is_none() {
            assert!(Instant::now() < limit, "no answer from storage");
            storage.link.poll(Duration::ZERO, |e| got = Some(e.body));
            std::thread::sleep(Duration::from_millis(1));
        }
        got.unwrap()
    }

    fn start(dir: &Path, secrets: &Arc<MemoryStore>) -> Storage {
        Storage::start(dir.to_owned(), secrets.clone(), Arc::new(|| {})).unwrap()
    }

    #[test]
    fn profile_lifecycle_keeps_secrets_out_of_disk() {
        let dir = tempfile::tempdir().unwrap();
        let keyring = Arc::new(MemoryStore::default());
        let mut storage = start(dir.path(), &keyring);
        let p = profile("local");
        storage.link.send(StorageCmd::SaveProfile {
            profile: p.clone(),
            secrets: BTreeMap::from([("password".into(), Some(Secret::new("s3creto")))]),
        });
        let StorageEvt::ProfileSaved(saved) = wait(&mut storage) else {
            panic!()
        };
        assert!(saved.secrets.contains("password"));
        let on_disk = std::fs::read_to_string(dir.path().join("profiles.json")).unwrap();
        assert!(on_disk.contains("local") && !on_disk.contains("s3creto"));

        // Another instance sees the profile and gets the secret back from the keyring.
        let mut other = start(dir.path(), &keyring);
        other.link.send(StorageCmd::Load {
            first_lang: Lang::Es,
        });
        let StorageEvt::Loaded { profiles, .. } = wait(&mut other) else {
            panic!()
        };
        assert_eq!(profiles, [saved]);
        other.link.send(StorageCmd::LoadSecrets(p.id));
        let StorageEvt::Secrets(_, values) = wait(&mut other) else {
            panic!()
        };
        assert_eq!(values["password"].expose(), "s3creto");

        other.link.send(StorageCmd::DeleteProfile(p.id));
        assert!(matches!(wait(&mut other), StorageEvt::ProfileDeleted(id) if id == p.id));
        assert_eq!(keyring.get(p.id, "password").unwrap(), None);
    }

    #[test]
    fn two_windows_do_not_overwrite_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let keyring = Arc::new(MemoryStore::default());
        let (mut a, mut b) = (start(dir.path(), &keyring), start(dir.path(), &keyring));
        for (storage, name) in [(&mut a, "uno"), (&mut b, "dos")] {
            storage.link.send(StorageCmd::SaveProfile {
                profile: profile(name),
                secrets: BTreeMap::new(),
            });
            wait(storage);
        }
        a.link.send(StorageCmd::Load {
            first_lang: Lang::Es,
        });
        let StorageEvt::Loaded { profiles, .. } = wait(&mut a) else {
            panic!()
        };
        assert_eq!(profiles.len(), 2);
    }

    #[test]
    fn reorder_and_favorite_are_saved() {
        let dir = tempfile::tempdir().unwrap();
        let mut storage = start(dir.path(), &Arc::default());
        let (a, b, mut c) = (profile("a"), profile("b"), profile("c"));
        c.favorite = true;
        for p in [&a, &b, &c] {
            storage.link.send(StorageCmd::SaveProfile {
                profile: p.clone(),
                secrets: BTreeMap::new(),
            });
            wait(&mut storage);
        }
        // `a` is not in the list: it goes last.
        storage
            .link
            .send(StorageCmd::ReorderProfiles(vec![c.id, b.id]));
        storage.link.send(StorageCmd::Load {
            first_lang: Lang::Es,
        });
        let StorageEvt::Loaded { profiles, .. } = wait(&mut storage) else {
            panic!()
        };
        let names: Vec<&str> = profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["c", "b", "a"]);
        assert!(profiles[0].favorite && !profiles[1].favorite);
        let on_disk = std::fs::read_to_string(dir.path().join("profiles.json")).unwrap();
        assert_eq!(on_disk.matches("favorite").count(), 1, "{on_disk}");
    }

    #[test]
    fn shutdown_flushes_pending_writes() {
        let dir = tempfile::tempdir().unwrap();
        let storage = start(dir.path(), &Arc::default());
        let p = profile("x");
        for i in 0..20 {
            let mut h = History::default();
            h.push(&format!("GET {i}"), 10);
            storage.link.send(StorageCmd::SaveHistory(p.id, h));
        }
        storage.shutdown(Duration::from_secs(10));
        let path = dir.path().join("history").join(format!("{}.json", p.id));
        assert!(std::fs::read_to_string(path).unwrap().contains("GET 19"));
    }

    #[test]
    fn corrupt_profiles_are_reported_and_startup_continues() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("profiles.json"), "basura").unwrap();
        let mut storage = start(dir.path(), &Arc::default());
        storage.link.send(StorageCmd::Load {
            first_lang: Lang::Es,
        });
        assert!(matches!(wait(&mut storage), StorageEvt::Failed(e) if e.title == CORRUPT));
        assert!(
            matches!(wait(&mut storage), StorageEvt::Loaded { profiles, .. } if profiles.is_empty())
        );
    }
}
