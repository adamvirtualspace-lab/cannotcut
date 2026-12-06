//! How a program reaches an editor that is running: the editor listens on this computer only,
//! at a port it writes in a contact file with a secret token; whoever reads that file (the
//! same user) can connect. Over the connection go lines of JSON: first `{"token": ...}`, then
//! requests `{"id": n, "tool": name, "args": {...}}`, each answered by `{"id": n, "ok": answer}`
//! or `{"id": n, "error": message}`.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// The contact file's name, in cannotcut's settings folder.
const CONTACT_FILE: &str = "control.json";

/// Where a running editor can be reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contact {
    pub port: u16,
    pub token: String,
    /// The editor's process.
    pub pid: u32,
}

impl Contact {
    pub fn value(&self) -> Value {
        json!({ "port": self.port, "token": self.token, "pid": self.pid })
    }

    pub fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            port: u16::try_from(value.get("port")?.as_u64()?).ok()?,
            token: value.get("token")?.as_str()?.to_string(),
            pid: u32::try_from(value.get("pid")?.as_u64()?).ok()?,
        })
    }

    /// The contact file's, if there is one.
    pub fn read() -> Option<Self> {
        let text = std::fs::read_to_string(contact_path()?).ok()?;
        Self::from_value(&serde_json::from_str(&text).ok()?)
    }
}

/// The contact file, in cannotcut's settings folder (see [`settings_folder`]).
pub fn contact_path() -> Option<PathBuf> {
    Some(settings_folder()?.join(CONTACT_FILE))
}

/// The file that, beside the program, makes it portable: see [`settings_folder`].
pub const PORTABLE_FILE: &str = "portable.txt";

/// Where cannotcut keeps what it remembers: a `settings` folder beside the program when a
/// `portable.txt` is there too (a copy that runs from a USB stick, say, and leaves nothing on
/// the computer), else `%APPDATA%\cannotcut` on Windows and `~/.config/cannotcut` elsewhere.
pub fn settings_folder() -> Option<PathBuf> {
    let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(PathBuf::from));
    if let Some(folder) = beside
        && folder.join(PORTABLE_FILE).is_file()
    {
        return Some(folder.join("settings"));
    }
    let folder = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else if let Some(config) = std::env::var_os("XDG_CONFIG_HOME") {
        PathBuf::from(config)
    } else {
        PathBuf::from(std::env::var_os("HOME")?).join(".config")
    };
    Some(folder.join("cannotcut"))
}

/// A secret no one else can guess: 128 bits from the system's random keys.
pub fn random_token() -> String {
    let mut token = String::new();
    for round in 0..2u64 {
        let mut hasher = RandomState::new().build_hasher();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_nanos());
        hasher.write_u128(now);
        hasher.write_u32(std::process::id());
        hasher.write_u64(round);
        token.push_str(&format!("{:016x}", hasher.finish()));
    }
    token
}

/// `bytes` in base 64, as MCP takes pictures.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let triple = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for place in 0..4 {
            if place <= chunk.len() {
                out.push(ALPHABET[(triple >> (18 - 6 * place) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_as_everyone_has_it() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn tokens_differ_and_are_long() {
        let (one, two) = (random_token(), random_token());
        assert_eq!(one.len(), 32);
        assert_ne!(one, two);
    }

    #[test]
    fn a_contact_reads_back() {
        let contact = Contact { port: 50123, token: "abc".to_string(), pid: 7 };
        assert_eq!(Contact::from_value(&contact.value()), Some(contact));
    }
}
