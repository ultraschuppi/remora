//! The one outside address the browser view may be reached at (#163): an HTTPS proxy on
//! this machine, such as Tailscale Serve, that hands requests to remora on 127.0.0.1.
//!
//! Requests from outside come in by a door of their own: a second listener, on
//! 127.0.0.1 too, on a port of its own (`port`, `DEFAULT_PORT` unless set), open only
//! while an address is set. What arrives there is from outside, whatever it says about
//! itself; the door decides, never the request (`server.rs`).
//!
//! Set by `remora outside` and kept in `outside.json` in the state folder. While it is
//! set, the key is kept too (`web-key`), so that a bookmark goes on working after a
//! restart. Without it, nothing here applies and the listener checks what it always did.

use std::path::{Path, PathBuf};

/// The outside door's port unless the setting names another: next to remora's own.
pub const DEFAULT_PORT: u16 = 47392;

/// The outside address and who may use it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outside {
    /// `https://box.example.ts.net`: what the browser's Origin must be, exactly.
    pub origin: String,
    /// `box.example.ts.net`: what the Host header must be (`:443` is the same).
    pub host: String,
    /// The one login let in (`Tailscale-User-Login`); needed for a `.ts.net` address.
    pub login: Option<String>,
    /// The port of the outside door on 127.0.0.1, where the proxy hands requests on.
    pub port: u16,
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
        // The port https has anyway: a browser leaves it out of Host and Origin.
        let host = host.strip_suffix(":443").unwrap_or(&host).to_string();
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
            port: DEFAULT_PORT,
        })
    }

    /// The same address with its door on another port: 1 to 65535, never any free one,
    /// as the proxy in front is pointed at exactly this port.
    pub fn on_port(mut self, port: &str) -> Result<Outside, String> {
        self.port = port
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or_else(|| format!("{port:?} is not a port"))?;
        Ok(self)
    }

    /// Whether a Host header names this address: the name in any case, `:443` or not.
    pub fn is_host(&self, host: &str) -> bool {
        let host = host.strip_suffix(":443").unwrap_or(host);
        host.eq_ignore_ascii_case(&self.host)
    }

    /// The link that opens the board through the outside address.
    pub fn link(&self, key: &str) -> String {
        format!("{}/#k={key}", self.origin)
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "address": self.origin, "login": self.login, "port": self.port })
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
    let outside = Outside::parse(address, value["login"].as_str())?;
    match &value["port"] {
        serde_json::Value::Null => Ok(Some(outside)),
        port => outside.on_port(&port.to_string()).map(Some),
    }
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

/// Forgets a kept key: without an address, every start makes a new one. An error says
/// the file is still there.
pub fn forget_key(dir: &Path) -> Result<(), String> {
    let file = key_file(dir);
    match std::fs::remove_file(&file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

/// Writes a file that holds the key so that only this user can read it. It is made
/// empty first, restricted, and checked; only then does the key go in, so it is never
/// readable by others, not even for a moment. If any step fails the file is removed and
/// the write fails: a key is never left where others may read it.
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
    if let Err(e) = restrict(path) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(format!("{show}: {e}"));
    }
    file.write_all(bytes).map_err(|e| format!("{show}: {e}"))
}

/// Makes a file this user's alone, and checks that it is. On unix: mode 0600. On
/// Windows the folder's inherited rights (which in the user's own app data already
/// leave out other users, but not administrators and the system) are replaced by one
/// rule: this user, full control. `icacls` and `whoami` are taken from System32, never
/// from PATH.
pub fn restrict(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let show = path.display().to_string();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("{show}: {e}"))?;
        let mode = std::fs::metadata(path)
            .map_err(|e| format!("{show}: {e}"))?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            return Err(format!("{show}: others may still read it"));
        }
    }
    #[cfg(windows)]
    only_this_user(path)?;
    Ok(())
}

/// A program of Windows itself, by its full path, started without a console window of
/// its own, as every program remora starts.
#[cfg(windows)]
fn system32(program: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let mut command =
        std::process::Command::new(PathBuf::from(root).join("System32").join(program));
    command.creation_flags(0x0800_0000);
    command
}

/// The user remora runs as: its name and security id, from `whoami`.
#[cfg(windows)]
fn this_user() -> Result<(String, String), String> {
    let out = system32("whoami.exe")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .map_err(|e| format!("whoami: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let fields: Vec<&str> = text
        .trim()
        .split("\",\"")
        .map(|field| field.trim_matches('"'))
        .collect();
    match fields.as_slice() {
        [name, sid]
            if sid.starts_with("S-1-")
                && sid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') =>
        {
            Ok((name.to_string(), sid.to_string()))
        }
        _ => Err("whoami did not name this user".into()),
    }
}

/// The access rules on a file as `icacls` lists them: who, and what (`(F)`, `(I)(RX)`).
#[cfg(windows)]
pub fn rules(path: &Path) -> Result<Vec<(String, String)>, String> {
    let out = system32("icacls.exe")
        .arg(path)
        .output()
        .map_err(|e| format!("icacls: {e}"))?;
    if !out.status.success() {
        return Err("icacls could not read its rights".into());
    }
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let shown = path.display().to_string();
    let mut rules = Vec::new();
    for (i, line) in text.lines().filter(|l| l.contains(":(")).enumerate() {
        // The first rule follows the file's name on the same line.
        let line = match i {
            0 => line
                .strip_prefix(shown.as_str())
                .ok_or("icacls listed another file")?,
            _ => line,
        };
        let at = line.rfind(":(").unwrap_or(0);
        rules.push((
            line[..at].trim().to_string(),
            line[at + 1..].trim().to_string(),
        ));
    }
    Ok(rules)
}

/// Makes a file this user's alone: inherited rules gone, this user's own rule full
/// control, and every other rule taken away. A file made by an elevated program, for
/// example, starts with rules of its own for the system and administrators, which no
/// inheritance brought. Then checked: exactly that one rule must be left.
#[cfg(windows)]
fn only_this_user(path: &Path) -> Result<(), String> {
    let (me, sid) = this_user()?;
    let icacls = |args: &[&str]| -> Result<(), String> {
        let out = system32("icacls.exe")
            .arg(path)
            .args(args)
            .output()
            .map_err(|e| format!("icacls: {e}"))?;
        match out.status.success() {
            true => Ok(()),
            false => Err("icacls could not make it this user's alone".into()),
        }
    };
    icacls(&["/inheritance:r", "/grant:r", &format!("*{sid}:F")])?;
    for (who, _) in rules(path)? {
        if !who.eq_ignore_ascii_case(&me) {
            icacls(&["/remove", &who])?;
        }
    }
    // Checked, not trusted.
    let rules = rules(path)?;
    match rules.as_slice() {
        [(who, what)] if who.eq_ignore_ascii_case(&me) && what == "(F)" => Ok(()),
        _ => {
            let listed: Vec<String> = rules.iter().map(|(w, r)| format!("{w}:{r}")).collect();
            Err(format!("others may still read it: {}", listed.join("; ")))
        }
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
        assert_eq!(o.port, DEFAULT_PORT);
        // The Host a browser sends, in any case, with https's own port or without.
        assert!(o.is_host("box.example.ts.net") && o.is_host("BOX.example.ts.net:443"));
        assert!(!o.is_host("box.example.ts.net:8443") && !o.is_host("box.example.ts.net."));
        let with_443 = Outside::parse("https://box.example.ts.net:443", Some("me@example.com"));
        assert_eq!(with_443.unwrap(), o);
        // The door's port: one asked for, never any free one.
        assert_eq!(o.clone().on_port("47400").unwrap().port, 47400);
        for bad in ["0", "", "x", "70000"] {
            assert!(o.clone().on_port(bad).is_err(), "{bad}");
        }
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
        assert_eq!(load(&dir).unwrap(), Some(o.clone()));
        let moved = o.on_port("47400").unwrap();
        save(&dir, &moved).unwrap();
        assert_eq!(load(&dir).unwrap(), Some(moved));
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
            let rules = rules(&file).unwrap();
            assert_eq!(rules.len(), 1, "{rules:?}");
            assert_eq!(rules[0].1, "(F)", "{rules:?}");
            // A file with rules of its own for others, as an elevated program's files
            // have: those go too. Here, the local group of all users may read it.
            let shared = dir.join("shared");
            std::fs::write(&shared, b"x").unwrap();
            let granted = system32("icacls.exe")
                .arg(&shared)
                .args(["/grant", "*S-1-5-32-545:R"])
                .output()
                .unwrap();
            assert!(granted.status.success());
            let before = super::rules(&shared).unwrap();
            assert!(before.iter().any(|(_, what)| what == "(R)"), "{before:?}");
            restrict(&shared).unwrap();
            assert_eq!(super::rules(&shared).unwrap().len(), 1);
        }
        // A file written before, as `instance.json` is, made this user's alone after.
        let plain = dir.join("plain");
        std::fs::write(&plain, b"x").unwrap();
        restrict(&plain).unwrap();
        #[cfg(windows)]
        assert_eq!(rules(&plain).unwrap().len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&plain).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
