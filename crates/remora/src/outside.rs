//! The one outside address the browser view may be reached at (#163): an HTTPS proxy on
//! this machine, such as Tailscale Serve, that hands requests to the listener on
//! 127.0.0.1. The listener still binds 127.0.0.1 only; this names the one other Host it
//! answers, the one Origin it lets open the view through it, and the one login let in.
//!
//! Set by `remora outside` and kept in `outside.json` in the state folder. While it is
//! set, the key is kept too (`web-key`), so that a bookmark goes on working after a
//! restart. Without it, nothing here applies and the listener checks what it always did.

use std::path::{Path, PathBuf};

/// The outside address and who may use it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outside {
    /// `https://box.example.ts.net`: what the browser's Origin must be.
    pub origin: String,
    /// `box.example.ts.net`: what the Host header must be.
    pub host: String,
    /// The one login let in (`Tailscale-User-Login`); needed for a `.ts.net` address.
    pub login: Option<String>,
}

const FILE: &str = "outside.json";
const KEY_FILE: &str = "web-key";

impl Outside {
    /// An address as the user gives it: `https://` and a host name, perhaps a port, and
    /// nothing after it. A Tailscale address needs the login, since anyone a machine was
    /// shared with reaches it too.
    pub fn parse(address: &str, login: Option<&str>) -> Result<Outside, String> {
        let bad = || {
            format!(
                "{address:?} is not an outside address: https:// and a host name, \
                 such as https://box.example.ts.net"
            )
        };
        let rest = address.trim().strip_prefix("https://").ok_or_else(bad)?;
        let host = rest.strip_suffix('/').unwrap_or(rest).to_ascii_lowercase();
        let (name, port) = match host.split_once(':') {
            Some((name, port)) => (name, Some(port)),
            None => (host.as_str(), None),
        };
        let name_ok = !name.is_empty()
            && name.len() <= 253
            && name.contains('.')
            && name
                .split('.')
                .all(|part| !part.is_empty() && !part.starts_with('-') && !part.ends_with('-'))
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
        let port_ok = port.is_none_or(|p| p.parse::<u16>().is_ok_and(|p| p > 0));
        if !name_ok || !port_ok {
            return Err(bad());
        }
        let login = login.map(str::trim);
        if let Some(login) = login {
            let ok = (1..=200).contains(&login.len())
                && !login.chars().any(|c| c.is_whitespace() || c.is_control());
            if !ok {
                return Err(format!("{login:?} is not a login"));
            }
        }
        if name.ends_with(".ts.net") && login.is_none() {
            return Err(
                "a Tailscale address needs the one login let in: --login YOU@EXAMPLE.COM \
                 (the login Tailscale shows for you, usually your email address)"
                    .into(),
            );
        }
        Ok(Outside {
            origin: format!("https://{host}"),
            host,
            login: login.map(str::to_string),
        })
    }

    /// The link that opens the board through the outside address.
    pub fn link(&self, key: &str) -> String {
        format!("{}/#k={key}", self.origin)
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "address": self.origin, "login": self.login })
    }
}

/// The setting in this state folder, if there is one. A file that cannot be read as one
/// is an error: the caller treats it as no address, so nothing more is let in.
pub fn load(dir: &Path) -> Result<Option<Outside>, String> {
    let file = dir.join(FILE);
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    let address = value["address"]
        .as_str()
        .ok_or_else(|| format!("{}: no address", file.display()))?;
    Outside::parse(address, value["login"].as_str()).map(Some)
}

/// Writes the setting; the running remora takes it with `remora ctl outside`.
pub fn save(dir: &Path, outside: &Outside) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let file = dir.join(FILE);
    let text = serde_json::to_string_pretty(&outside.to_json()).unwrap_or_default();
    std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))
}

/// Takes the setting away, and the kept key with it.
pub fn remove(dir: &Path) -> Result<(), String> {
    for name in [FILE, KEY_FILE] {
        let file = dir.join(name);
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", file.display())),
        }
    }
    Ok(())
}

fn key_file(dir: &Path) -> PathBuf {
    dir.join(KEY_FILE)
}

/// The key kept from an earlier run, if it is one remora made: 32 hex digits.
pub fn kept_key(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(key_file(dir)).ok()?;
    let key = text.trim();
    (key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit())).then(|| key.to_string())
}

/// Keeps the key for the next run, readable only by this user (`write_private`).
pub fn keep_key(dir: &Path, key: &str) -> Result<(), String> {
    write_private(&key_file(dir), key.as_bytes())
}

/// Forgets a kept key: without an address, every start makes a new one.
pub fn forget_key(dir: &Path) {
    let _ = std::fs::remove_file(key_file(dir));
}

/// Writes a file that holds the key so that only this user can read it. On unix it is
/// made with mode 0600. On Windows the folder's inherited rights (which in the user's
/// own app data already leave out other users, but not administrators and the system)
/// are replaced by one rule: this user, full control. If that cannot be done the file
/// is removed again and the write fails: a key is never left where others may read it.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let show = path.display().to_string();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{show}: {e}"))?;
    }
    let _ = std::fs::remove_file(path);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|e| format!("{show}: {e}"))?;
    #[cfg(windows)]
    if let Err(e) = only_this_user(path) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(format!("{show}: {e}"));
    }
    file.write_all(bytes).map_err(|e| format!("{show}: {e}"))
}

/// The security id of the user remora runs as, from `whoami`.
#[cfg(windows)]
fn user_sid() -> Result<String, String> {
    let out = std::process::Command::new("whoami")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .map_err(|e| format!("whoami: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.split(',')
        .map(|field| field.trim().trim_matches('"'))
        .find(|field| field.starts_with("S-1-"))
        .filter(|sid| sid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .map(str::to_string)
        .ok_or_else(|| "whoami did not name this user".to_string())
}

#[cfg(windows)]
fn only_this_user(path: &Path) -> Result<(), String> {
    let sid = user_sid()?;
    let out = std::process::Command::new("icacls")
        .arg(path)
        .args(["/inheritance:r", "/grant:r", &format!("*{sid}:F")])
        .output()
        .map_err(|e| format!("icacls: {e}"))?;
    match out.status.success() {
        true => Ok(()),
        false => Err("icacls could not make it this user's alone".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_https_and_a_host_and_a_tailscale_one_needs_the_login() {
        let o = Outside::parse("https://box.example.ts.net", Some("me@example.com")).unwrap();
        assert_eq!(o.origin, "https://box.example.ts.net");
        assert_eq!(o.host, "box.example.ts.net");
        assert_eq!(o.login.as_deref(), Some("me@example.com"));
        assert_eq!(o.link("ab"), "https://box.example.ts.net/#k=ab");
        // A slash at the end and capitals are the same address.
        let same = Outside::parse("https://Box.Example.ts.net/", Some("me@example.com"));
        assert_eq!(same.unwrap(), o);
        // Another proxy may go without a login, and with a port.
        let other = Outside::parse("https://box.example.org:8443", None).unwrap();
        assert_eq!(other.host, "box.example.org:8443");
        assert_eq!(other.login, None);
        let refused = Outside::parse("https://box.example.ts.net", None).unwrap_err();
        assert!(refused.contains("--login"), "{refused}");
        for bad in [
            "http://box.example.ts.net",
            "box.example.ts.net",
            "https://box.example.ts.net/board",
            "https://box.example.ts.net/?k=1",
            "https://me@box.example.ts.net",
            "https://box",
            "https://box.example.ts.net:0",
            "https://box.example.ts.net:99999",
            "https://-box.example.ts.net",
            "https://",
        ] {
            assert!(
                Outside::parse(bad, Some("me@example.com")).is_err(),
                "{bad} let in"
            );
        }
        assert!(Outside::parse("https://box.example.ts.net", Some("me @x")).is_err());
        assert!(Outside::parse("https://box.example.ts.net", Some("")).is_err());
    }

    #[test]
    fn the_setting_and_the_kept_key_come_and_go_together() {
        let dir = std::env::temp_dir()
            .join(crate::test_dir())
            .join("outside-setting");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load(&dir).unwrap(), None);
        let o = Outside::parse("https://box.example.ts.net", Some("me@example.com")).unwrap();
        save(&dir, &o).unwrap();
        assert_eq!(load(&dir).unwrap(), Some(o));
        let key = "0123456789abcdef0123456789abcdef";
        keep_key(&dir, key).unwrap();
        assert_eq!(kept_key(&dir).as_deref(), Some(key));
        remove(&dir).unwrap();
        assert_eq!(load(&dir).unwrap(), None);
        assert_eq!(kept_key(&dir), None);
        // A broken file is an error, which the listener takes as no address.
        std::fs::write(dir.join(FILE), "{").unwrap();
        assert!(load(&dir).is_err());
        // A key file that is not one of remora's keys is no key.
        std::fs::write(dir.join(KEY_FILE), "not a key").unwrap();
        assert_eq!(kept_key(&dir), None);
    }

    #[test]
    fn a_file_with_the_key_is_this_users_alone() {
        let dir = std::env::temp_dir()
            .join(crate::test_dir())
            .join("outside-private");
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("secret");
        write_private(&file, b"key").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"key");
        // Written again, it is still so.
        write_private(&file, b"other").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"other");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        #[cfg(windows)]
        {
            // One rule, for this user; none inherited from the folder.
            let out = std::process::Command::new("icacls")
                .arg(&file)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            let rules = text.lines().filter(|l| l.contains(":(")).count();
            assert_eq!(rules, 1, "{text}");
            assert!(!text.contains("(I)"), "{text}");
        }
    }
}
