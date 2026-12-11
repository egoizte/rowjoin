//! Saved connections and scripts (JSON in the user's settings directory).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DriverKind {
    Postgres,
    MySql,
    Sqlite,
}

impl DriverKind {
    pub const ALL: [DriverKind; 3] = [DriverKind::Postgres, DriverKind::MySql, DriverKind::Sqlite];

    pub fn label(self) -> &'static str {
        match self {
            DriverKind::Postgres => "PostgreSQL",
            DriverKind::MySql => "MySQL / MariaDB",
            DriverKind::Sqlite => "SQLite",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            DriverKind::Postgres => 5432,
            DriverKind::MySql => 3306,
            DriverKind::Sqlite => 0,
        }
    }
}

/// Connection encryption, like `sslmode` in libpq.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SslMode {
    /// No encryption
    Disable,
    /// Encrypt if the server supports it; the certificate is not verified
    #[default]
    Prefer,
    /// Encrypted connection only; the certificate is not verified
    Require,
    /// The server certificate is signed by a trusted CA (the host name is not checked)
    VerifyCa,
    /// The certificate is signed by a trusted CA and issued for exactly this host
    VerifyFull,
}

impl SslMode {
    /// Modes when SSL is on (off is the "Use SSL" checkbox).
    pub const ENABLED: [SslMode; 4] = [SslMode::Prefer, SslMode::Require, SslMode::VerifyCa, SslMode::VerifyFull];

    pub fn label(self) -> String {
        match self {
            SslMode::Disable => t!("conn-ssl-disable"),
            SslMode::Prefer => t!("conn-ssl-prefer"),
            SslMode::Require => t!("conn-ssl-require"),
            SslMode::VerifyCa => t!("conn-ssl-verify-ca"),
            SslMode::VerifyFull => t!("conn-ssl-verify-full"),
        }
    }

    /// Whether the server certificate is verified.
    pub fn verifies(self) -> bool {
        matches!(self, SslMode::VerifyCa | SslMode::VerifyFull)
    }
}

/// SSL files and password ("SSH/SSL" tab).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TlsFiles {
    /// Certificate of the trusted CA (PEM or DER)
    pub ca_file: String,
    /// Also trust certificates from the system store
    pub system_roots: bool,
    /// Client certificate: PEM (then a key is needed) or PKCS#12 (.p12/.pfx, key inside)
    pub client_cert: String,
    /// Client private key in PEM (PKCS#8 or PKCS#1)
    pub client_key: String,
    /// Save the key password in the system store
    pub save_key_password: bool,
    /// Key password entry in the system store; empty means no entry
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key_secret_id: String,
    /// Key password: only while the dialog is open, never written to the file
    #[serde(skip)]
    pub key_password: String,
}

impl Default for TlsFiles {
    fn default() -> Self {
        Self {
            ca_file: String::new(),
            system_roots: true,
            client_cert: String::new(),
            client_key: String::new(),
            save_key_password: true,
            key_secret_id: String::new(),
            key_password: String::new(),
        }
    }
}

impl TlsFiles {
    /// The client certificate is a PKCS#12 archive: key inside, password for the archive.
    pub fn is_pkcs12(&self) -> bool {
        let ext = Path::new(self.client_cert.trim()).extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
        matches!(ext.as_deref(), Some("p12" | "pfx"))
    }

    /// Whether the client key password is needed to connect.
    pub fn needs_key_password(&self) -> bool {
        !self.client_cert.trim().is_empty() && self.is_pkcs12()
    }
}

/// When changes are committed. For a connection this is the default mode: the console and table edits
/// (console result, table tab) can switch it on their own panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TxMode {
    /// Every query and every batch of edits is committed immediately (autocommit)
    #[default]
    Auto,
    /// Console queries and written edits accumulate in a transaction until "Commit" or "Rollback"
    Manual,
}

impl TxMode {
    pub const ALL: [TxMode; 2] = [TxMode::Auto, TxMode::Manual];

    pub fn label(self) -> String {
        match self {
            TxMode::Auto => t!("conn-tx-auto"),
            TxMode::Manual => t!("conn-tx-manual"),
        }
    }

    /// Short label for the panel button: "Commit: auto".
    pub fn button_label(self) -> String {
        match self {
            TxMode::Auto => t!("tx-button-auto"),
            TxMode::Manual => t!("tx-button-manual"),
        }
    }

    /// What the mode means: a tooltip for the list item.
    pub fn tip(self) -> String {
        match self {
            TxMode::Auto => t!("tx-auto-tip"),
            TxMode::Manual => t!("tx-manual-tip"),
        }
    }
}

/// How the console picks the current schema (search_path in PostgreSQL, current database in MySQL).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SchemaSwitch {
    /// The console schema is remembered and restored before each query: other consoles
    /// on the shared session and reconnects don't disturb it
    #[default]
    Automatic,
    /// The schema changes only by selection in the console (or by a query), never restored
    Manual,
    /// No schema selection in the console
    Disable,
}

impl SchemaSwitch {
    pub const ALL: [SchemaSwitch; 3] = [SchemaSwitch::Automatic, SchemaSwitch::Manual, SchemaSwitch::Disable];

    pub fn label(self) -> String {
        match self {
            SchemaSwitch::Automatic => t!("conn-switch-auto"),
            SchemaSwitch::Manual => t!("conn-switch-manual"),
            SchemaSwitch::Disable => t!("conn-switch-off"),
        }
    }
}

/// How many sessions (server connections) a connection opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionMode {
    /// One session for everything: consoles, tables and the tree
    #[default]
    Single,
    /// A shared session plus a separate one for reading structure (tree, columns, DDL): a long query doesn't block the tree
    Introspection,
    /// Each console gets its own session: its own transactions, schema and long queries
    Dedicated,
}

impl SessionMode {
    pub const ALL: [SessionMode; 3] = [SessionMode::Single, SessionMode::Introspection, SessionMode::Dedicated];

    pub fn label(self) -> String {
        match self {
            SessionMode::Single => t!("conn-sessions-single"),
            SessionMode::Introspection => t!("conn-sessions-introspection"),
            SessionMode::Dedicated => t!("conn-sessions-dedicated"),
        }
    }
}

/// The "Options" tab of a connection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConnOptions {
    /// Read-only session (on the server), table edits disabled
    pub read_only: bool,
    pub tx: TxMode,
    pub switch_schema: SchemaSwitch,
    /// Session time zone (`Europe/Moscow`, `+03:00`); empty means as on the server
    pub time_zone: String,
    /// Check the link with a query every `keep_alive_secs` while the session is idle
    pub keep_alive: bool,
    pub keep_alive_secs: u32,
    /// Close the session after `auto_disconnect_secs` of idle time (not with an open transaction)
    pub auto_disconnect: bool,
    pub auto_disconnect_secs: u32,
    pub sessions: SessionMode,
    /// Queries after each connect (each session)
    pub startup_script: String,
}

impl Default for ConnOptions {
    fn default() -> Self {
        Self {
            read_only: false,
            tx: TxMode::Auto,
            switch_schema: SchemaSwitch::Automatic,
            time_zone: String::new(),
            keep_alive: false,
            keep_alive_secs: 60,
            auto_disconnect: false,
            auto_disconnect_secs: 300,
            sessions: SessionMode::Single,
            startup_script: String::new(),
        }
    }
}

/// The connection's SSH tunnel: which SSH config and which local port.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshTunnel {
    pub enabled: bool,
    /// Config number in `Store::ssh`
    pub config: Option<u64>,
    /// Tunnel local port; 0 lets the system choose
    pub local_port: u16,
}

/// How to log in to the SSH server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SshAuth {
    #[default]
    Password,
    /// Private key from a file (passphrase if the key is encrypted)
    KeyPair,
    /// Keys from the agent: OpenSSH (ssh-agent service) or Pageant
    Agent,
}

impl SshAuth {
    pub const ALL: [SshAuth; 3] = [SshAuth::Password, SshAuth::KeyPair, SshAuth::Agent];

    pub fn label(self) -> String {
        match self {
            SshAuth::Password => t!("ssh-auth-password"),
            SshAuth::KeyPair => t!("ssh-auth-key"),
            SshAuth::Agent => t!("ssh-auth-agent"),
        }
    }

    /// Short tag in the config list: `user@host:22 key`.
    pub fn short(self) -> &'static str {
        match self {
            SshAuth::Password => "password",
            SshAuth::KeyPair => "key",
            SshAuth::Agent => "agent",
        }
    }
}

/// SSH config: one per jump host, shared by any connection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshConfig {
    pub id: u64,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: SshAuth,
    /// Private key file (for `SshAuth::KeyPair`)
    pub key_file: String,
    /// Save the password or passphrase in the system store
    pub save_secret: bool,
    /// Password entry in the system store; empty means no entry
    #[serde(skip_serializing_if = "String::is_empty")]
    pub secret_id: String,
    /// Password or passphrase: only while the dialog is open, never written to the file
    #[serde(skip)]
    pub secret: String,
}

impl Default for SshConfig {
    fn default() -> Self {
        Self {
            id: 0,
            host: String::new(),
            port: 22,
            user: String::new(),
            auth: SshAuth::Password,
            key_file: String::new(),
            save_secret: true,
            secret_id: String::new(),
            secret: String::new(),
        }
    }
}

impl SshConfig {
    /// `user@host:port key`, as in the selection list.
    pub fn label(&self) -> String {
        format!("{}@{}:{} {}", self.user, self.host, self.port, self.auth.short())
    }

    /// Whether a password is needed to log in. For a key: if the key file is encrypted.
    pub fn needs_secret(&self) -> bool {
        match self.auth {
            SshAuth::Password => true,
            SshAuth::KeyPair => crate::db::ssh::key_is_encrypted(&self.key_file),
            SshAuth::Agent => false,
        }
    }
}

/// Connection color: highlights it in the tree, tabs and panels (like a "source color" in an IDE).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnColor {
    #[default]
    None,
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Violet,
}

impl ConnColor {
    pub const ALL: [ConnColor; 7] =
        [ConnColor::None, ConnColor::Red, ConnColor::Orange, ConnColor::Yellow, ConnColor::Green, ConnColor::Blue, ConnColor::Violet];

    pub fn label(self) -> String {
        match self {
            ConnColor::None => t!("conn-color-none"),
            ConnColor::Red => t!("conn-color-red"),
            ConnColor::Orange => t!("conn-color-orange"),
            ConnColor::Yellow => t!("conn-color-yellow"),
            ConnColor::Green => t!("conn-color-green"),
            ConnColor::Blue => t!("conn-color-blue"),
            ConnColor::Violet => t!("conn-color-violet"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConnectionConfig {
    pub id: u64,
    pub name: String,
    pub driver: DriverKind,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub database: String,
    #[serde(default)]
    pub user: String,
    /// Plain-text password from old configs only: at startup it is moved to the system
    /// store (see `secrets`). It stays in the file only if the system has no store and the connection
    /// hasn't changed since. The password is not kept here in memory.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    /// Whether to save the password in the system store (in old configs, in this file)
    #[serde(default)]
    pub save_password: bool,
    /// Password entry name in the system store; empty means no entry
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub secret_id: String,
    #[serde(default)]
    pub ssl: SslMode,
    /// SSL certificates and key
    #[serde(default)]
    pub tls: TlsFiles,
    /// SSH tunnel to the database server
    #[serde(default)]
    pub ssh: SshTunnel,
    /// Session options: read-only, transactions, time zone, startup script, etc.
    #[serde(default)]
    pub options: ConnOptions,
    /// Path to the SQLite file
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub color: ConnColor,
    /// The MySQL server turned out to be MariaDB. This isn't a setting: the flag is learned from the version
    /// on connect and remembered so the tree icon is right even before connecting.
    #[serde(default, skip_serializing_if = "is_false")]
    pub mariadb: bool,
    /// Folder in the connection tree; empty means no folder
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    /// Which schemas to show in the tree; empty means all
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visible_schemas: Vec<String>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Percent-encoding of a URL part: everything except letters, digits and `-._~`.
fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (b.get(i + 1).and_then(|&c| hex(c)), b.get(i + 2).and_then(|&c| hex(c)))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// SSL mode from a connection string parameter (`sslmode` libpq, `ssl-mode` MySQL, `useSSL`/`ssl` JDBC).
fn ssl_from_param(key: &str, value: &str) -> Option<SslMode> {
    let v = value.to_ascii_lowercase().replace('_', "-");
    match key {
        "sslmode" | "ssl-mode" | "sslMode" => match v.as_str() {
            "disable" | "disabled" => Some(SslMode::Disable),
            "allow" | "prefer" | "preferred" => Some(SslMode::Prefer),
            "require" | "required" => Some(SslMode::Require),
            "verify-ca" => Some(SslMode::VerifyCa),
            "verify-full" | "verify-identity" => Some(SslMode::VerifyFull),
            _ => None,
        },
        "useSSL" | "ssl" => match v.as_str() {
            "true" | "1" => Some(SslMode::Require),
            "false" | "0" => Some(SslMode::Disable),
            _ => None,
        },
        _ => None,
    }
}

/// What was read from the connection string.
#[derive(Debug, Default, PartialEq)]
struct UrlParts {
    driver: Option<DriverKind>,
    mariadb: bool,
    host: Option<String>,
    port: Option<u16>,
    database: Option<String>,
    user: Option<String>,
    password: Option<String>,
    ssl: Option<SslMode>,
    path: Option<String>,
}

/// Parse a connection string: `postgresql://user:pass@host:5432/db?sslmode=require`, `mysql://…`, `mariadb://…`,
/// the same with `jdbc:`, `sqlite:path`, and also `host=… port=… dbname=…` (libpq format).
fn parse_url(s: &str) -> Result<UrlParts, String> {
    let s = s.trim();
    let bad = || t!("conn-url-bad");
    let lower = s.to_ascii_lowercase();
    let s = if lower.starts_with("jdbc:") { &s[5..] } else { s };
    let lower = s.to_ascii_lowercase();
    // SQLite: sqlite:path, sqlite:///C:/path, sqlite::memory:
    for prefix in ["sqlite3:", "sqlite:"] {
        if lower.starts_with(prefix) {
            let mut path = s[prefix.len()..].split(['?', '#']).next().unwrap_or("");
            if let Some(p) = path.strip_prefix("//") {
                path = p;
            }
            // /C:/… is a Windows path after the three-slash scheme
            let b = path.as_bytes();
            if b.len() > 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
                path = &path[1..];
            }
            if path.is_empty() {
                return Err(bad());
            }
            return Ok(UrlParts { driver: Some(DriverKind::Sqlite), path: Some(url_decode(path)), ..Default::default() });
        }
    }
    let mut p = UrlParts::default();
    let Some((scheme, rest)) = s.split_once("://") else {
        // libpq: key=value separated by spaces, values in single quotes when needed
        if !s.contains('=') {
            return Err(bad());
        }
        p.driver = Some(DriverKind::Postgres);
        let mut chars = s.chars().peekable();
        loop {
            while chars.next_if(|c| c.is_whitespace()).is_some() {}
            let key: String = std::iter::from_fn(|| chars.next_if(|&c| c != '=' && !c.is_whitespace())).collect();
            if key.is_empty() {
                break;
            }
            while chars.next_if(|c| c.is_whitespace()).is_some() {}
            if chars.next() != Some('=') {
                return Err(bad());
            }
            while chars.next_if(|c| c.is_whitespace()).is_some() {}
            let mut value = String::new();
            if chars.next_if_eq(&'\'').is_some() {
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => value.extend(chars.next()),
                        '\'' => break,
                        c => value.push(c),
                    }
                }
            } else {
                value = std::iter::from_fn(|| chars.next_if(|c| !c.is_whitespace())).collect();
            }
            match key.as_str() {
                "host" | "hostaddr" => p.host = Some(value),
                "port" => p.port = Some(value.parse().map_err(|_| bad())?),
                "dbname" => p.database = Some(value),
                "user" => p.user = Some(value),
                "password" => p.password = Some(value),
                k => p.ssl = ssl_from_param(k, &value).or(p.ssl),
            }
        }
        return Ok(p);
    };
    match scheme.to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" | "pgsql" => p.driver = Some(DriverKind::Postgres),
        "mysql" | "mysqlx" => p.driver = Some(DriverKind::MySql),
        "mariadb" => {
            p.driver = Some(DriverKind::MySql);
            p.mariadb = true;
        }
        _ => return Err(t!("conn-url-scheme", scheme = scheme.to_string())),
    }
    let rest = rest.split('#').next().unwrap_or("");
    let (main, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (authority, path) = main.split_once('/').unwrap_or((main, ""));
    // the password may contain "@" unencoded, so the host follows the last one
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };
    if let Some(u) = userinfo {
        match u.split_once(':') {
            Some((user, pass)) => {
                p.user = Some(url_decode(user));
                p.password = Some(url_decode(pass));
            }
            None => p.user = Some(url_decode(u)),
        }
    }
    // several hosts (h1,h2:5433): take the first
    let hostport = hostport.split(',').next().unwrap_or("");
    let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
        let (h, tail) = v6.split_once(']').ok_or_else(bad)?;
        (h, tail.strip_prefix(':'))
    } else {
        match hostport.rsplit_once(':') {
            Some((h, port)) => (h, Some(port)),
            None => (hostport, None),
        }
    };
    if !host.is_empty() {
        p.host = Some(url_decode(host));
    }
    if let Some(port) = port.filter(|s| !s.is_empty()) {
        p.port = Some(port.parse().map_err(|_| bad())?);
    }
    let db = url_decode(path.trim_end_matches('/'));
    if !db.is_empty() {
        p.database = Some(db);
    }
    for kv in query.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        let v = url_decode(v);
        match k {
            "user" => p.user = Some(v),
            "password" => p.password = Some(v),
            "dbname" | "database" if p.database.is_none() => p.database = Some(v),
            k => p.ssl = ssl_from_param(k, &v).or(p.ssl),
        }
    }
    Ok(p)
}

impl ConnectionConfig {
    pub fn new(id: u64, driver: DriverKind) -> Self {
        Self {
            id,
            name: String::new(),
            driver,
            host: "localhost".into(),
            port: driver.default_port(),
            database: String::new(),
            user: match driver {
                DriverKind::Postgres => "postgres".into(),
                DriverKind::MySql => "root".into(),
                DriverKind::Sqlite => String::new(),
            },
            password: String::new(),
            save_password: crate::secrets::available(),
            secret_id: String::new(),
            ssl: SslMode::Prefer,
            tls: TlsFiles::default(),
            ssh: SshTunnel::default(),
            options: ConnOptions::default(),
            path: String::new(),
            color: ConnColor::None,
            mariadb: false,
            folder: String::new(),
            visible_schemas: Vec::new(),
        }
    }

    /// Connection string without a password: `postgresql://user@host:5432/db?sslmode=require`, `sqlite:path`.
    pub fn url(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let user = if self.user.is_empty() { String::new() } else { format!("{}@", url_encode(&self.user)) };
        let tail = |ssl: Option<&str>, key: &str| ssl.map(|v| format!("?{key}={v}")).unwrap_or_default();
        // no database, no trailing "/"
        let db = if self.database.is_empty() { String::new() } else { format!("/{}", url_encode(&self.database)) };
        match self.driver {
            DriverKind::Sqlite if self.path.trim().is_empty() => "sqlite::memory:".into(),
            DriverKind::Sqlite => format!("sqlite:{}", self.path.trim()),
            DriverKind::Postgres => {
                let ssl = match self.ssl {
                    SslMode::Disable => Some("disable"),
                    SslMode::Prefer => None,
                    SslMode::Require => Some("require"),
                    SslMode::VerifyCa => Some("verify-ca"),
                    SslMode::VerifyFull => Some("verify-full"),
                };
                format!("postgresql://{user}{host}:{}{db}{}", self.port, tail(ssl, "sslmode"))
            }
            DriverKind::MySql => {
                let ssl = match self.ssl {
                    SslMode::Disable => Some("DISABLED"),
                    SslMode::Prefer => None,
                    SslMode::Require => Some("REQUIRED"),
                    SslMode::VerifyCa => Some("VERIFY_CA"),
                    SslMode::VerifyFull => Some("VERIFY_IDENTITY"),
                };
                let scheme = if self.mariadb { "mariadb" } else { "mysql" };
                format!("{scheme}://{user}{host}:{}{db}{}", self.port, tail(ssl, "ssl-mode"))
            }
        }
    }

    /// Fill settings from a connection string. What's missing is taken from the driver defaults
    /// (port, user) or left as is (password, SSL).
    pub fn apply_url(&mut self, url: &str) -> Result<(), String> {
        let p = parse_url(url)?;
        let before = self.driver;
        let driver = p.driver.unwrap_or(before);
        self.driver = driver;
        if driver == DriverKind::Sqlite {
            self.path = p.path.unwrap_or_default();
            return Ok(());
        }
        // the MariaDB flag is refined from the server version on connect
        self.mariadb = driver == DriverKind::MySql && p.mariadb;
        self.host = p.host.unwrap_or_else(|| "localhost".into());
        self.port = p.port.unwrap_or(driver.default_port());
        self.database = p.database.unwrap_or_default();
        let default_user = |d: DriverKind| ConnectionConfig::new(0, d).user;
        self.user = match p.user {
            Some(u) => u,
            None if self.user.is_empty() || before != driver && self.user == default_user(before) => default_user(driver),
            None => std::mem::take(&mut self.user),
        };
        if let Some(pw) = p.password {
            self.password = pw;
        }
        if let Some(ssl) = p.ssl {
            self.ssl = ssl;
        }
        Ok(())
    }

    /// Record from the server version whether this is MariaDB (`MariaDB 11.8…` / `MySQL 8.0…`, see `server_version`
    /// in `db/mysql.rs`). Returns `true` if the flag changed and the settings should be saved.
    /// A version that couldn't be parsed (`MySQL ` without a number) is ignored.
    pub fn note_server_version(&mut self, version: &str) -> bool {
        if self.driver != DriverKind::MySql || version.split_whitespace().nth(1).is_none() {
            return false;
        }
        let maria = version.starts_with("MariaDB");
        std::mem::replace(&mut self.mariadb, maria) != maria
    }

    pub fn sqlite(id: u64, path: &str) -> Self {
        let mut c = Self::new(id, DriverKind::Sqlite);
        c.path = path.to_string();
        c.name = std::path::Path::new(path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string());
        c
    }

    /// Line for the tree tooltip: `user@host:port/db` or the file path.
    pub fn summary(&self) -> String {
        match self.driver {
            DriverKind::Sqlite => self.path.clone(),
            _ => format!("{}@{}:{}/{}", self.user, self.host, self.port, self.database),
        }
    }

    /// In-memory database: each session has its own, so there is always a single session.
    pub fn in_memory(&self) -> bool {
        self.driver == DriverKind::Sqlite && matches!(self.path.trim(), "" | ":memory:")
    }

    /// Session mode adjusted for an in-memory database.
    pub fn session_mode(&self) -> SessionMode {
        if self.in_memory() { SessionMode::Single } else { self.options.sessions }
    }

    /// Schema selection in the console: SQLite has no schema databases to switch.
    pub fn schema_switch(&self) -> SchemaSwitch {
        if self.driver == DriverKind::Sqlite { SchemaSwitch::Disable } else { self.options.switch_schema }
    }

    /// Whether the SSH tunnel is used (SQLite has none).
    pub fn uses_ssh(&self) -> bool {
        self.driver != DriverKind::Sqlite && self.ssh.enabled
    }

    /// Same server connection settings? Name, color and the MariaDB flag don't count; passwords
    /// are compared separately.
    pub fn same_endpoint(&self, other: &ConnectionConfig) -> bool {
        let strip = |c: &ConnectionConfig| {
            let mut c = c.clone();
            c.name.clear();
            c.color = ConnColor::None;
            c.mariadb = false;
            c.folder.clear();
            c.visible_schemas.clear();
            c.password.clear();
            c.save_password = false;
            c.secret_id.clear();
            c.tls.key_password.clear();
            c.tls.save_key_password = false;
            c.tls.key_secret_id.clear();
            serde_json::to_string(&c).unwrap_or_default()
        };
        strip(self) == strip(other)
    }
}

/// Interface fonts and scale.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// UI font; empty means pick automatically
    pub ui_font: String,
    pub ui_size: f32,
    /// Editor and table font; empty means pick automatically
    pub code_font: String,
    pub code_size: f32,
    /// Zoom of the whole window (1.0 = 100%)
    pub zoom: f32,
    /// None: choose smoothing by the monitor scale. Old true/false values set it explicitly.
    pub crisp_text: Option<bool>,
}

impl Default for Appearance {
    fn default() -> Self {
        Self { ui_font: String::new(), ui_size: 13.0, code_font: String::new(), code_size: 13.0, zoom: 1.0, crisp_text: None }
    }
}

impl Appearance {
    pub const UI_SIZES: std::ops::RangeInclusive<f32> = 10.0..=24.0;
    pub const CODE_SIZES: std::ops::RangeInclusive<f32> = 9.0..=32.0;

    pub fn clamp(&mut self) {
        self.ui_size = self.ui_size.clamp(*Self::UI_SIZES.start(), *Self::UI_SIZES.end());
        self.code_size = self.code_size.clamp(*Self::CODE_SIZES.start(), *Self::CODE_SIZES.end());
        self.zoom = self.zoom.clamp(0.5, 3.0);
    }
}

/// A whole script in the config: the old format (see `Store::scripts`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SavedScript {
    pub title: String,
    pub conn_id: Option<u64>,
    pub text: String,
}

/// An open script tab. The text lives in the file; here only where it is and what it's connected to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpenScript {
    /// File name in the scripts folder (`scripts_dir`) or a full path outside it
    pub file: String,
    #[serde(default)]
    pub conn_id: Option<u64>,
    /// Console schema selected in its panel
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub connections: Vec<ConnectionConfig>,
    /// Open script tabs in order; the scripts themselves are `.sql` files
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_scripts: Vec<OpenScript>,
    /// Index in `open_scripts` of the script worked on last; it opens at startup
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_script: Option<usize>,
    /// Old format: script text right in the config. At startup scripts from here are moved into files;
    /// only tabs whose file couldn't be written stay here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<SavedScript>,
    #[serde(default)]
    pub next_id: u64,
    #[serde(default)]
    pub dark_theme: bool,
    /// Theme name (see `ui::theme_file`); `dark_theme` picks its light or dark variant.
    /// An unknown name (theme file deleted, theme from a newer version) is kept as is, but the standard theme is shown.
    #[serde(default = "default_theme")]
    pub theme: String,
    /// UI language code (see `i18n`); `None` means follow the system
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default)]
    pub appearance: Appearance,
    /// Export dialog settings (format, folder, options)
    #[serde(default)]
    pub export: crate::export::Prefs,
    /// Import dialog settings (folder, header, NULL text)
    #[serde(default)]
    pub import: crate::import::Prefs,
    /// SSH configs shared by connections
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ssh: Vec<SshConfig>,
    /// Connection folders, including empty ones (a connection's folder is its `folder` field)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
}

fn default_theme() -> String {
    crate::ui::theme_file::STANDARD.to_string()
}

impl Default for Store {
    fn default() -> Self {
        Self {
            connections: Vec::new(),
            open_scripts: Vec::new(),
            active_script: None,
            scripts: Vec::new(),
            next_id: 0,
            dark_theme: false,
            theme: default_theme(),
            language: None,
            appearance: Appearance::default(),
            export: Default::default(),
            import: Default::default(),
            ssh: Vec::new(),
            folders: Vec::new(),
        }
    }
}

impl Store {
    pub fn alloc_id(&mut self) -> u64 {
        let max = self.connections.iter().map(|c| c.id).max().unwrap_or(0);
        self.next_id = self.next_id.max(max) + 1;
        self.next_id
    }

    pub fn conn(&self, id: u64) -> Option<&ConnectionConfig> {
        self.connections.iter().find(|c| c.id == id)
    }

    pub fn ssh_config(&self, id: u64) -> Option<&SshConfig> {
        self.ssh.iter().find(|c| c.id == id)
    }

    /// The SSH config the connection goes through (if the tunnel is enabled).
    pub fn tunnel_of(&self, c: &ConnectionConfig) -> Option<&SshConfig> {
        if !c.uses_ssh() {
            return None;
        }
        self.ssh_config(c.ssh.config?)
    }
}

/// Number for a new SSH config.
pub fn next_ssh_id(list: &[SshConfig]) -> u64 {
    list.iter().map(|c| c.id).max().unwrap_or(0) + 1
}

/// App folder in the user's settings directory (on Windows, `%APPDATA%\RowJoin`).
/// The same name is passed to eframe, so the window position lives there too (`data\app.ron`).
pub const APP_NAME: &str = "RowJoin";
const CONFIG_FILE: &str = "rowjoin.json";

pub(crate) fn app_dir() -> Option<PathBuf> {
    // debug launch with its own settings folder: window checks don't touch the user's settings
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::var_os("ROWJOIN_CONFIG_DIR") {
        return Some(PathBuf::from(dir));
    }
    dirs::config_dir().map(|d| d.join(APP_NAME))
}

pub fn config_path() -> Option<PathBuf> {
    app_dir().map(|d| d.join(CONFIG_FILE))
}

/// Scripts folder: each console tab is a separate `.sql` file in it.
pub fn scripts_dir() -> Option<PathBuf> {
    app_dir().map(|d| d.join("scripts"))
}

pub fn load() -> Store {
    config_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| parse(&s)).unwrap_or_default()
}

/// What gets written to the file: a plain-text password remains only for old connections
/// with "save password" that couldn't be moved to the system store.
fn for_disk(store: &Store) -> Store {
    let mut copy = store.clone();
    for c in &mut copy.connections {
        if !c.save_password {
            c.password.clear();
        }
    }
    copy
}

/// Parse the config; a leading BOM (added by some editors) doesn't get in the way.
fn parse(s: &str) -> Option<Store> {
    serde_json::from_str(s.trim_start_matches('\u{feff}')).ok()
}

pub fn save(store: &Store) -> Result<(), String> {
    // tests don't write the real settings file
    if cfg!(test) {
        return Ok(());
    }
    let path = config_path().ok_or_else(|| t!("error-no-config-dir"))?;
    let json = serde_json::to_string_pretty(&for_disk(store)).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // write to a temp file and rename, so a failure doesn't corrupt the config
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_with_bom_and_old_fields() {
        let json = "\u{feff}{\"connections\":[{\"id\":1,\"name\":\"x\",\"driver\":\"Sqlite\",\"path\":\"a.db\"}]}";
        let st = parse(json).expect("config with a BOM must parse");
        assert_eq!(st.connections.len(), 1);
        assert_eq!(st.connections[0].color, ConnColor::None);
        assert!(!st.dark_theme);
    }

    #[test]
    fn explicit_font_and_smoothing_in_existing_profiles_are_preserved() {
        let st = parse(r#"{"appearance":{"code_font":"Consolas","crisp_text":false}}"#).unwrap();
        assert_eq!(st.appearance.code_font, "Consolas");
        assert_eq!(st.appearance.crisp_text, Some(false));
        assert_eq!(parse("{}").unwrap().appearance.crisp_text, None);
    }

    #[test]
    fn theme_is_saved_by_name_and_unknown_names_are_kept() {
        assert_eq!(parse("{}").unwrap().theme, "Standard");
        assert_eq!(Store::default().theme, "Standard");
        let st = Store { theme: "Catppuccin".into(), dark_theme: true, ..Default::default() };
        let json = serde_json::to_string(&st).unwrap();
        assert!(json.contains(r#""theme":"Catppuccin""#), "{json}");
        let back = parse(&json).unwrap();
        assert_eq!(back.theme, "Catppuccin");
        assert!(back.dark_theme);
        // a custom theme whose file is currently unavailable: the choice isn't lost and connections stay intact
        let st = parse(r#"{"theme":"Solarized","connections":[{"id":1,"name":"x","driver":"Sqlite","path":"a.db"}]}"#).unwrap();
        assert_eq!(st.theme, "Solarized");
        assert_eq!(st.connections.len(), 1);
    }

    #[test]
    fn old_config_gets_default_connection_options() {
        let json =
            r#"{"connections":[{"id":1,"name":"pg","driver":"Postgres","host":"db","port":5432,"database":"app","user":"u","ssl":"Require"}]}"#;
        let store: Store = serde_json::from_str(json).unwrap();
        let c = &store.connections[0];
        assert_eq!(c.ssl, SslMode::Require);
        assert_eq!(c.options, ConnOptions::default());
        assert!(!c.options.read_only && c.options.tx == TxMode::Auto && c.options.sessions == SessionMode::Single);
        assert_eq!((c.options.keep_alive_secs, c.options.auto_disconnect_secs), (60, 300));
        assert!(!c.ssh.enabled && c.tls.system_roots && c.tls.save_key_password);
        assert!(store.ssh.is_empty());
        // an empty SSH config list isn't written to the file, and transient passwords never are
        let mut store = store;
        store.connections[0].tls.key_password = "секрет".into();
        let out = serde_json::to_string(&store).unwrap();
        assert!(!out.contains("\"ssh\":[") && !out.contains("секрет"), "{out}");
    }

    #[test]
    fn connection_strings_fill_the_form() {
        let mut c = ConnectionConfig::new(1, DriverKind::Postgres);
        c.apply_url("postgresql://app%40corp:p%40ss:w@db.local:5433/shop%20db?sslmode=verify-full").unwrap();
        assert_eq!((c.host.as_str(), c.port, c.database.as_str()), ("db.local", 5433, "shop db"));
        assert_eq!((c.user.as_str(), c.password.as_str(), c.ssl), ("app@corp", "p@ss:w", SslMode::VerifyFull));
        // with no password in the string the password stays, and the reverse string omits it
        c.apply_url("postgres://db.local/shop").unwrap();
        assert_eq!((c.port, c.user.as_str(), c.password.as_str()), (5432, "app@corp", "p@ss:w"));
        assert_eq!(c.url(), "postgresql://app%40corp@db.local:5432/shop?sslmode=verify-full");

        // JDBC: a different driver, so the default user is its own too
        let mut c = ConnectionConfig::new(1, DriverKind::Postgres);
        c.apply_url("jdbc:mysql://[::1]:3307/crm?useSSL=false&user=crm").unwrap();
        assert_eq!((c.driver, c.host.as_str(), c.port, c.database.as_str(), c.user.as_str()), (DriverKind::MySql, "::1", 3307, "crm", "crm"));
        assert_eq!(c.ssl, SslMode::Disable);
        assert_eq!(c.url(), "mysql://crm@[::1]:3307/crm?ssl-mode=DISABLED");
        let mut c = ConnectionConfig::new(1, DriverKind::Postgres);
        c.apply_url("mariadb://10.0.0.5").unwrap();
        assert_eq!((c.driver, c.mariadb, c.port, c.user.as_str()), (DriverKind::MySql, true, 3306, "root"));
        assert_eq!(c.url(), "mariadb://root@10.0.0.5:3306", "no database, no trailing slash");
        c.ssl = SslMode::Require;
        let url = c.url();
        let mut back = ConnectionConfig::new(2, DriverKind::Postgres);
        back.apply_url(&url).unwrap();
        assert_eq!((back.host.as_str(), back.database.as_str(), back.ssl, back.mariadb), ("10.0.0.5", "", SslMode::Require, true), "{url}");

        // libpq format
        let mut c = ConnectionConfig::new(1, DriverKind::MySql);
        c.apply_url("host=pg.example port=6432 dbname=app user=report password='a b\\'c' sslmode=require").unwrap();
        assert_eq!((c.driver, c.host.as_str(), c.port, c.database.as_str()), (DriverKind::Postgres, "pg.example", 6432, "app"));
        assert_eq!((c.user.as_str(), c.password.as_str(), c.ssl), ("report", "a b'c", SslMode::Require));

        // SQLite
        let mut c = ConnectionConfig::new(1, DriverKind::Postgres);
        c.apply_url("jdbc:sqlite:///C:/data/demo.db").unwrap();
        assert_eq!((c.driver, c.path.as_str()), (DriverKind::Sqlite, "C:/data/demo.db"));
        assert_eq!(c.url(), "sqlite:C:/data/demo.db");
        c.apply_url("sqlite::memory:").unwrap();
        assert!(c.in_memory());

        let mut c = ConnectionConfig::new(1, DriverKind::Postgres);
        assert!(c.apply_url("oracle://x").is_err());
        assert!(c.apply_url("просто текст").is_err());
        assert!(c.apply_url("postgresql://h:99999/db").is_err());
        assert_eq!(c.host, "localhost", "a failed parse changes nothing");
    }

    #[test]
    fn folder_and_visible_schemas_are_saved_only_when_set() {
        let mut c = ConnectionConfig::new(1, DriverKind::Postgres);
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains("folder") && !json.contains("visible_schemas"), "{json}");
        let before = c.clone();
        c.folder = "Прод".into();
        c.visible_schemas = vec!["public".into()];
        assert!(c.same_endpoint(&before), "folder and schema filter aren't a reason to reconnect");
        let back: ConnectionConfig = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!((back.folder.as_str(), back.visible_schemas.as_slice()), ("Прод", ["public".to_string()].as_slice()));
    }

    #[test]
    fn endpoint_comparison_ignores_name_color_and_passwords() {
        let a = ConnectionConfig::new(1, DriverKind::Postgres);
        let mut b = a.clone();
        b.name = "другое".into();
        b.color = ConnColor::Red;
        b.password = "x".into();
        b.tls.key_password = "y".into();
        assert!(a.same_endpoint(&b));
        b.options.time_zone = "UTC".into();
        assert!(!a.same_endpoint(&b), "session options are a reason to reconnect");
        let mut c = a.clone();
        c.ssh.enabled = true;
        assert!(!a.same_endpoint(&c));
    }

    #[test]
    fn mariadb_flag_follows_the_server_version_and_is_saved_only_when_set() {
        let mut c = ConnectionConfig::new(1, DriverKind::MySql);
        let before = c.clone();
        assert!(c.note_server_version("MariaDB 11.8.2-MariaDB-ubu2404"));
        assert!(c.mariadb);
        assert!(!c.note_server_version("MariaDB 11.8.2-MariaDB-ubu2404"), "unchanged: nothing to save");
        assert!(c.same_endpoint(&before), "the flag is learned on connect: not a reason to reconnect");
        assert!(!c.note_server_version("MySQL "), "version not parsed: the flag is left alone");
        assert!(c.mariadb);
        // the flag is in the file only when set: old configs don't change
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains(r#""mariadb":true"#), "{json}");
        assert!(serde_json::from_str::<ConnectionConfig>(&json).unwrap().mariadb);
        assert!(c.note_server_version("MySQL 8.0.36"));
        assert!(!c.mariadb);
        assert!(!serde_json::to_string(&c).unwrap().contains("mariadb"));
        // other DBMSs never have the flag
        let mut pg = ConnectionConfig::new(2, DriverKind::Postgres);
        assert!(!pg.note_server_version("MariaDB 11.8.2") && !pg.mariadb);
        // a config without the field parses
        let old = parse(r#"{"connections":[{"id":1,"name":"m","driver":"MySql"}]}"#).unwrap();
        assert!(!old.connections[0].mariadb);
    }

    #[test]
    fn session_mode_and_schema_switch_respect_the_driver() {
        let mut mem = ConnectionConfig::sqlite(1, ":memory:");
        mem.options.sessions = SessionMode::Dedicated;
        assert_eq!(mem.session_mode(), SessionMode::Single, "an in-memory database uses a single session");
        assert_eq!(mem.schema_switch(), SchemaSwitch::Disable);
        let mut file = ConnectionConfig::sqlite(2, "C:/db/app.db");
        file.options.sessions = SessionMode::Dedicated;
        assert_eq!(file.session_mode(), SessionMode::Dedicated);
        let mut pg = ConnectionConfig::new(3, DriverKind::Postgres);
        pg.ssh.enabled = true;
        assert!(pg.uses_ssh());
        let mut sq = ConnectionConfig::sqlite(4, "x.db");
        sq.ssh.enabled = true;
        assert!(!sq.uses_ssh(), "SQLite has no tunnel");
        let ssh = SshConfig { host: "jump".into(), user: "me".into(), port: 2222, auth: SshAuth::KeyPair, ..Default::default() };
        assert_eq!(ssh.label(), "me@jump:2222 key");
        assert_eq!(next_ssh_id(&[ssh.clone(), SshConfig { id: 7, ..Default::default() }]), 8);
    }
}
