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

/// Removes the setting, then the kept key, each tried whatever the other did. Says what
/// is left, and what that means.
pub fn remove(dir: &Path) -> Vec<String> {
    let mut left = Vec::new();
    if let Err(e) = forget_setting(dir) {
        left.push(e);
    }
    if let Err(e) = forget_key(dir) {
        left.push(format!("{e}: the old key is still in that file"));
    }
    left
}

/// Removes the setting file. An error says what it means.
pub fn forget_setting(dir: &Path) -> Result<(), String> {
    let file = dir.join(FILE);
    match std::fs::remove_file(&file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!(
            "{}: {e}: the next start opens the outside door again until that file is gone",
            file.display()
        )),
    }
}

fn key_file(dir: &Path) -> PathBuf {
    dir.join(KEY_FILE)
}

/// The key kept from an earlier run, if it is one remora made: 32 hex digits.
pub fn kept_key(dir: &Path) -> Option<String> {
    read_kept_key(dir).ok().flatten()
}

/// Why a kept key is not used.
#[derive(Debug, Clone, PartialEq)]
pub enum Unkept {
    /// It could not be opened or read, as while another program holds it: it may be
    /// fine, so it is worth trying again.
    Unreadable(String),
    /// Others may read it, or its rights could not be read: never used.
    Shared(String),
}

impl std::fmt::Display for Unkept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unkept::Unreadable(e) => write!(f, "it could not be read: {e}"),
            Unkept::Shared(e) => write!(f, "it was not yours alone: {e}"),
        }
    }
}

/// The same, and why a key file that is there is not used: one that others may read
/// never is. A file that is not a key remora made counts as none.
pub fn read_kept_key(dir: &Path) -> Result<Option<String>, Unkept> {
    use std::io::Read;
    let path = key_file(dir);
    let show = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let mut file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Unkept::Unreadable(show(&e))),
    };
    is_private(&file).map_err(|e| Unkept::Shared(show(&e)))?;
    let mut text = String::new();
    if let Err(e) = file.read_to_string(&mut text) {
        return Err(Unkept::Unreadable(show(&e)));
    }
    let key = text.trim();
    Ok((key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit())).then(|| key.to_string()))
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

/// Creates a file that is this user's alone from its first moment, and checks that it
/// is: on unix mode 0600, on Windows rights given at creation (`win`). A file already
/// there is replaced. If the check fails the file is removed again.
pub fn create_private(path: &Path) -> Result<std::fs::File, String> {
    let show = path.display().to_string();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{show}: {e}"))?;
    }
    let _ = std::fs::remove_file(path);
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
    };
    #[cfg(windows)]
    let file = win::own_sid()
        .map_err(std::io::Error::other)
        .and_then(|me| win::create(path, &me));
    let file = file.map_err(|e| format!("{show}: {e}"))?;
    if let Err(e) = is_private(&file) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(format!("{show}: {e}"));
    }
    Ok(file)
}

/// Writes a file that is this user's alone (`create_private`): never readable by others,
/// not even for a moment.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut file = create_private(path)?;
    file.write_all(bytes)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Makes a file that is already there this user's alone, and checks that it is. On
/// unix: mode 0600. On Windows the folder's inherited rights (which in the user's own
/// app data already leave out other users, but not administrators and the system) and
/// any rule of its own are replaced by one rule: this user, full control.
pub fn restrict(path: &Path) -> Result<(), String> {
    let show = path.display().to_string();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("{show}: {e}"))?;
    }
    #[cfg(windows)]
    win::own_sid()
        .and_then(|me| win::set(path, &me))
        .map_err(|e| format!("{show}: {e}"))?;
    check(path).map_err(|e| format!("{show}: {e}"))
}

/// Whether only this user may read the open file. Checked on the file itself, never
/// taken on trust: the same check for a file just made and for a key kept from before.
pub fn is_private(file: &std::fs::File) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = file
            .metadata()
            .map_err(|e| e.to_string())?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            return Err("others may still read it".into());
        }
    }
    #[cfg(windows)]
    win::is_private(file, &win::own_sid()?)?;
    Ok(())
}

/// The same for a file by its name.
fn check(path: &Path) -> Result<(), String> {
    is_private(&std::fs::File::open(path).map_err(|e| e.to_string())?)
}

/// Rights on Windows, through its own security calls: no program is started and no
/// account name is read, so nothing depends on the language of Windows or on how a
/// name is written down. Security ids are compared as such (`EqualSid`), never as text:
/// SDDL writes some of them short, as `SY` for the system or `LA` for the built-in
/// administrator.
#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::Path;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{
        CloseHandle, LocalFree, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
        ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
        SetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        EqualSid, GetAce, GetLengthSid, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
        GetTokenInformation, TokenUser, ACCESS_ALLOWED_ACE, ACL, DACL_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, SECURITY_ATTRIBUTES, SE_DACL_PROTECTED, TOKEN_QUERY,
        TOKEN_USER, UNPROTECTED_DACL_SECURITY_INFORMATION,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, CREATE_NEW, FILE_ALL_ACCESS, FILE_ATTRIBUTE_NORMAL, READ_CONTROL,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// An ACE that allows (`ACCESS_ALLOWED_ACE_TYPE`).
    const ALLOWED: u8 = 0;

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    fn failed(what: &str) -> String {
        format!("{what}: {}", std::io::Error::last_os_error())
    }

    /// Text Windows handed out, freed with `LocalFree`.
    ///
    /// # Safety
    /// `text` is a NUL-terminated string Windows allocated with `LocalAlloc`, not used
    /// after this.
    unsafe fn take_text(text: *mut u16) -> String {
        let mut n = 0;
        // SAFETY: read up to its NUL, which Windows always writes; then freed once.
        unsafe {
            while *text.add(n) != 0 {
                n += 1;
            }
            let out = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
            LocalFree(text.cast());
            out
        }
    }

    /// A security descriptor Windows made, freed when dropped.
    struct Descriptor(*mut c_void);

    impl Drop for Descriptor {
        fn drop(&mut self) {
            // SAFETY: only made from a descriptor Windows allocated for us (below and in
            // `read`), and freed only here, once.
            unsafe { LocalFree(self.0) };
        }
    }

    impl Descriptor {
        fn from_sddl(sddl: &str) -> Result<Self, String> {
            let mut sd = null_mut();
            let text = wide(sddl.as_ref());
            // SAFETY: `text` is NUL-terminated and lives across the call; Windows writes
            // `sd` only on success, and `Descriptor` then frees it.
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    text.as_ptr(),
                    SDDL_REVISION_1,
                    &mut sd,
                    null_mut(),
                )
            };
            match ok != 0 && !sd.is_null() {
                true => Ok(Descriptor(sd)),
                false => Err(failed("security descriptor")),
            }
        }

        /// Its list of rules. An error when there is none, or a null one: given to a file,
        /// a null list would let everyone in.
        fn dacl(&self) -> Result<*mut ACL, String> {
            let (mut present, mut defaulted, mut dacl) = (0, 0, null_mut());
            // SAFETY: `self.0` is a valid descriptor; Windows writes the three outputs,
            // and `dacl` points into the descriptor, which outlives its use.
            let ok = unsafe {
                GetSecurityDescriptorDacl(self.0, &mut present, &mut dacl, &mut defaulted)
            };
            match ok != 0 && present != 0 && !dacl.is_null() {
                true => Ok(dacl),
                false => Err("no list of rules to set".into()),
            }
        }

        /// Its rights as SDDL, to say what is wrong.
        fn sddl(&self) -> String {
            let mut text = null_mut();
            // SAFETY: `self.0` is a valid descriptor; on success Windows hands out a
            // string, which `take_text` frees.
            let ok = unsafe {
                ConvertSecurityDescriptorToStringSecurityDescriptorW(
                    self.0,
                    SDDL_REVISION_1,
                    DACL_SECURITY_INFORMATION,
                    &mut text,
                    null_mut(),
                )
            };
            match ok != 0 && !text.is_null() {
                // SAFETY: a string Windows just handed out, used once.
                true => unsafe { take_text(text) },
                false => "?".into(),
            }
        }
    }

    /// The security id of the user this process runs as, from its token.
    pub fn own_sid() -> Result<Vec<u8>, String> {
        let mut token: HANDLE = null_mut();
        // SAFETY: the pseudo handle of this process needs no closing; the token is
        // written on success and closed below on every path.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(failed("the user's token"));
        }
        let mut len = 0u32;
        // SAFETY: asks only for the size; nothing is written but `len`.
        unsafe { GetTokenInformation(token, TokenUser, null_mut(), 0, &mut len) };
        // u64s, so that the TOKEN_USER at its start is aligned.
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: `buf` holds `len` bytes, the size Windows asked for.
        let ok = unsafe {
            GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len)
        };
        let err = failed("the user's token");
        // SAFETY: the token opened above, closed once.
        unsafe { CloseHandle(token) };
        if ok == 0 || (len as usize) < size_of::<TOKEN_USER>() {
            return Err(err);
        }
        // SAFETY: Windows filled `buf` with a TOKEN_USER, whose SID points into `buf`
        // itself; it is copied out while `buf` lives.
        unsafe {
            let sid = (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            let n = GetLengthSid(sid) as usize;
            Ok(std::slice::from_raw_parts(sid.cast::<u8>(), n).to_vec())
        }
    }

    pub fn sid_text(sid: &[u8]) -> Result<String, String> {
        let mut text = null_mut();
        // SAFETY: `sid` holds a whole SID (from `own_sid`); Windows only reads it, and on
        // success hands out a string.
        match unsafe { ConvertSidToStringSidW(sid.as_ptr() as *mut c_void, &mut text) } {
            0 => Err(failed("security id")),
            // SAFETY: a string Windows just handed out, used once.
            _ => Ok(unsafe { take_text(text) }),
        }
    }

    /// One rule, full control for `sid`, none inherited.
    fn only(sid: &[u8]) -> Result<Descriptor, String> {
        Descriptor::from_sddl(&format!("D:P(A;;FA;;;{})", sid_text(sid)?))
    }

    /// Creates a new file with only `sid`'s rule from the start.
    pub fn create(path: &Path, sid: &[u8]) -> std::io::Result<std::fs::File> {
        let sd = only(sid).map_err(std::io::Error::other)?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: 0,
        };
        let name = wide(path.as_os_str());
        // SAFETY: `name` is NUL-terminated, `attributes` and the descriptor it points to
        // live across the call, which only reads them.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_WRITE | READ_CONTROL,
                // Shared with no one while it is made.
                0,
                &attributes,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a handle just opened and owned by no one else: the file closes it.
        Ok(unsafe { std::fs::File::from_raw_handle(handle) })
    }

    /// Gives a file there already the rights in `sddl`, replacing all it had. Without
    /// `P` its folder's rights are inherited again. Never a null list (`dacl`).
    pub fn set_sddl(path: &Path, sddl: &str) -> Result<(), String> {
        let sd = Descriptor::from_sddl(sddl)?;
        let dacl = sd.dacl()?;
        let name = wide(path.as_os_str());
        // SAFETY: `name` is NUL-terminated; `dacl` is a list inside `sd`, which lives
        // across the call; Windows only reads both.
        let e = unsafe {
            SetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION
                    | match sddl.starts_with("D:P") {
                        true => PROTECTED_DACL_SECURITY_INFORMATION,
                        false => UNPROTECTED_DACL_SECURITY_INFORMATION,
                    },
                null_mut(),
                null_mut(),
                dacl,
                null_mut(),
            )
        };
        match e {
            0 => Ok(()),
            e => Err(format!(
                "its rights: {}",
                std::io::Error::from_raw_os_error(e as i32)
            )),
        }
    }

    /// Gives a file there already only `sid`'s rule.
    pub fn set(path: &Path, sid: &[u8]) -> Result<(), String> {
        set_sddl(path, &format!("D:P(A;;FA;;;{})", sid_text(sid)?))
    }

    /// The rights of an open file, as Windows holds them. The handle needs READ_CONTROL,
    /// which reading or our own `create` gives.
    fn read(file: &std::fs::File) -> Result<(Descriptor, *mut ACL), String> {
        let (mut sd, mut dacl) = (null_mut(), null_mut());
        // SAFETY: the handle is open for as long as `file` is borrowed; Windows writes
        // the two pointers, and `dacl` points into `sd`, which `Descriptor` frees.
        let e = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut sd,
            )
        };
        match e {
            0 => Ok((Descriptor(sd), dacl)),
            e => Err(format!(
                "its rights: {}",
                std::io::Error::from_raw_os_error(e as i32)
            )),
        }
    }

    /// The file's rights as SDDL.
    #[cfg(test)]
    pub fn sddl(file: &std::fs::File) -> Result<String, String> {
        Ok(read(file)?.0.sddl())
    }

    /// Exactly one rule, of the file's own (none inherited, and inheritance off): full
    /// control for `sid`, compared as a security id, never as text. No rules at all (a
    /// NULL DACL) lets everyone in, and a disk that keeps no rights (FAT, exFAT, some
    /// network drives) may take a rule and drop it: both fail here.
    pub fn is_private(file: &std::fs::File, sid: &[u8]) -> Result<(), String> {
        let (sd, dacl) = read(file)?;
        // SAFETY: `sd` is a descriptor Windows made and holds until dropped, `dacl`
        // points into it or is null; one ACE is read only after the count says it is
        // there, and as the type its header names.
        let alone = unsafe {
            let (mut control, mut revision) = (0u16, 0u32);
            GetSecurityDescriptorControl(sd.0, &mut control, &mut revision) != 0
                && control & SE_DACL_PROTECTED != 0
                && !dacl.is_null()
                && (*dacl).AceCount == 1
                && {
                    let mut ace = null_mut();
                    GetAce(dacl, 0, &mut ace) != 0 && {
                        let ace = &*ace.cast::<ACCESS_ALLOWED_ACE>();
                        ace.Header.AceType == ALLOWED
                            && ace.Header.AceFlags == 0
                            && ace.Mask == FILE_ALL_ACCESS
                            && EqualSid(
                                (&ace.SidStart as *const u32).cast_mut().cast(),
                                sid.as_ptr() as *mut c_void,
                            ) != 0
                    }
                }
        };
        match alone {
            true => Ok(()),
            false => Err(format!("others may still read it: {}", sd.sddl())),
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
        assert!(remove(&dir).is_empty());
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
            use super::win;
            // One rule, for this user, and none inherited from the folder.
            let me = win::own_sid().unwrap();
            win::is_private(&std::fs::File::open(&file).unwrap(), &me).unwrap();
            // A file with rules of its own for others, as an elevated program's files
            // have: those go too. Here for the system and for all users.
            let sid = win::sid_text(&me).unwrap();
            let shared = dir.join("shared");
            std::fs::write(&shared, b"x").unwrap();
            win::set_sddl(
                &shared,
                &format!("D:(A;;FA;;;SY)(A;;FR;;;BU)(A;;FA;;;{sid})"),
            )
            .unwrap();
            assert!(win::is_private(&std::fs::File::open(&shared).unwrap(), &me).is_err());
            restrict(&shared).unwrap();
            win::is_private(&std::fs::File::open(&shared).unwrap(), &me).unwrap();
            // Refused: another rule beside this user's, this user's rule inherited or
            // not full control, or only another user's.
            let refused = |sddl: &str| {
                win::set_sddl(&shared, sddl).unwrap();
                let e =
                    win::is_private(&std::fs::File::open(&shared).unwrap(), &me).expect_err(sddl);
                assert!(e.starts_with("others may still read it: D:"), "{e}");
            };
            refused(&format!("D:P(A;;FA;;;{sid})(A;;FR;;;BU)"));
            refused(&format!("D:P(A;;FR;;;{sid})"));
            refused("D:P(A;;FA;;;BU)");
            refused(&format!("D:(A;;FA;;;{sid})"));
            // A user whom SDDL writes short, as CI's built-in administrator is `LA`:
            // compared as a security id, the one rule is found. The system is `SY`.
            let system = {
                let mut sid = std::ptr::null_mut();
                let text: Vec<u16> = "S-1-5-18".encode_utf16().chain(Some(0)).collect();
                assert_ne!(
                    unsafe {
                        windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW(
                            text.as_ptr(),
                            &mut sid,
                        )
                    },
                    0
                );
                let n = unsafe { windows_sys::Win32::Security::GetLengthSid(sid) } as usize;
                let bytes = unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), n) }.to_vec();
                unsafe { windows_sys::Win32::Foundation::LocalFree(sid) };
                bytes
            };
            // Opened while it is still ours: a handle keeps what it was opened with.
            let held = std::fs::File::open(&shared).unwrap();
            win::set(&shared, &system).unwrap();
            let written = win::sddl(&held).unwrap();
            // SDDL names it `SY`, not by its id: a text compare would not find it.
            assert!(
                written.ends_with("(A;;FA;;;SY)") && written.matches('(').count() == 1,
                "{written}"
            );
            win::is_private(&held, &system).unwrap();
            assert!(win::is_private(&held, &me).is_err());
            // Made with the rights from the start: a new file is the system's alone.
            let made = dir.join("made");
            let made = win::create(&made, &system).unwrap();
            win::is_private(&made, &system).unwrap();
            assert!(win::is_private(&made, &me).is_err());
        }
        // A file written before, as `instance.json` is, made this user's alone after.
        let plain = dir.join("plain");
        std::fs::write(&plain, b"x").unwrap();
        restrict(&plain).unwrap();
        #[cfg(windows)]
        super::is_private(&std::fs::File::open(&plain).unwrap()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&plain).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
    #[test]
    fn a_kept_key_that_others_may_read_is_never_used() {
        let dir = std::env::temp_dir()
            .join(crate::test_dir())
            .join("outside-loose");
        let _ = std::fs::remove_dir_all(&dir);
        let key = "0123456789abcdef0123456789abcdef";
        keep_key(&dir, key).unwrap();
        assert_eq!(read_kept_key(&dir), Ok(Some(key.to_string())));
        // Loosened afterwards: everyone may read it.
        let file = dir.join(KEY_FILE);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        #[cfg(windows)]
        {
            let me = win::sid_text(&win::own_sid().unwrap()).unwrap();
            win::set_sddl(&file, &format!("D:P(A;;FA;;;{me})(A;;FR;;;WD)")).unwrap();
        }
        match read_kept_key(&dir) {
            Err(Unkept::Shared(e)) => assert!(e.contains("others may still read it"), "{e}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(kept_key(&dir), None);
    }
}
