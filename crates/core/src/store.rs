//! JSON files in the configuration folder, with atomic writes.

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

const FORMAT: u32 = 1;

#[derive(Serialize)]
struct EnvelopeRef<'a, T> {
    format: u32,
    data: &'a T,
}

#[derive(Deserialize)]
struct Header {
    format: u32,
}

#[derive(Deserialize)]
struct Envelope<T> {
    data: T,
}

/// Result of reading a file. An unreadable one is not deleted: it is moved aside so it can be recovered.
#[derive(Debug, PartialEq, Eq)]
pub enum Loaded<T> {
    Ok(T),
    Missing,
    Corrupt { moved_to: PathBuf },
}

/// Writes to a temporary file next to the original, syncs it and renames it over it. An
/// unexpected shutdown leaves the old file or the new one, never a half-written one.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(|e| CoreError::io(dir, e))?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".tmp-")
        .tempfile_in(dir)
        .map_err(|e| CoreError::io(dir, e))?;
    tmp.write_all(bytes)
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|e| CoreError::io(path, e))?;

    // On Windows an antivirus or an indexer may hold the target open for a few milliseconds.
    let mut attempt = 0;
    loop {
        match tmp.persist(path) {
            Ok(_) => break,
            Err(e) if attempt < 5 && e.error.kind() == ErrorKind::PermissionDenied => {
                attempt += 1;
                tmp = e.file;
                std::thread::sleep(Duration::from_millis(10 << attempt));
            }
            Err(e) => return Err(CoreError::io(path, e.error)),
        }
    }
    // On Unix the rename is only durable after syncing the folder too.
    if cfg!(unix) {
        File::open(dir)
            .and_then(|d| d.sync_all())
            .map_err(|e| CoreError::io(dir, e))?;
    }
    Ok(())
}

pub fn save_json<T: Serialize>(path: &Path, data: &T) -> Result<(), CoreError> {
    let bytes = serde_json::to_vec_pretty(&EnvelopeRef {
        format: FORMAT,
        data,
    })?;
    write_atomic(path, &bytes)
}

pub fn load_json<T: DeserializeOwned>(path: &Path) -> Result<Loaded<T>, CoreError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Loaded::Missing),
        Err(e) => return Err(CoreError::io(path, e)),
    };
    // A file from a future version is not corrupt: it must not be touched.
    if let Ok(Header { format }) = serde_json::from_slice(&bytes)
        && format > FORMAT
    {
        return Err(CoreError::NewerFormat {
            path: path.to_owned(),
            found: format,
        });
    }
    match serde_json::from_slice::<Envelope<T>>(&bytes) {
        Ok(envelope) => Ok(Loaded::Ok(envelope.data)),
        Err(e) => {
            log::error!("{} cannot be read: {e}", path.display());
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis());
            let mut name = path.file_name().unwrap_or_default().to_owned();
            name.push(format!(".corrupt-{stamp}"));
            let moved_to = path.with_file_name(name);
            fs::rename(path, &moved_to).map_err(|e| CoreError::io(path, e))?;
            Ok(Loaded::Corrupt { moved_to })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_replaces_and_leaves_no_temporaries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/datos.json");
        assert_eq!(load_json::<Vec<i32>>(&path).unwrap(), Loaded::Missing);
        save_json(&path, &vec![1, 2]).unwrap();
        save_json(&path, &vec![3]).unwrap();
        assert_eq!(load_json::<Vec<i32>>(&path).unwrap(), Loaded::Ok(vec![3]));
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn corrupt_file_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("datos.json");
        fs::write(&path, "{\"format\":1,\"da").unwrap();
        let Loaded::Corrupt { moved_to } = load_json::<Vec<i32>>(&path).unwrap() else {
            panic!("should be corrupt");
        };
        assert_eq!(fs::read(moved_to).unwrap(), b"{\"format\":1,\"da");
        assert!(!path.exists());
    }

    #[test]
    fn newer_format_is_not_touched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("datos.json");
        fs::write(&path, r#"{"format":99,"data":{"otra":"cosa"}}"#).unwrap();
        assert!(matches!(
            load_json::<Vec<i32>>(&path),
            Err(CoreError::NewerFormat { found: 99, .. })
        ));
        assert!(path.exists());
    }

    #[test]
    fn readers_never_see_a_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("datos.json");
        save_json(&path, &vec![0u32; 5000]).unwrap();
        let reader = {
            let path = path.clone();
            std::thread::spawn(move || {
                for _ in 0..200 {
                    // Windows may refuse to open it at the instant of the rename, but what
                    // is read must always be complete.
                    if let Ok(bytes) = fs::read(&path) {
                        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                        assert_eq!(v["data"].as_array().unwrap().len(), 5000);
                    }
                }
            })
        };
        for i in 0..30u32 {
            save_json(&path, &vec![i; 5000]).unwrap();
        }
        reader.join().unwrap();
    }
}
