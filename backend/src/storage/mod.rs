//! File-storage adapter for user media (voice-note feedback
//! first; assignment file uploads join later).
//!
//! The architecture names MinIO/S3 as the file store, but no
//! object storage exists in the deployment yet and choosing
//! one (provider, bucket, credentials, backup) is an owner
//! infrastructure decision. Until then this module defines the
//! narrow adapter the handlers depend on and ships one
//! implementation: [`LocalDirectoryStorage`], a plain directory
//! on the backend host for development and single-node trials.
//! It is enabled only when `VOICE_FEEDBACK_STORAGE_DIR` is set;
//! with no adapter configured the handlers answer
//! `503 STORAGE_UNAVAILABLE` rather than accepting audio they
//! cannot keep. Swapping in MinIO/S3 later means implementing
//! [`MediaStorage`] once -- keys, metadata and permissions do
//! not change.
//!
//! Keys are opaque and server-generated
//! (`voice-feedback/<center-id>/<note-id>.<ext>`): they never
//! contain a student name (privacy rules section 6) and are
//! never returned to clients, who always go through the
//! permission-checked API. The local adapter still validates
//! every key component before touching the filesystem, so a
//! corrupted or hand-edited metadata row cannot escape the
//! storage directory.

use std::path::PathBuf;

/// Why a storage operation failed. Handlers map every variant
/// to the same `503 STORAGE_UNAVAILABLE` (or a not-found for a
/// missing object), so filesystem details never reach clients.
#[derive(Debug)]
pub enum StorageError {
    /// No adapter is configured for this deployment.
    NotConfigured,
    /// The key is not in the server-generated shape.
    InvalidKey,
    /// The object does not exist (already purged or never
    /// written). Deleting a missing object is not an error;
    /// reading one is.
    NotFound,
    /// The underlying store failed; details stay in server logs.
    Io(std::io::Error),
}

impl std::fmt::Display for StorageError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConfigured => write!(formatter, "media storage is not configured"),
            Self::InvalidKey => write!(formatter, "invalid storage key"),
            Self::NotFound => write!(formatter, "stored object not found"),
            Self::Io(error) => write!(formatter, "media storage I/O failed: {error}"),
        }
    }
}

impl std::error::Error for StorageError {}

/// The media-store contract handlers depend on. Objects are
/// small by product rule (a voice note is at most 8 MiB), so
/// whole-object byte buffers are deliberate: no streaming or
/// multipart machinery until assignment file uploads need it.
pub trait MediaStorage: Send + Sync {
    /// Adapter name stamped on metadata rows (`local` today;
    /// a future object-store adapter adds its own value).
    fn backend_name(&self) -> &'static str;
    /// Stores `bytes` under `key`, replacing any previous
    /// object with the same key. Keys are unique per note, so
    /// a replace only ever happens on a retried write.
    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), StorageError>;
    /// Reads the whole object stored under `key`.
    fn get(&self, key: &str) -> Result<Vec<u8>, StorageError>;
    /// Removes the object under `key`. A missing object is
    /// success: delete is idempotent so a retried delete after
    /// a partial failure still completes.
    fn delete(&self, key: &str) -> Result<(), StorageError>;
}

/// Local-directory adapter for development and single-node
/// trials. NOT the production store: no replication, no signed
/// URLs, and the directory must be backed up and access-
/// controlled by the operator like the database. The
/// production MinIO/S3 adapter replaces it behind
/// [`MediaStorage`] once the owner picks the store.
pub struct LocalDirectoryStorage {
    root: PathBuf,
}

impl LocalDirectoryStorage {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Resolves a server-generated key to a path under the
    /// root, rejecting anything outside the generated shape:
    /// 2-4 components of `[A-Za-z0-9._-]`, no `.`/`..`
    /// component, no leading dot. This is defense in depth --
    /// keys come from our own metadata, never from clients.
    fn resolve(&self, key: &str) -> Result<PathBuf, StorageError> {
        let components: Vec<&str> = key.split('/').collect();
        if !(2..=4).contains(&components.len()) {
            return Err(StorageError::InvalidKey);
        }
        let mut path = self.root.clone();
        for component in components {
            let valid = !component.is_empty()
                && component.len() <= 128
                && !component.starts_with('.')
                && component
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
            if !valid {
                return Err(StorageError::InvalidKey);
            }
            path.push(component);
        }
        Ok(path)
    }
}

impl MediaStorage for LocalDirectoryStorage {
    fn backend_name(&self) -> &'static str {
        "local"
    }

    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), StorageError> {
        let path = self.resolve(key)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(StorageError::Io)?;
        }
        // Write to a sibling temp file and rename, so a crash
        // mid-write never leaves a truncated object under the
        // final key for a later read to serve.
        let temp_path = path.with_extension("part");
        std::fs::write(&temp_path, bytes).map_err(StorageError::Io)?;
        std::fs::rename(&temp_path, &path).map_err(StorageError::Io)?;
        Ok(())
    }

    fn get(&self, key: &str) -> Result<Vec<u8>, StorageError> {
        let path = self.resolve(key)?;
        match std::fs::read(&path) {
            Ok(bytes) => Ok(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(StorageError::NotFound)
            }
            Err(error) => Err(StorageError::Io(error)),
        }
    }

    fn delete(&self, key: &str) -> Result<(), StorageError> {
        let path = self.resolve(key)?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(StorageError::Io(error)),
        }
    }
}

/// Builds the configured adapter, if any. `None` means media
/// upload/playback answers `503 STORAGE_UNAVAILABLE` while the
/// rest of the API runs normally -- the deliberate state until
/// the owner chooses the production object store (or points
/// the local adapter at a directory for a trial).
pub fn from_config(storage_dir: Option<&str>) -> Option<Box<dyn MediaStorage>> {
    storage_dir
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
        .map(|dir| -> Box<dyn MediaStorage> {
            Box::new(LocalDirectoryStorage::new(PathBuf::from(dir)))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_storage() -> (LocalDirectoryStorage, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "lms-voice-storage-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        (LocalDirectoryStorage::new(root.clone()), root)
    }

    #[test]
    fn put_get_delete_round_trip() {
        let (storage, root) = temp_storage();
        let key = "voice-feedback/center-1/note-1.webm";
        storage.put(key, b"audio-bytes").unwrap();
        assert_eq!(storage.get(key).unwrap(), b"audio-bytes");
        // A retried write replaces the object atomically.
        storage.put(key, b"new-bytes").unwrap();
        assert_eq!(storage.get(key).unwrap(), b"new-bytes");
        storage.delete(key).unwrap();
        assert!(matches!(storage.get(key), Err(StorageError::NotFound)));
        // Delete is idempotent.
        storage.delete(key).unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn keys_cannot_escape_the_storage_root() {
        let (storage, root) = temp_storage();
        for key in [
            "../outside.webm",
            "voice-feedback/../../outside.webm",
            "voice-feedback//note.webm",
            "/absolute/note.webm",
            "voice-feedback/.hidden/note.webm",
            "voice-feedback/center/note webm",
            "single-component",
            "a/b/c/d/e.webm",
        ] {
            assert!(
                matches!(storage.put(key, b"x"), Err(StorageError::InvalidKey)),
                "key {key} must be rejected"
            );
            assert!(matches!(storage.get(key), Err(StorageError::InvalidKey)));
            assert!(matches!(storage.delete(key), Err(StorageError::InvalidKey)));
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn unconfigured_storage_builds_no_adapter() {
        assert!(from_config(None).is_none());
        assert!(from_config(Some("  ")).is_none());
        let adapter = from_config(Some("/tmp/lms-media")).unwrap();
        assert_eq!(adapter.backend_name(), "local");
    }
}
