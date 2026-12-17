//! ============================================================================
//! Module:      crate::secrets
//! Purpose:     Private SQLite vault for workspace passwords and API keys.
//! Details:     Enforces restrictive Unix file permissions (`0700` dir / `0600`
//!              file), SQLite `secure_delete=ON`, Argon2 password hashing, and
//!              bounded provider-key validation.
//! ============================================================================

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use rusqlite::{Connection, OptionalExtension, params};

use crate::StartupResult;

/// Maximum byte length permitted for workspace passwords.
const MAX_PASSWORD_BYTES: usize = 256;
/// Minimum byte length required for non-empty workspace passwords.
const MIN_PASSWORD_BYTES: usize = 1;
/// Maximum byte length permitted for third-party API keys.
const MAX_PROVIDER_KEY_BYTES: usize = 4096;

pub struct Secrets(PathBuf);

impl Secrets {
    /// Opens or initialises the private secrets database under `data/private/secrets.sqlite`.
    ///
    /// Parameters:
    /// - `data`: Root application data directory.
    ///
    /// Returns:
    /// - `Ok(Secrets)` after verifying restrictive permissions and table creation.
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

    /// Opens a connection to the private secrets database with `secure_delete=ON`.
    fn connect(&self) -> rusqlite::Result<Connection> {
        let db = Connection::open(&self.0)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA secure_delete=ON;")?;
        Ok(db)
    }

    /// Retrieves a named secret value if stored.
    pub fn get(&self, name: &str) -> rusqlite::Result<Option<String>> {
        self.connect()?
            .query_row("SELECT value FROM secrets WHERE name=?1", [name], |row| {
                row.get(0)
            })
            .optional()
    }

    /// Inserts, updates, or deletes (`value == None`) a named secret.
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

/// Hashes a workspace password with Argon2 and a random 128-bit salt.
///
/// Parameters:
/// - `password`: Candidate plaintext password (16–256 bytes).
///
/// Returns:
/// - `Ok(String)` PHC-encoded Argon2 hash, or an error if bounds fail.
pub fn hash_password(password: &str) -> StartupResult<String> {
    if !(MIN_PASSWORD_BYTES..=MAX_PASSWORD_BYTES).contains(&password.len()) {
        return Err("Use a workspace password of 1–256 bytes.".into());
    }
    let salt = SaltString::encode_b64(&rand::random::<[u8; 16]>())
        .map_err(|_| "Could not create a password salt.")?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| "Could not hash the password.".into())
}

/// Validates that a cloud/Railway password is strong enough to resist guessing.
///
/// Requires at least 12 characters with 3+ character classes (lowercase,
/// uppercase, digit, symbol), or a 16+ character passphrase with 2+ classes,
/// and rejects passwords containing the username.
pub fn check_password_strength(
    password: &str,
    username: Option<&str>,
) -> std::result::Result<(), &'static str> {
    if password.len() > MAX_PASSWORD_BYTES {
        return Err("Keep the workspace password within 256 bytes.");
    }
    let char_count = password.chars().count();
    if char_count < 12 {
        return Err("Use at least 12 characters for a cloud workspace password.");
    }
    if let Some(user) = username.map(str::trim).filter(|value| value.len() >= 3)
        && password
            .to_ascii_lowercase()
            .contains(&user.to_ascii_lowercase())
    {
        return Err("Choose a password that does not contain your username.");
    }
    let has_lower = password.chars().any(char::is_lowercase);
    let has_upper = password.chars().any(char::is_uppercase);
    let has_digit = password.chars().any(|ch| ch.is_ascii_digit());
    let has_symbol = password
        .chars()
        .any(|ch| !ch.is_alphanumeric() && !ch.is_control());
    let classes = usize::from(has_lower)
        + usize::from(has_upper)
        + usize::from(has_digit)
        + usize::from(has_symbol);
    let strong = (char_count >= 16 && classes >= 2) || (char_count >= 12 && classes >= 3);
    if !strong {
        return Err(
            "Use a stronger password: 12+ characters with at least 3 of lowercase, uppercase, numbers, and symbols (or a 16+ character passphrase).",
        );
    }
    Ok(())
}

/// Verifies a plaintext password against a stored PHC-encoded Argon2 hash.
pub fn verify_password(hash: &str, password: &str) -> bool {
    password.len() <= MAX_PASSWORD_BYTES
        && PasswordHash::new(hash).is_ok_and(|parsed| {
            Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .is_ok()
        })
}

/// Validates that a provider API key is non-empty, ASCII graphic, and within 4096 bytes.
pub fn valid_provider_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_PROVIDER_KEY_BYTES
        && key.bytes().all(|byte| byte.is_ascii_graphic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_verifies_and_enforces_password_length() {
        assert!(hash_password("").is_err());
        assert!(hash_password(&"x".repeat(257)).is_err());
        let short = "pass";
        let short_hash = hash_password(short).unwrap();
        assert!(verify_password(&short_hash, short));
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

    #[test]
    fn enforces_cloud_password_strength_rules() {
        assert!(check_password_strength("Short1!", None).is_err());
        assert!(check_password_strength("alllowercaseonly", None).is_err());
        assert!(check_password_strength("AlexSuperPass99!", Some("alex")).is_err());
        assert!(check_password_strength("DockOdds-2026!", Some("alex")).is_ok());
        assert!(check_password_strength("correct-horse-battery-staple", Some("alex")).is_ok());
    }
}
