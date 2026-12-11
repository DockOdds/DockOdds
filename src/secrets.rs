use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use rusqlite::{Connection, OptionalExtension, params};

use crate::StartupResult;

pub struct Secrets(PathBuf);

impl Secrets {
    pub fn open(data: &Path) -> StartupResult<Self> {
        fs::create_dir_all(data)?;
        let directory = data.join("private");
        create_directory(&directory)?;
        let file = directory.join("secrets.sqlite");
        create_file(&file)?;
        let store = Self(file);
        store.connect()?.execute_batch(
            "CREATE TABLE IF NOT EXISTS secrets (name TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )?;
        Ok(store)
    }

    fn connect(&self) -> rusqlite::Result<Connection> {
        let db = Connection::open(&self.0)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA secure_delete=ON;")?;
        Ok(db)
    }

    pub fn get(&self, name: &str) -> rusqlite::Result<Option<String>> {
        self.connect()?
            .query_row("SELECT value FROM secrets WHERE name=?1", [name], |row| {
                row.get(0)
            })
            .optional()
    }

    pub fn save(&self, name: &str, value: Option<&str>) -> rusqlite::Result<()> {
        let db = self.connect()?;
        if let Some(value) = value {
            db.execute(
                "INSERT INTO secrets VALUES (?1,?2) ON CONFLICT(name) DO UPDATE SET value=excluded.value",
                params![name, value],
            )?;
        } else {
            db.execute("DELETE FROM secrets WHERE name=?1", [name])?;
        }
        Ok(())
    }
}

fn create_directory(path: &Path) -> StartupResult<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    allow_existing(builder.create(path))?;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || !is_private(&metadata) {
        return Err("The private secrets directory must be a directory with mode 0700.".into());
    }
    Ok(())
}

fn create_file(path: &Path) -> StartupResult<()> {
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    allow_existing(options.open(path).map(drop))?;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || !is_private(&metadata) {
        return Err("The secrets database must be a regular file with mode 0600.".into());
    }
    Ok(())
}

fn allow_existing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        result => result,
    }
}

#[cfg(unix)]
fn is_private(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o077 == 0
}

#[cfg(not(unix))]
fn is_private(_: &fs::Metadata) -> bool {
    true
}

pub fn hash_password(password: &str) -> StartupResult<String> {
    if !(16..=256).contains(&password.len()) {
        return Err("Use a workspace password of 16–256 bytes.".into());
    }
    let salt = SaltString::encode_b64(&rand::random::<[u8; 16]>())
        .map_err(|_| "Could not create a password salt.")?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| "Could not hash the password.".into())
}

pub fn verify_password(hash: &str, password: &str) -> bool {
    password.len() <= 256
        && PasswordHash::new(hash).is_ok_and(|hash| {
            Argon2::default()
                .verify_password(password.as_bytes(), &hash)
                .is_ok()
        })
}

pub fn valid_provider_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 4096 && key.bytes().all(|byte| byte.is_ascii_graphic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_verifies_and_enforces_password_length() {
        assert!(hash_password("too-short").is_err());
        let password = "a-sufficiently-long-test-password";
        let hash = hash_password(password).unwrap();
        assert!(verify_password(&hash, password));
        assert!(!verify_password(&hash, "wrong-password-12345"));
    }

    #[test]
    fn validates_provider_keys() {
        assert!(valid_provider_key("abc123_XYZ-456"));
        assert!(!valid_provider_key(""));
        assert!(!valid_provider_key("has space"));
        assert!(!valid_provider_key("line\nbreak"));
        assert!(!valid_provider_key(&"x".repeat(4097)));
    }
}
