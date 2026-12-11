use std::{
    env,
    ffi::{CString, c_char},
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

unsafe extern "C" {
    fn dbzed_keychain_store(account: *const c_char, password: *const c_char) -> i32;
    fn dbzed_keychain_read(account: *const c_char, password: *mut c_char, capacity: usize) -> i32;
    fn dbzed_keychain_remove(account: *const c_char);
    fn dbzed_read_password(password: *mut c_char, capacity: usize) -> i32;
    fn dbzed_path_digest(path: *const u8, length: u32, digest: *mut u8);
}

pub enum Transport {
    VerifiedTls(PathBuf),
    Loopback,
    Socket(PathBuf),
}

pub struct Profile {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub database: String,
    pub transport: Transport,
    pub credential: Option<String>,
}

impl Profile {
    fn decode(name: &str, contents: &str) -> Result<Self, String> {
        let fields: std::collections::HashMap<_, _> = contents
            .lines()
            .map(|line| line.split_once('=').ok_or("Invalid profile field."))
            .collect::<Result<_, _>>()?;
        let field = |key| {
            fields
                .get(key)
                .copied()
                .ok_or_else(|| format!("Missing profile field {key}."))
        };
        if field("driver")? != "mysql" {
            return Err("Unsupported database driver.".into());
        }

        let host = field("host")?.to_owned();
        let transport = match field("transport")? {
            "verify-identity" => Transport::VerifiedTls(absolute_path(field("transport_path")?)?),
            "loopback" if matches!(host.as_str(), "127.0.0.1" | "::1") => Transport::Loopback,
            "socket" => Transport::Socket(absolute_path(field("transport_path")?)?),
            _ => {
                return Err(
                    "Invalid connection transport. Plain TCP requires a loopback address.".into(),
                );
            }
        };
        let profile = Self {
            name: name.to_owned(),
            host,
            port: parse_port(field("port")?)?,
            user: field("user")?.to_owned(),
            database: field("database")?.to_owned(),
            transport,
            credential: fields
                .get("credential")
                .filter(|value| !value.is_empty())
                .map(|value| (*value).to_owned()),
        };
        for value in [&profile.host, &profile.user, &profile.database] {
            if value.is_empty() || value.chars().any(char::is_control) {
                return Err(
                    "Host, user and database require nonempty values without control characters."
                        .into(),
                );
            }
        }
        Ok(profile)
    }

    fn encode(&self) -> String {
        let (transport, transport_path) = match &self.transport {
            Transport::VerifiedTls(path) => ("verify-identity", path.to_string_lossy()),
            Transport::Loopback => ("loopback", "".into()),
            Transport::Socket(path) => ("socket", path.to_string_lossy()),
        };
        format!(
            "driver=mysql\nhost={}\nport={}\nuser={}\ndatabase={}\ntransport={transport}\ntransport_path={transport_path}\ncredential={}\n",
            self.host,
            self.port,
            self.user,
            self.database,
            self.credential.as_deref().unwrap_or("")
        )
    }
}

pub struct Store {
    root: PathBuf,
    worktree_key: String,
}

impl Store {
    pub fn open() -> Result<Self, String> {
        let root = match env::var_os("DBZED_CONFIG_DIR") {
            Some(path) if Path::new(&path).is_absolute() => PathBuf::from(path),
            Some(_) => return Err("DBZED_CONFIG_DIR must be an absolute path.".into()),
            None => PathBuf::from(env::var_os("HOME").ok_or("HOME is unset.")?)
                .join("Library/Application Support/DBZed"),
        };
        let worktree = match env::var_os("ZED_WORKTREE_ROOT").filter(|path| !path.is_empty()) {
            Some(path) => PathBuf::from(path),
            None => env::current_dir().map_err(|error| error.to_string())?,
        };
        let worktree = worktree
            .canonicalize()
            .map_err(|error| format!("Resolve worktree: {error}"))?;
        let mut digest = [0; 32];
        let worktree_bytes = worktree.as_os_str().as_bytes();
        let length =
            u32::try_from(worktree_bytes.len()).map_err(|_| "Worktree path is too long.")?;
        unsafe { dbzed_path_digest(worktree_bytes.as_ptr(), length, digest.as_mut_ptr()) };
        Ok(Self {
            root,
            worktree_key: hex(&digest),
        })
    }

    pub fn profile_names(&self) -> Result<Vec<String>, String> {
        let entries = match fs::read_dir(self.root.join("profiles")) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(format!("List profiles: {error}")),
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let file_name = entry.file_name();
            if let Some(name) = file_name
                .to_str()
                .and_then(|name| name.strip_suffix(".profile"))
                && valid_name(name)
                && entry
                    .file_type()
                    .map_err(|error| error.to_string())?
                    .is_file()
            {
                names.push(name.to_owned());
            }
        }
        names.sort();
        Ok(names)
    }

    fn profile_path(&self, name: &str) -> Result<PathBuf, String> {
        if !valid_name(name) {
            return Err(
                "Use 1–48 lowercase letters, digits, hyphens or underscores for the profile name."
                    .into(),
            );
        }
        Ok(self.root.join("profiles").join(format!("{name}.profile")))
    }

    pub fn load_profile(&self, name: &str) -> Result<Profile, String> {
        let path = self.profile_path(name)?;
        let contents =
            fs::read_to_string(path).map_err(|error| format!("Read profile {name}: {error}"))?;
        Profile::decode(name, &contents).map_err(|error| format!("Profile {name}: {error}"))
    }

    pub fn add_profile(&self, mut profile: Profile, password: &Password) -> Result<(), String> {
        let path = self.profile_path(&profile.name)?;
        let unique_id = unique_id()?;
        let credential = CString::new(format!("{}-{unique_id}", profile.name)).unwrap();
        if !password.is_empty() {
            let status = unsafe { dbzed_keychain_store(credential.as_ptr(), password.as_ptr()) };
            if status != 0 {
                return Err(format!(
                    "Save password to macOS Keychain (status {status})."
                ));
            }
            profile.credential = Some(credential.to_string_lossy().into_owned());
        }
        if let Err(error) = write_atomically(&path, profile.encode().as_bytes(), false) {
            if profile.credential.is_some() {
                unsafe { dbzed_keychain_remove(credential.as_ptr()) };
            }
            return Err(format!("Save profile {}: {error}", profile.name));
        }
        Ok(())
    }

    fn active_path(&self) -> PathBuf {
        self.root.join("worktrees").join(&self.worktree_key)
    }

    pub fn active_name(&self) -> Result<Option<String>, String> {
        match fs::read_to_string(self.active_path()) {
            Ok(name) => Ok(Some(name)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("Read active connection: {error}")),
        }
    }

    pub fn set_active(&self, name: &str) -> Result<(), String> {
        write_atomically(&self.active_path(), name.as_bytes(), true)
            .map_err(|error| format!("Save active connection: {error}"))
    }
}

pub struct Password([c_char; 1024]);

impl Password {
    pub fn prompt() -> Result<Self, String> {
        let mut password = Self([0; 1024]);
        let success = unsafe { dbzed_read_password(password.0.as_mut_ptr(), password.0.len()) };
        if success == 0 {
            return Err("An interactive terminal is required to enter the password.".into());
        }
        if password.0[password.0.len() - 2] != 0 {
            return Err("Password is too long.".into());
        }
        Ok(password)
    }

    pub fn load(profile: &Profile) -> Result<Self, String> {
        let mut password = Self([0; 1024]);
        if let Some(credential) = &profile.credential {
            let account =
                CString::new(credential.as_str()).map_err(|_| "Invalid Keychain account.")?;
            let status = unsafe {
                dbzed_keychain_read(account.as_ptr(), password.0.as_mut_ptr(), password.0.len())
            };
            if status != 0 {
                return Err(format!(
                    "Read password for {} from macOS Keychain (status {status}). Check that your Keychain is unlocked and the entry exists.",
                    profile.name
                ));
            }
        }
        Ok(password)
    }

    pub fn as_ptr(&self) -> *const c_char {
        self.0.as_ptr()
    }

    fn is_empty(&self) -> bool {
        self.0[0] == 0
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        // Volatile writes keep clearing the buffer even in optimized builds.
        for byte in &mut self.0 {
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
    }
}

pub fn valid_name(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

pub fn absolute_path(value: &str) -> Result<PathBuf, String> {
    if Path::new(value).is_absolute() && !value.chars().any(char::is_control) {
        Ok(PathBuf::from(value))
    } else {
        Err("Enter an absolute path without control characters.".into())
    }
}

pub fn parse_port(value: &str) -> Result<u16, String> {
    match value.parse::<u16>() {
        Ok(port) if port != 0 => Ok(port),
        _ => Err("Enter a TCP port from 1 through 65535.".into()),
    }
}

pub fn hex(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        write!(encoded, "{byte:02x}").unwrap();
    }
    encoded
}

fn unique_id() -> Result<String, String> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?;
    Ok(format!("{}-{}", std::process::id(), timestamp.as_nanos()))
}

fn write_atomically(path: &Path, contents: &[u8], replace: bool) -> io::Result<()> {
    let directory = path.parent().expect("state file has a parent directory");
    DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(directory)?;
    let temporary_path = directory.join(format!(".{}", unique_id().map_err(io::Error::other)?));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary_path)?;
    let result = (|| {
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        if replace {
            fs::rename(&temporary_path, path)
        } else {
            fs::hard_link(&temporary_path, path)
        }
    })();
    let _ = fs::remove_file(temporary_path);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_profiles_and_selects_connections_independently() {
        let root = env::temp_dir().join(format!("dbzed-store-test-{}", unique_id().unwrap()));
        let first = Store {
            root: root.clone(),
            worktree_key: "worktree-a".into(),
        };
        let second = Store {
            root: root.clone(),
            worktree_key: "worktree-b".into(),
        };
        let profile = |name: &str, port| Profile {
            name: name.into(),
            host: "127.0.0.1".into(),
            port,
            user: "developer".into(),
            database: "db=example".into(),
            transport: Transport::Loopback,
            credential: None,
        };
        let password = Password([0; 1024]);
        first
            .add_profile(profile("local", 3306), &password)
            .unwrap();
        second
            .add_profile(profile("sandbox", 3307), &password)
            .unwrap();
        assert!(
            first
                .add_profile(profile("local", 3308), &password)
                .is_err()
        );
        first.set_active("local").unwrap();
        second.set_active("sandbox").unwrap();

        assert_eq!(first.profile_names().unwrap(), ["local", "sandbox"]);
        assert_eq!(first.active_name().unwrap().as_deref(), Some("local"));
        assert_eq!(second.active_name().unwrap().as_deref(), Some("sandbox"));
        let saved_profile = first.load_profile("local").unwrap();
        assert_eq!(saved_profile.port, 3306);
        assert_eq!(saved_profile.database, "db=example");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_remote_cleartext_profiles_and_relative_certificate_paths() {
        let base = "driver=mysql\nhost=example.org\nport=3306\nuser=demo\ndatabase=demo";
        assert!(Profile::decode("remote", &format!("{base}\ntransport=loopback")).is_err());
        assert!(
            Profile::decode(
                "remote",
                &format!("{base}\ntransport=verify-identity\ntransport_path=ca.pem")
            )
            .is_err()
        );
    }
}
