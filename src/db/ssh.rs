//! SSH tunnel: a local port on 127.0.0.1 whose connections go through the SSH server
//! to the database server (`direct-tcpip`, like `ssh -L`). The database driver connects to the local port.
//!
//! The tunnel is shared by all sessions of one route (dedicated console sessions, query cancellation —
//! these are new TCP connections through the same port) and lives as long as at least one session lives.
//!
//! The server key is checked against `~/.ssh/known_hosts` and the `known_hosts` in the program folder.
//! An unknown server is remembered in the program's file (like `StrictHostKeyChecking=accept-new`),
//! a changed key is refused: that is what a server substitution looks like.

use crate::config::{SshAuth, SshConfig};
use russh::client::{self, Handle};
use russh::keys::{self, HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;
use tokio::net::TcpListener;

/// How long to wait for the SSH server: TCP, key exchange, and login.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// Known server key files.
#[derive(Clone, Debug, Default)]
pub struct KnownHosts {
    /// The user's OpenSSH file: read-only.
    pub user: Option<PathBuf>,
    /// The program's file: read, and append new servers.
    pub app: Option<PathBuf>,
}

impl KnownHosts {
    #[cfg(not(test))]
    pub fn standard() -> Self {
        Self { user: dirs::home_dir().map(|h| h.join(".ssh").join("known_hosts")), app: crate::config::app_dir().map(|d| d.join("known_hosts")) }
    }

    /// In tests — its own file in a temporary folder: the user's real files are untouched.
    #[cfg(test)]
    pub fn standard() -> Self {
        let dir = std::env::temp_dir().join(format!("rowjoin-test-known-hosts-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        Self { user: None, app: Some(dir.join("known_hosts")) }
    }
}

/// Where to tunnel to, and how.
#[derive(Clone)]
pub struct TunnelSpec {
    pub ssh: SshConfig,
    /// Password or key passphrase.
    pub secret: Option<String>,
    pub target_host: String,
    pub target_port: u16,
    /// 0 means the system picks the port.
    pub local_port: u16,
    pub known_hosts: KnownHosts,
}

impl TunnelSpec {
    fn route(&self) -> String {
        let s = &self.ssh;
        format!("{}@{}:{}|{:?}|{}|{}:{}|{}", s.user, s.host, s.port, s.auth, s.key_file, self.target_host, self.target_port, self.local_port)
    }
}

/// A working tunnel. The last reference closes it.
pub struct Tunnel {
    /// Local address: the database driver connects to it.
    pub local: SocketAddr,
    alive: Arc<AtomicBool>,
    /// The last error opening a channel to the database server (refusal, wrong address) — for the connection error message.
    last_error: Arc<Mutex<Option<String>>>,
    stop: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

impl Tunnel {
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok()?.clone()
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.lock().ok().and_then(|mut s| s.take()) {
            let _ = stop.send(());
        }
    }
}

static OPEN: LazyLock<Mutex<HashMap<String, Weak<Tunnel>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The tunnel for a route: the already open one if it is still alive, otherwise a new one.
pub fn open(spec: TunnelSpec) -> Result<Arc<Tunnel>, String> {
    let route = spec.route();
    // Hold the lock while connecting too: two sessions of one connection must not open two tunnels
    // (with a fixed local port the second one would not open at all).
    let mut open = OPEN.lock().map_err(|e| e.to_string())?;
    open.retain(|_, t| t.upgrade().is_some_and(|t| t.is_alive()));
    if let Some(t) = open.get(&route).and_then(Weak::upgrade) {
        return Ok(t);
    }
    let t = Arc::new(start(spec)?);
    open.insert(route, Arc::downgrade(&t));
    Ok(t)
}

/// Test an SSH configuration: log in to the server without a tunnel. Returns a string for the user.
pub fn test(ssh: &SshConfig, secret: Option<String>) -> Result<String, String> {
    let spec =
        TunnelSpec { ssh: ssh.clone(), secret, target_host: String::new(), target_port: 0, local_port: 0, known_hosts: KnownHosts::standard() };
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let (h, learned) = tokio::time::timeout(CONNECT_TIMEOUT, login(&spec)).await.map_err(|_| t!("ssh-timeout", host = ssh.host.clone()))??;
        let _ = h.disconnect(russh::Disconnect::ByApplication, "", "en").await;
        let who = format!("{}@{}:{}", ssh.user, ssh.host, ssh.port);
        Ok(match learned {
            Some(fp) => t!("ssh-test-ok-new-key", who = who, fingerprint = fp),
            None => t!("ssh-test-ok", who = who),
        })
    })
}

/// The key in the file is encrypted (a passphrase is needed). An unreadable file counts as not encrypted: login will show the error.
pub fn key_is_encrypted(path: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(expand_home(path)) else { return false };
    matches!(keys::decode_secret_key(&text, None), Err(keys::Error::KeyIsEncrypted))
}

/// `~/…` is relative to the home folder.
pub fn expand_home(path: &str) -> PathBuf {
    let p = path.trim();
    match p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        Some(rest) => dirs::home_dir().map(|h| h.join(rest)).unwrap_or_else(|| PathBuf::from(p)),
        None => PathBuf::from(p),
    }
}

fn start(spec: TunnelSpec) -> Result<Tunnel, String> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<SocketAddr, String>>();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let alive = Arc::new(AtomicBool::new(true));
    let last_error = Arc::new(Mutex::new(None));
    let (alive2, last_error2) = (alive.clone(), last_error.clone());
    let host = spec.ssh.host.clone();
    std::thread::Builder::new()
        .name(format!("ssh-tunnel-{}", spec.ssh.host))
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = ready_tx.send(Err(e.to_string()));
                    alive2.store(false, Ordering::SeqCst);
                    return;
                }
            };
            rt.block_on(async move {
                let session = match tokio::time::timeout(CONNECT_TIMEOUT, login(&spec)).await {
                    Ok(Ok((h, _))) => h,
                    Ok(Err(e)) => return drop(ready_tx.send(Err(e))),
                    Err(_) => return drop(ready_tx.send(Err(t!("ssh-timeout", host = spec.ssh.host.clone())))),
                };
                let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, spec.local_port)).await {
                    Ok(l) => l,
                    Err(e) => return drop(ready_tx.send(Err(t!("ssh-local-port-failed", port = spec.local_port, error = e.to_string())))),
                };
                match listener.local_addr() {
                    Ok(a) => {
                        let _ = ready_tx.send(Ok(a));
                    }
                    Err(e) => return drop(ready_tx.send(Err(e.to_string()))),
                }
                forward(session, listener, (spec.target_host, spec.target_port), stop_rx, last_error2).await;
            });
            alive2.store(false, Ordering::SeqCst);
        })
        .map_err(|e| e.to_string())?;
    let local = ready_rx.recv_timeout(CONNECT_TIMEOUT + Duration::from_secs(5)).map_err(|_| t!("ssh-timeout", host = host))??;
    Ok(Tunnel { local, alive, last_error, stop: Mutex::new(Some(stop_tx)) })
}

/// Accepts connections on the local port and forwards each through its own SSH channel.
async fn forward(
    session: Handle<HostCheck>,
    listener: TcpListener,
    target: (String, u16),
    mut stop: tokio::sync::oneshot::Receiver<()>,
    last_error: Arc<Mutex<Option<String>>>,
) {
    let session = Arc::new(session);
    loop {
        tokio::select! {
            _ = &mut stop => break,
            accepted = listener.accept() => {
                let Ok((mut tcp, peer)) = accepted else { continue };
                let (h, (host, port), last_error) = (session.clone(), target.clone(), last_error.clone());
                tokio::spawn(async move {
                    match h.channel_open_direct_tcpip(host.clone(), port as u32, peer.ip().to_string(), peer.port() as u32).await {
                        Ok(channel) => {
                            let mut stream = channel.into_stream();
                            let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                        }
                        Err(e) => {
                            if let Ok(mut l) = last_error.lock() {
                                *l = Some(t!("ssh-channel-failed", target = format!("{host}:{port}"), error = e.to_string()));
                            }
                        }
                    }
                });
            }
            // The SSH connection broke — the tunnel is dead, the next session will open a new one.
            _ = tokio::time::sleep(Duration::from_secs(1)) => {
                if session.is_closed() {
                    break;
                }
            }
        }
    }
    let _ = session.disconnect(russh::Disconnect::ByApplication, "", "en").await;
}

/// Checking the server key against known_hosts.
struct HostCheck {
    host: String,
    port: u16,
    files: KnownHosts,
    /// Why the key was rejected; or the fingerprint of a just-learned key.
    verdict: Arc<Mutex<Verdict>>,
}

#[derive(Default)]
enum Verdict {
    #[default]
    None,
    Rejected(String),
    Learned(String),
}

impl client::Handler for HostCheck {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            *self.verdict.lock().unwrap() = Verdict::Rejected(t!("ssh-host-certificate"));
            return Ok(false);
        };
        let verdict = match check_host(&self.host, self.port, key, &self.files) {
            Ok(HostKey::Known) => Verdict::None,
            Ok(HostKey::Learned(fp)) => Verdict::Learned(fp),
            Err(e) => Verdict::Rejected(e),
        };
        let ok = !matches!(verdict, Verdict::Rejected(_));
        *self.verdict.lock().unwrap() = verdict;
        Ok(ok)
    }
}

pub enum HostKey {
    Known,
    /// The server was seen for the first time, the key is recorded; SHA256 fingerprint.
    Learned(String),
}

/// The server key: whether it is known, whether it has changed. An unknown key is written to the program's file.
pub fn check_host(host: &str, port: u16, key: &PublicKey, files: &KnownHosts) -> Result<HostKey, String> {
    let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
    for path in [&files.user, &files.app].into_iter().flatten().filter(|p| p.exists()) {
        match keys::check_known_hosts_path(host, port, key, path) {
            Ok(true) => return Ok(HostKey::Known),
            Ok(false) => {}
            Err(keys::Error::KeyChanged { line }) => {
                return Err(t!(
                    "ssh-host-key-changed",
                    host = host.to_string(),
                    file = path.display().to_string(),
                    line = line,
                    fingerprint = fingerprint
                ));
            }
            Err(e) => return Err(t!("ssh-known-hosts-failed", file = path.display().to_string(), error = e.to_string())),
        }
    }
    if let Some(app) = &files.app {
        keys::known_hosts::learn_known_hosts_path(host, port, key, app)
            .map_err(|e| t!("ssh-known-hosts-failed", file = app.display().to_string(), error = e.to_string()))?;
    }
    Ok(HostKey::Learned(fingerprint))
}

/// Connect and log in. The second value is the key fingerprint if the server was seen for the first time.
async fn login(spec: &TunnelSpec) -> Result<(Handle<HostCheck>, Option<String>), String> {
    let s = &spec.ssh;
    let config = Arc::new(client::Config {
        // The tunnel idles for hours — check the link rather than closing it for inactivity.
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        inactivity_timeout: None,
        ..Default::default()
    });
    let verdict = Arc::new(Mutex::new(Verdict::None));
    let check = HostCheck { host: s.host.clone(), port: s.port, files: spec.known_hosts.clone(), verdict: verdict.clone() };
    let connected = client::connect(config, (s.host.as_str(), s.port), check).await;
    let learned = match std::mem::take(&mut *verdict.lock().unwrap()) {
        Verdict::Rejected(why) => return Err(why),
        Verdict::Learned(fp) => Some(fp),
        Verdict::None => None,
    };
    let mut h = connected.map_err(|e| t!("ssh-connect-failed", host = format!("{}:{}", s.host, s.port), error = e.to_string()))?;
    let auth_err = |e: russh::Error| t!("ssh-auth-error", error = e.to_string());
    let ok = match s.auth {
        SshAuth::Password => h.authenticate_password(&s.user, spec.secret.clone().unwrap_or_default()).await.map_err(auth_err)?.success(),
        SshAuth::KeyPair => {
            let path = expand_home(&s.key_file);
            let pass = spec.secret.as_deref().filter(|p| !p.is_empty());
            let key = keys::load_secret_key(&path, pass).map_err(|e| match e {
                keys::Error::KeyIsEncrypted => t!("ssh-key-encrypted"),
                e if pass.is_some() && matches!(e, keys::Error::SshKey(_)) => t!("ssh-key-passphrase-wrong", error = e.to_string()),
                e => t!("ssh-key-read-failed", file = path.display().to_string(), error = e.to_string()),
            })?;
            let hash = h.best_supported_rsa_hash().await.ok().flatten().flatten();
            h.authenticate_publickey(&s.user, PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await.map_err(auth_err)?.success()
        }
        SshAuth::Agent => agent_login(&mut h, &s.user).await?,
    };
    if !ok {
        return Err(t!("ssh-auth-failed", who = format!("{}@{}", s.user, s.host), method = s.auth.label()));
    }
    Ok((h, learned))
}

/// Login with agent keys: try keys until the server accepts one of them.
async fn agent_login(h: &mut Handle<HostCheck>, user: &str) -> Result<bool, String> {
    let mut agent = connect_agent().await?;
    let ids = agent.request_identities().await.map_err(|e| t!("ssh-agent-failed", error = e.to_string()))?;
    let keys: Vec<PublicKey> = ids
        .into_iter()
        .filter_map(|id| match id {
            keys::agent::AgentIdentity::PublicKey { key, .. } => Some(key),
            _ => None,
        })
        .collect();
    if keys.is_empty() {
        return Err(t!("ssh-agent-empty"));
    }
    let hash = h.best_supported_rsa_hash().await.ok().flatten().flatten();
    for key in keys {
        match h.authenticate_publickey_with(user, key, hash, &mut agent).await {
            Ok(r) if r.success() => return Ok(true),
            Ok(_) => continue,
            Err(e) => return Err(t!("ssh-agent-failed", error = e.to_string())),
        }
    }
    Ok(false)
}

type DynAgent = keys::agent::client::AgentClient<Box<dyn keys::agent::client::AgentStream + Send + Unpin + 'static>>;

/// The OpenSSH agent (the Windows ssh-agent service), otherwise Pageant.
#[cfg(windows)]
async fn connect_agent() -> Result<DynAgent, String> {
    use keys::agent::client::AgentClient;
    let pipe = std::env::var("SSH_AUTH_SOCK").ok().filter(|p| p.starts_with(r"\\")).unwrap_or_else(|| r"\\.\pipe\openssh-ssh-agent".into());
    let openssh = match AgentClient::connect_named_pipe(&pipe).await {
        Ok(a) => return Ok(a.dynamic()),
        Err(e) => e.to_string(),
    };
    match AgentClient::connect_pageant().await {
        Ok(a) => Ok(a.dynamic()),
        Err(e) => Err(t!("ssh-agent-unavailable", openssh = openssh, pageant = e.to_string())),
    }
}

#[cfg(not(windows))]
async fn connect_agent() -> Result<DynAgent, String> {
    keys::agent::client::AgentClient::connect_env()
        .await
        .map(|a| a.dynamic())
        .map_err(|e| t!("ssh-agent-unavailable", openssh = e.to_string(), pageant = "-"))
}

/// Path for the hint in the key field.
pub fn default_key_hint() -> String {
    let home = dirs::home_dir().unwrap_or_default();
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .iter()
        .map(|n| home.join(".ssh").join(n))
        .find(|p| Path::new(p).exists())
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "~/.ssh/id_ed25519".into())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use russh::Channel;
    use russh::server::{self, Auth, Msg, Session};
    use std::io::{Read, Write};

    pub(crate) const USER: &str = "tester";
    pub(crate) const PASSWORD: &str = "secret";

    /// Test SSH server: password login, `direct-tcpip` forwards to the given address.
    #[derive(Clone)]
    struct TestServer;

    impl server::Handler for TestServer {
        type Error = russh::Error;

        async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
            Ok(if user == USER && password == PASSWORD { Auth::Accept } else { Auth::reject() })
        }

        async fn channel_open_direct_tcpip(
            &mut self,
            channel: Channel<Msg>,
            host: &str,
            port: u32,
            _originator_address: &str,
            _originator_port: u32,
            reply: server::ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            let target = format!("{host}:{port}");
            reply.accept().await;
            tokio::spawn(async move {
                if let Ok(mut tcp) = tokio::net::TcpStream::connect(target).await {
                    let mut ch = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut ch, &mut tcp).await;
                }
            });
            Ok(())
        }
    }

    /// Start the test SSH server on a free port; the host key depends on `seed`.
    pub(crate) fn start_server(seed: u8) -> u16 {
        let key = keys::PrivateKey::from(keys::ssh_key::private::Ed25519Keypair::from_seed(&[seed; 32]));
        let config = Arc::new(server::Config {
            keys: vec![key],
            auth_rejection_time: Duration::from_millis(10),
            auth_rejection_time_initial: Some(Duration::ZERO),
            ..Default::default()
        });
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async move {
                listener.set_nonblocking(true).unwrap();
                let listener = TcpListener::from_std(listener).unwrap();
                while let Ok((sock, _)) = listener.accept().await {
                    let cfg = config.clone();
                    tokio::spawn(async move {
                        if let Ok(session) = server::run_stream(cfg, sock, TestServer).await {
                            let _ = session.await;
                        }
                    });
                }
            });
        });
        port
    }

    /// A TCP server that echoes back everything it received.
    fn echo_server() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                std::thread::spawn(move || {
                    let mut r = s.try_clone().unwrap();
                    let _ = std::io::copy(&mut r, &mut s);
                });
            }
        });
        port
    }

    pub(crate) fn temp_known_hosts(name: &str) -> KnownHosts {
        let dir = std::env::temp_dir().join(format!("rowjoin-ssh-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let app = dir.join("known_hosts");
        std::fs::remove_file(&app).ok();
        KnownHosts { user: None, app: Some(app) }
    }

    pub(crate) fn ssh_config(port: u16) -> SshConfig {
        SshConfig { id: 1, host: "127.0.0.1".into(), port, user: USER.into(), auth: SshAuth::Password, ..Default::default() }
    }

    fn roundtrip(addr: SocketAddr, text: &[u8]) -> Vec<u8> {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(text).unwrap();
        let mut buf = vec![0; text.len()];
        s.read_exact(&mut buf).unwrap();
        buf
    }

    #[test]
    fn tunnel_forwards_connections_and_is_shared_per_route() {
        let ssh_port = start_server(7);
        let echo = echo_server();
        let known = temp_known_hosts("forward");
        let spec = TunnelSpec {
            ssh: ssh_config(ssh_port),
            secret: Some(PASSWORD.into()),
            target_host: "127.0.0.1".into(),
            target_port: echo,
            local_port: 0,
            known_hosts: known.clone(),
        };
        let t = open(spec.clone()).unwrap();
        assert_eq!(roundtrip(t.local, b"ping"), b"ping");
        // A second connection through the same tunnel (like a dedicated console session or a query cancellation).
        assert_eq!(roundtrip(t.local, b"pong!"), b"pong!");
        let again = open(spec.clone()).unwrap();
        assert_eq!(again.local, t.local, "same route — same tunnel");
        assert!(t.is_alive());
        // The unknown server is remembered in the program's file.
        let learned = std::fs::read_to_string(known.app.as_ref().unwrap()).unwrap();
        assert!(learned.contains("ssh-ed25519"), "{learned}");
        drop((t, again));
        // The last reference closed the tunnel; a new one opens afresh and works.
        let t = open(spec).unwrap();
        assert_eq!(roundtrip(t.local, b"again"), b"again");
    }

    #[test]
    fn wrong_password_and_missing_server_are_reported() {
        let ssh_port = start_server(8);
        let known = temp_known_hosts("auth");
        let spec = TunnelSpec {
            ssh: ssh_config(ssh_port),
            secret: Some("wrong".into()),
            target_host: "127.0.0.1".into(),
            target_port: 1,
            local_port: 0,
            known_hosts: known.clone(),
        };
        let e = open(spec).err().unwrap();
        assert!(e.contains(&format!("{USER}@127.0.0.1")), "{e}");
        // Nobody listens on the port.
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let e = test(&ssh_config(free), Some(PASSWORD.into())).err().unwrap();
        assert!(e.starts_with("SSH"), "{e}");
        assert!(test(&ssh_config(ssh_port), Some(PASSWORD.into())).is_ok());
    }

    #[test]
    fn changed_host_key_is_refused() {
        let known = temp_known_hosts("changed");
        let a = keys::PrivateKey::from(keys::ssh_key::private::Ed25519Keypair::from_seed(&[1; 32]));
        let b = keys::PrivateKey::from(keys::ssh_key::private::Ed25519Keypair::from_seed(&[2; 32]));
        assert!(matches!(check_host("db.example", 22, a.public_key(), &known), Ok(HostKey::Learned(_))));
        assert!(matches!(check_host("db.example", 22, a.public_key(), &known), Ok(HostKey::Known)));
        // A different port is a different server.
        assert!(matches!(check_host("db.example", 2222, b.public_key(), &known), Ok(HostKey::Learned(_))));
        let e = check_host("db.example", 22, b.public_key(), &known).err().unwrap();
        assert!(e.contains("db.example") && e.contains("known_hosts"), "{e}");
        // And on connection: a server with a different key at a remembered address.
        let port = start_server(9);
        assert!(test_with(&ssh_config(port), &known).is_ok());
        let other = start_server(10);
        let mut moved = std::fs::read_to_string(known.app.as_ref().unwrap()).unwrap();
        moved = moved.replace(&format!("]:{port} "), &format!("]:{other} "));
        std::fs::write(known.app.as_ref().unwrap(), moved).unwrap();
        let e = test_with(&ssh_config(other), &known).err().unwrap();
        assert!(e.contains("known_hosts"), "{e}");
    }

    fn test_with(ssh: &SshConfig, known: &KnownHosts) -> Result<(), String> {
        let spec = TunnelSpec {
            ssh: ssh.clone(),
            secret: Some(PASSWORD.into()),
            target_host: String::new(),
            target_port: 0,
            local_port: 0,
            known_hosts: known.clone(),
        };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(login(&spec)).map(|_| ())
    }

    #[test]
    fn encrypted_key_detection_and_home_expansion() {
        let dir = std::env::temp_dir().join(format!("rowjoin-ssh-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let plain = dir.join("plain");
        let key = keys::PrivateKey::from(keys::ssh_key::private::Ed25519Keypair::from_seed(&[3; 32]));
        std::fs::write(&plain, key.to_openssh(keys::ssh_key::LineEnding::LF).unwrap().as_bytes()).unwrap();
        assert!(!key_is_encrypted(&plain.display().to_string()));
        assert!(!key_is_encrypted(&dir.join("missing").display().to_string()));
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_home("~/.ssh/id"), home.join(".ssh/id"));
        assert_eq!(expand_home("C:/keys/id"), PathBuf::from("C:/keys/id"));
    }
}
