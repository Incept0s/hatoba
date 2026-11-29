//! SSH2 (TTSSH): host key checking against the known hosts file, password,
//! public key, keyboard-interactive and agent authentication, the terminal
//! channel, port forwarding (local, remote, dynamic, X11, agent) and SCP.

use super::{proxy, CommEvent, Ctl, Events, HostKeyChange, Options, Out, PromptKind, PromptReply, TransferEvent};
use crate::settings::Settings;
use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse, Msg};
use russh::keys::{self, HashAlg, PrivateKeyWithHashAlg, PublicKey};
pub use russh::keys as keys_mod;
use russh::client::ChannelOpenHandle;
use russh::{Channel, ChannelMsg};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc as tmpsc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthMethod {
    Password,
    PublicKey,
    KeyboardInteractive,
    Agent,
}

impl AuthMethod {
    /// `DefaultAuthMethod` numbering of TTSSH.
    pub fn from_ini(n: i64) -> Self {
        match n {
            2 => AuthMethod::PublicKey,
            5 => AuthMethod::KeyboardInteractive,
            6 => AuthMethod::Agent,
            _ => AuthMethod::Password,
        }
    }

    pub fn to_ini(self) -> i64 {
        match self {
            AuthMethod::Password => 3,
            AuthMethod::PublicKey => 2,
            AuthMethod::KeyboardInteractive => 5,
            AuthMethod::Agent => 6,
        }
    }

    /// `/auth=` values.
    pub fn from_arg(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "password" => Some(AuthMethod::Password),
            "publickey" => Some(AuthMethod::PublicKey),
            "challenge" => Some(AuthMethod::KeyboardInteractive),
            "pageant" | "agent" => Some(AuthMethod::Agent),
            _ => None,
        }
    }

    pub fn arg(self) -> &'static str {
        match self {
            AuthMethod::Password => "password",
            AuthMethod::PublicKey => "publickey",
            AuthMethod::KeyboardInteractive => "challenge",
            AuthMethod::Agent => "pageant",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FwdKind {
    Local,
    Remote,
    Dynamic,
    X11,
}

/// One forwarding as in `DefaultForwarding` and `/ssh-L`, `/ssh-R`, `/ssh-D`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Forward {
    pub kind: FwdKind,
    pub bind_addr: String,
    pub from_port: u16,
    pub to_host: String,
    pub to_port: u16,
}

impl Forward {
    /// `L[bind:]port:host:port`, `R[bind:]port:host:port`, `D[bind:]port`, `X`
    pub fn parse(s: &str) -> Option<Forward> {
        let s = s.trim();
        let (k, rest) = (s.chars().next()?, s.get(1..)?);
        let kind = match k.to_ascii_uppercase() {
            'L' => FwdKind::Local,
            'R' => FwdKind::Remote,
            'D' => FwdKind::Dynamic,
            'X' => {
                return Some(Forward {
                    kind: FwdKind::X11,
                    bind_addr: String::new(),
                    from_port: 0,
                    to_host: String::new(),
                    to_port: 0,
                })
            }
            _ => return None,
        };
        // split on ':' but keep [v6] groups together
        let mut parts: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut depth = 0;
        for c in rest.chars() {
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                ':' if depth == 0 => {
                    parts.push(std::mem::take(&mut cur));
                    continue;
                }
                _ => cur.push(c),
            }
        }
        parts.push(cur);
        let port = |s: &str| s.trim().parse::<u16>().ok();
        match (kind, parts.len()) {
            (FwdKind::Dynamic, 1) => Some(Forward {
                kind,
                bind_addr: String::new(),
                from_port: port(&parts[0])?,
                to_host: String::new(),
                to_port: 0,
            }),
            (FwdKind::Dynamic, 2) => Some(Forward {
                kind,
                bind_addr: parts[0].clone(),
                from_port: port(&parts[1])?,
                to_host: String::new(),
                to_port: 0,
            }),
            (FwdKind::Local | FwdKind::Remote, 3) => Some(Forward {
                kind,
                bind_addr: String::new(),
                from_port: port(&parts[0])?,
                to_host: parts[1].clone(),
                to_port: port(&parts[2])?,
            }),
            (FwdKind::Local | FwdKind::Remote, 4) => Some(Forward {
                kind,
                bind_addr: parts[0].clone(),
                from_port: port(&parts[1])?,
                to_host: parts[2].clone(),
                to_port: port(&parts[3])?,
            }),
            _ => None,
        }
    }

    pub fn to_spec(&self) -> String {
        let bind = if self.bind_addr.is_empty() {
            String::new()
        } else {
            format!("{}:", self.bind_addr)
        };
        let host = if self.to_host.contains(':') {
            format!("[{}]", self.to_host)
        } else {
            self.to_host.clone()
        };
        match self.kind {
            FwdKind::Local => format!("L{bind}{}:{host}:{}", self.from_port, self.to_port),
            FwdKind::Remote => format!("R{bind}{}:{host}:{}", self.from_port, self.to_port),
            FwdKind::Dynamic => format!("D{bind}{}", self.from_port),
            FwdKind::X11 => "X".into(),
        }
    }

    pub fn parse_list(s: &str) -> Vec<Forward> {
        s.split(';').filter_map(Forward::parse).collect()
    }

    pub fn list_to_spec(list: &[Forward]) -> String {
        list.iter().map(Forward::to_spec).collect::<Vec<_>>().join(";")
    }

    pub fn describe(&self) -> String {
        let bind = if self.bind_addr.is_empty() { "" } else { &self.bind_addr };
        match self.kind {
            FwdKind::Local => format!(
                "Local {}{}{} to remote \"{}\" port {}",
                bind,
                if bind.is_empty() { "" } else { " port " },
                self.from_port,
                self.to_host,
                self.to_port
            ),
            FwdKind::Remote => format!(
                "Remote {}{}{} to local \"{}\" port {}",
                bind,
                if bind.is_empty() { "" } else { " port " },
                self.from_port,
                self.to_host,
                self.to_port
            ),
            FwdKind::Dynamic => format!("Dynamic (SOCKS) on local port {}", self.from_port),
            FwdKind::X11 => "Remote X applications to local X server".into(),
        }
    }
}

pub const KEX_TABLE: &[(char, &str)] = &[
    ('1', "diffie-hellman-group1-sha1"),
    ('2', "diffie-hellman-group14-sha1"),
    ('3', "diffie-hellman-group-exchange-sha1"),
    ('4', "diffie-hellman-group-exchange-sha256"),
    ('5', "ecdh-sha2-nistp256"),
    ('6', "ecdh-sha2-nistp384"),
    ('7', "ecdh-sha2-nistp521"),
    ('8', "diffie-hellman-group14-sha256"),
    ('9', "diffie-hellman-group16-sha512"),
    (':', "diffie-hellman-group18-sha512"),
    (';', "curve25519-sha256@libssh.org"),
    ('<', "curve25519-sha256"),
    ('=', "sntrup761x25519-sha512@openssh.com"),
    ('>', "sntrup761x25519-sha512"),
    ('?', "mlkem768x25519-sha256"),
];

pub const CIPHER_TABLE: &[(char, &str)] = &[
    ('2', "DES(SSH1)"),
    ('3', "3DES(SSH1)"),
    ('6', "Blowfish(SSH1)"),
    ('7', "3des-cbc"),
    ('8', "aes128-cbc"),
    ('9', "aes192-cbc"),
    (':', "aes256-cbc"),
    (';', "blowfish-cbc"),
    ('<', "aes128-ctr"),
    ('=', "aes192-ctr"),
    ('>', "aes256-ctr"),
    ('?', "arcfour"),
    ('@', "arcfour128"),
    ('A', "arcfour256"),
    ('B', "cast128-cbc"),
    ('C', "3des-ctr"),
    ('D', "blowfish-ctr"),
    ('E', "cast128-ctr"),
    ('F', "camellia128-cbc"),
    ('G', "camellia192-cbc"),
    ('H', "camellia256-cbc"),
    ('I', "camellia128-ctr"),
    ('J', "camellia192-ctr"),
    ('K', "camellia256-ctr"),
    ('L', "aes128-gcm@openssh.com"),
    ('M', "aes256-gcm@openssh.com"),
    ('N', "chacha20-poly1305@openssh.com"),
];

pub const HOSTKEY_TABLE: &[(char, &str)] = &[
    ('2', "ssh-rsa"),
    ('3', "ssh-dss"),
    ('4', "ecdsa-sha2-nistp256"),
    ('5', "ecdsa-sha2-nistp384"),
    ('6', "ecdsa-sha2-nistp521"),
    ('7', "ssh-ed25519"),
    ('8', "rsa-sha2-256"),
    ('9', "rsa-sha2-512"),
];

pub const MAC_TABLE: &[(char, &str)] = &[
    ('1', "hmac-sha1"),
    ('2', "hmac-md5"),
    ('3', "hmac-sha1-96"),
    ('4', "hmac-md5-96"),
    ('5', "hmac-ripemd160@openssh.com"),
    ('6', "hmac-sha2-256"),
    ('8', "hmac-sha2-512"),
    (':', "hmac-sha1-etm@openssh.com"),
    (';', "hmac-md5-etm@openssh.com"),
    ('<', "hmac-sha1-96-etm@openssh.com"),
    ('=', "hmac-md5-96-etm@openssh.com"),
    ('>', "hmac-ripemd160-etm@openssh.com"),
    ('?', "hmac-sha2-256-etm@openssh.com"),
    ('@', "hmac-sha2-512-etm@openssh.com"),
];

pub const COMP_TABLE: &[(char, &str)] = &[('1', "none"), ('2', "zlib"), ('3', "zlib@openssh.com")];

/// Names enabled by an order string (everything before the `0` marker).
pub fn enabled_names(order: &str, table: &[(char, &str)]) -> Vec<String> {
    order
        .chars()
        .take_while(|c| *c != '0')
        .filter_map(|c| table.iter().find(|(k, _)| *k == c).map(|x| x.1.to_owned()))
        .collect()
}

/// Is the algorithm available in this build?
pub fn supported(table_name: &str, name: &str) -> bool {
    match table_name {
        "kex" => russh::kex::Name::try_from(name).is_ok(),
        "cipher" => russh::cipher::Name::try_from(name).is_ok(),
        "mac" => russh::mac::Name::try_from(name).is_ok(),
        "comp" => russh::compression::Name::try_from(name).is_ok(),
        "hostkey" => hostkey_alg(name).is_some(),
        _ => false,
    }
}

fn hostkey_alg(name: &str) -> Option<keys::Algorithm> {
    use keys::{Algorithm, EcdsaCurve};
    Some(match name {
        "ssh-rsa" => Algorithm::Rsa { hash: None },
        "rsa-sha2-256" => Algorithm::Rsa {
            hash: Some(HashAlg::Sha256),
        },
        "rsa-sha2-512" => Algorithm::Rsa {
            hash: Some(HashAlg::Sha512),
        },
        "ssh-dss" => Algorithm::Dsa,
        "ecdsa-sha2-nistp256" => Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        },
        "ecdsa-sha2-nistp384" => Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP384,
        },
        "ecdsa-sha2-nistp521" => Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP521,
        },
        "ssh-ed25519" => Algorithm::Ed25519,
        _ => return None,
    })
}

#[derive(Clone, Debug)]
pub struct SshOptions {
    pub user: String,
    pub password: Option<String>,
    pub auth: AuthMethod,
    pub keyfile: String,
    /// The command line asked for an automatic login (`/auth=`).
    pub auto_login: bool,
    pub ask4passwd: bool,
    pub kex: Vec<String>,
    pub ciphers: Vec<String>,
    pub macs: Vec<String>,
    pub host_keys: Vec<String>,
    pub compression: Vec<String>,
    pub compression_level: u8,
    pub heartbeat: u32,
    pub known_hosts: Vec<PathBuf>,
    pub forwards: Vec<Forward>,
    pub x11_display: String,
    pub forward_agent: bool,
    pub agent_confirm: bool,
    pub agent_notify: bool,
    /// 0 ignore, 1 in the VT window, 2 message box, 3 notification
    pub auth_banner: u8,
    pub check_auth_list_first: bool,
    pub remember_password: bool,
    pub gex_min: usize,
    pub rsa_sign: Vec<String>,
    /// Do not ask about unknown host keys (`/nosecuritywarning`).
    pub no_security_warning: bool,
    /// Run this instead of a shell (not a TTSSH feature; used by SCP tests).
    pub command: Option<String>,
}

impl SshOptions {
    pub fn from_settings(ts: &Settings) -> Self {
        let g = |k: &str| ts.get("TTSSH", k).to_owned();
        let n = |k: &str| ts.int_in("TTSSH", k);
        let user = match n("DefaultUserType") {
            0 => String::new(),
            2 => crate::util::username(),
            _ => g("DefaultUserName"),
        };
        let base = ts.path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let known_hosts: Vec<PathBuf> = g("KnownHostsFiles")
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| crate::settings::resolve_path(&base, s))
            .collect();
        let level = n("Compression").clamp(0, 9) as u8;
        let mut compression = enabled_names(&g("CompOrder"), COMP_TABLE);
        if level == 0 {
            // TTSSH only offers compression when a level is set
            compression = vec!["none".into()];
        }
        Self {
            user,
            password: None,
            auth: AuthMethod::from_ini(n("DefaultAuthMethod")),
            keyfile: g("DefaultRSAPrivateKeyFile"),
            auto_login: false,
            ask4passwd: false,
            kex: enabled_names(&g("KexOrder"), KEX_TABLE),
            ciphers: enabled_names(&g("CipherOrder"), CIPHER_TABLE),
            macs: enabled_names(&g("MacOrder"), MAC_TABLE),
            host_keys: enabled_names(&g("HostKeyOrder"), HOSTKEY_TABLE),
            compression,
            compression_level: level,
            heartbeat: n("HeartBeat").clamp(0, 86_400) as u32,
            known_hosts,
            forwards: Forward::parse_list(&g("DefaultForwarding")),
            x11_display: g("X11Display"),
            forward_agent: n("ForwardAgent") != 0,
            agent_confirm: n("ForwardAgentConfirm") != 0,
            agent_notify: n("ForwardAgentNotify") != 0,
            auth_banner: n("AuthBanner").clamp(0, 3) as u8,
            check_auth_list_first: n("CheckAuthListFirst") != 0,
            remember_password: n("RememberPassword") != 0,
            gex_min: n("GexMinimalGroupSize").clamp(0, 16384) as usize,
            rsa_sign: enabled_names(
                &g("RSAPubkeySignAlgorithmOrder"),
                &[('1', "ssh-rsa"), ('2', "rsa-sha2-256"), ('3', "rsa-sha2-512")],
            ),
            no_security_warning: false,
            command: None,
        }
    }
}

/// What the user entered in the authentication dialog.
#[derive(Clone, Debug)]
pub struct AuthChoice {
    pub user: String,
    pub method: AuthMethod,
    pub password: String,
    pub keyfile: String,
    pub forward_agent: bool,
    pub remember: bool,
}

pub enum SshRequest {
    ScpSend {
        id: u32,
        local: PathBuf,
        remote_dir: String,
    },
    ScpRecv {
        id: u32,
        remote: String,
        local_dir: PathBuf,
    },
    /// Replace the set of forwardings (SSH Forwarding dialog).
    SetForwards(Vec<Forward>),
}

/// Facts about the established connection, for "About TTSSH".
#[derive(Clone, Debug, Default)]
pub struct SshInfo {
    pub server_id: String,
    pub host_key: String,
    pub fingerprint: String,
    pub user: String,
    pub auth_method: String,
    pub forwards: Vec<String>,
}

pub fn info_slot() -> &'static Mutex<SshInfo> {
    static S: Mutex<SshInfo> = Mutex::new(SshInfo {
        server_id: String::new(),
        host_key: String::new(),
        fingerprint: String::new(),
        user: String::new(),
        auth_method: String::new(),
        forwards: Vec::new(),
    });
    &S
}

/// Password kept for the life of the process (`RememberPassword`), so
/// "Duplicate session" and SCP do not ask again.
pub fn remembered() -> &'static Mutex<Option<AuthChoice>> {
    static R: Mutex<Option<AuthChoice>> = Mutex::new(None);
    &R
}

// ---------------------------------------------------------------- known hosts

/// Host name as it is written to the known hosts file.
pub fn host_pattern(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_owned()
    } else {
        format!("[{host}]:{port}")
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum KnownHost {
    Match,
    Unknown,
    /// Line numbers (1 based) of entries with another key of the same type.
    Changed(Vec<usize>),
    /// Only keys of other types are stored for this host.
    OtherType,
}

fn line_matches_host(field: &str, pattern: &str, host: &str, port: u16) -> bool {
    if let Some(hashed) = field.strip_prefix("|1|") {
        // HMAC-SHA1 hashed host names are checked by the library
        let _ = hashed;
        return false;
    }
    field.split(',').any(|h| {
        let h = h.trim();
        h.eq_ignore_ascii_case(pattern) || (port == 22 && h.eq_ignore_ascii_case(host))
    })
}

/// Look `key` up in a known hosts file.
pub fn check_known_host(path: &Path, host: &str, port: u16, key: &PublicKey) -> KnownHost {
    match keys::check_known_hosts_path(host, port, key, path) {
        Ok(true) => return KnownHost::Match,
        Ok(false) => {}
        Err(keys::Error::KeyChanged { line }) => {
            let mut lines = vec![line];
            lines.extend(changed_lines(path, host, port, key).into_iter().filter(|l| *l != line));
            return KnownHost::Changed(lines);
        }
        Err(_) => {}
    }
    // a host that is known with keys of other types only
    let Ok(text) = std::fs::read_to_string(path) else { return KnownHost::Unknown };
    let pattern = host_pattern(host, port);
    let known = text.lines().any(|l| {
        let l = l.trim();
        !l.is_empty() && !l.starts_with('#') && l.split_whitespace().next().is_some_and(|f| line_matches_host(f, &pattern, host, port))
    });
    if known {
        KnownHost::OtherType
    } else {
        KnownHost::Unknown
    }
}

fn changed_lines(path: &Path, host: &str, port: u16, key: &PublicKey) -> Vec<usize> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let pattern = host_pattern(host, port);
    let alg = key.algorithm().to_string();
    text.lines()
        .enumerate()
        .filter(|(_, l)| {
            let mut f = l.split_whitespace();
            let (Some(h), Some(t)) = (f.next(), f.next()) else { return false };
            line_matches_host(h, &pattern, host, port) && t == alg
        })
        .map(|(i, _)| i + 1)
        .collect()
}

/// Add the key, removing the given lines first (replacing a changed key).
pub fn store_known_host(path: &Path, host: &str, port: u16, key: &PublicKey, remove: &[usize]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let old = std::fs::read_to_string(path).unwrap_or_default();
    let mut out = String::new();
    for (i, l) in old.lines().enumerate() {
        if !remove.contains(&(i + 1)) {
            out.push_str(l);
            out.push('\n');
        }
    }
    let encoded = key.to_openssh().map_err(|e| std::io::Error::other(e.to_string()))?;
    // "<type> <base64> [comment]": keep the first two fields
    let mut f = encoded.split_whitespace();
    let (t, b) = (f.next().unwrap_or(""), f.next().unwrap_or(""));
    out.push_str(&format!("{} {t} {b}\n", host_pattern(host, port)));
    std::fs::write(path, out)
}

pub fn md5_fingerprint(key: &PublicKey) -> String {
    use md5::{Digest, Md5};
    let blob = key.to_bytes().unwrap_or_default();
    let d = Md5::digest(&blob);
    let hex: Vec<String> = d.iter().map(|b| format!("{b:02x}")).collect();
    format!("MD5:{}", hex.join(":"))
}

// -------------------------------------------------------------------- handler

struct Shared {
    host: String,
    port: u16,
    ev: Events,
    opts: SshOptions,
    remote_forwards: Mutex<Vec<Forward>>,
    x11: Mutex<Option<X11Auth>>,
    agent_allowed: Mutex<bool>,
    key_info: Mutex<(String, String)>,
}

#[derive(Clone)]
struct X11Auth {
    display: String,
    fake_cookie: Vec<u8>,
    real_proto: String,
    real_cookie: Vec<u8>,
}

struct Client {
    sh: Arc<Shared>,
}

#[derive(Debug)]
pub enum SshError {
    Lib(russh::Error),
    Msg(String),
}

impl From<russh::Error> for SshError {
    fn from(e: russh::Error) -> Self {
        SshError::Lib(e)
    }
}

impl std::fmt::Display for SshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SshError::Lib(e) => write!(f, "{e}"),
            SshError::Msg(m) => write!(f, "{m}"),
        }
    }
}

fn ask(ev: &Events, kind: PromptKind) -> Option<PromptReply> {
    // the reply comes from the GUI thread; do not stall the runtime
    tokio::task::block_in_place(|| ev.ask(kind))
}

impl client::Handler for Client {
    type Error = SshError;

    async fn check_server_key(&mut self, server_key: &keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let key: PublicKey = match server_key {
            keys::PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            keys::PublicKeyOrCertificate::Certificate(c) => PublicKey::new(c.public_key().clone(), ""),
        };
        let sh = &self.sh;
        let sha = key.fingerprint(HashAlg::Sha256);
        *sh.key_info.lock().unwrap() = (key.algorithm().to_string(), sha.to_string());
        let mut state = KnownHost::Unknown;
        for f in &sh.opts.known_hosts {
            match check_known_host(f, &sh.host, sh.port, &key) {
                KnownHost::Match => return Ok(true),
                KnownHost::Unknown => {}
                other => {
                    state = other;
                    break;
                }
            }
        }
        if sh.opts.no_security_warning {
            return Ok(true);
        }
        let changed = match &state {
            KnownHost::Changed(_) => Some(HostKeyChange::Different),
            KnownHost::OtherType => Some(HostKeyChange::DifferentType),
            _ => None,
        };
        let reply = ask(
            &sh.ev,
            PromptKind::HostKey {
                host: super::ssh::host_pattern(&sh.host, sh.port),
                key_type: key.algorithm().to_string(),
                fingerprint_sha256: sha.to_string(),
                fingerprint_md5: md5_fingerprint(&key),
                randomart: sha.to_randomart(&format!("[{}]", key.algorithm())),
                changed,
            },
        );
        match reply {
            Some(PromptReply::HostKey { remember, replace }) => {
                if remember || replace {
                    if let Some(file) = sh.opts.known_hosts.first() {
                        let remove = match (&state, replace) {
                            (KnownHost::Changed(lines), true) => lines.clone(),
                            _ => Vec::new(),
                        };
                        if let Err(e) = store_known_host(file, &sh.host, sh.port, &key, &remove) {
                            sh.ev.notice(
                                "TTSSH",
                                format!("Can't open file '{}' for writing: {e}", file.display()),
                                true,
                            );
                        }
                    }
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn auth_banner(&mut self, banner: &str, _session: &mut client::Session) -> Result<(), Self::Error> {
        match self.sh.opts.auth_banner {
            1 => self.sh.ev.send(CommEvent::Banner(banner.to_owned())),
            2 => self.sh.ev.notice("Authentication Banner", banner, false),
            3 => self.sh.ev.notice("Authentication Banner", banner, false),
            _ => {}
        }
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let target = self
            .sh
            .remote_forwards
            .lock()
            .unwrap()
            .iter()
            .find(|f| f.from_port as u32 == connected_port)
            .cloned();
        let Some(f) = target else {
            reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        };
        reply.accept().await;
        let ev = self.sh.ev.clone();
        tokio::spawn(async move {
            match tokio::net::TcpStream::connect((f.to_host.as_str(), f.to_port)).await {
                Ok(mut tcp) => {
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                }
                Err(e) => {
                    ev.notice(
                        "TTSSH",
                        format!(
                            "Cannot connect to the forwarding target {}:{}\n{e}",
                            f.to_host, f.to_port
                        ),
                        true,
                    );
                    let _ = channel.close().await;
                }
            }
        });
        Ok(())
    }

    async fn server_channel_open_x11(
        &mut self,
        channel: Channel<Msg>,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let auth = self.sh.x11.lock().unwrap().clone();
        let Some(auth) = auth else {
            reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            let _ = x11_relay(channel, auth).await;
        });
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let sh = self.sh.clone();
        if !*sh.agent_allowed.lock().unwrap() {
            reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        }
        if sh.opts.agent_confirm {
            let ok = matches!(
                ask(
                    &sh.ev,
                    PromptKind::Confirm {
                        title: "TTSSH".into(),
                        text: "Are you sure you want to accept agent-forwarding request?".into(),
                    },
                ),
                Some(PromptReply::Confirm(true))
            );
            if !ok {
                reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
                return Ok(());
            }
        } else if sh.opts.agent_notify {
            sh.ev.notice("TTSSH", "Remote host access to agent", false);
        }
        reply.accept().await;
        tokio::spawn(async move {
            let Ok(path) = std::env::var("SSH_AUTH_SOCK") else {
                let _ = channel.close().await;
                return;
            };
            if let Ok(mut agent) = tokio::net::UnixStream::connect(path).await {
                let mut stream = channel.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut agent, &mut stream).await;
            }
        });
        Ok(())
    }
}

// ------------------------------------------------------------------------ X11

/// `(host, display number, screen)` of a DISPLAY value.
fn parse_display(d: &str) -> Option<(String, u32, u32)> {
    let (host, rest) = d.rsplit_once(':')?;
    let mut it = rest.split('.');
    let num = it.next()?.parse().ok()?;
    let screen = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    Some((host.to_owned(), num, screen))
}

fn x11_auth(display_setting: &str) -> Option<X11Auth> {
    let display = if display_setting.trim().is_empty() {
        std::env::var("DISPLAY").ok()?
    } else {
        display_setting.trim().to_owned()
    };
    parse_display(&display)?;
    // the real cookie stays here; the server only ever sees a fake one
    let mut real_proto = String::new();
    let mut real_cookie = Vec::new();
    if let Ok(out) = std::process::Command::new("xauth")
        .args(["list", &display])
        .stderr(std::process::Stdio::null())
        .output()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() >= 3 && f[1] == "MIT-MAGIC-COOKIE-1" {
                real_proto = f[1].to_owned();
                real_cookie = (0..f[2].len() / 2)
                    .filter_map(|i| u8::from_str_radix(&f[2][i * 2..i * 2 + 2], 16).ok())
                    .collect();
                break;
            }
        }
    }
    let mut fake = vec![0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = f.read_exact(&mut fake);
    }
    Some(X11Auth {
        display,
        fake_cookie: fake,
        real_proto,
        real_cookie,
    })
}

async fn x11_connect(display: &str) -> std::io::Result<Box<dyn AsyncStream>> {
    let (host, num, _) = parse_display(display).ok_or_else(|| std::io::Error::other("bad DISPLAY"))?;
    if host.is_empty() || host == "unix" {
        let s = tokio::net::UnixStream::connect(format!("/tmp/.X11-unix/X{num}")).await?;
        Ok(Box::new(s))
    } else {
        let s = tokio::net::TcpStream::connect((host.as_str(), 6000 + num as u16)).await?;
        Ok(Box::new(s))
    }
}

trait AsyncStream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> AsyncStream for T {}

/// Replace the fake cookie in an X11 connection setup with the real one.
/// Returns `None` when the client did not present the fake cookie.
fn x11_fix_setup(setup: &[u8], auth: &X11Auth) -> Option<Vec<u8>> {
    if setup.len() < 12 {
        return None;
    }
    let big = setup[0] == b'B';
    let rd = |i: usize| -> usize {
        if big {
            u16::from_be_bytes([setup[i], setup[i + 1]]) as usize
        } else {
            u16::from_le_bytes([setup[i], setup[i + 1]]) as usize
        }
    };
    let (nlen, dlen) = (rd(6), rd(8));
    let pad = |n: usize| (4 - n % 4) % 4;
    let name_end = 12 + nlen;
    let data_start = name_end + pad(nlen);
    let data_end = data_start + dlen;
    if setup.len() < data_end + pad(dlen) {
        return None;
    }
    if &setup[12..name_end] != b"MIT-MAGIC-COOKIE-1" || setup[data_start..data_end] != auth.fake_cookie[..] {
        return None;
    }
    let mut out = setup[..6].to_vec();
    let wr = |v: usize| -> [u8; 2] {
        if big {
            (v as u16).to_be_bytes()
        } else {
            (v as u16).to_le_bytes()
        }
    };
    let (name, data) = (auth.real_proto.as_bytes(), &auth.real_cookie[..]);
    out.extend_from_slice(&wr(name.len()));
    out.extend_from_slice(&wr(data.len()));
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(name);
    out.extend(std::iter::repeat_n(0u8, pad(name.len())));
    out.extend_from_slice(data);
    out.extend(std::iter::repeat_n(0u8, pad(data.len())));
    out.extend_from_slice(&setup[data_end + pad(dlen)..]);
    Some(out)
}

async fn x11_relay(channel: Channel<Msg>, auth: X11Auth) -> std::io::Result<()> {
    let mut stream = channel.into_stream();
    // read the connection setup: 12 byte header plus the two padded strings
    let mut setup = vec![0u8; 12];
    stream.read_exact(&mut setup).await?;
    let big = setup[0] == b'B';
    let rd = |b: &[u8], i: usize| -> usize {
        if big {
            u16::from_be_bytes([b[i], b[i + 1]]) as usize
        } else {
            u16::from_le_bytes([b[i], b[i + 1]]) as usize
        }
    };
    let pad = |n: usize| (n + 3) & !3;
    let rest = pad(rd(&setup, 6)) + pad(rd(&setup, 8));
    if rest > 4096 {
        return Err(std::io::Error::other("bad X11 setup"));
    }
    let mut tail = vec![0u8; rest];
    stream.read_exact(&mut tail).await?;
    setup.extend_from_slice(&tail);
    let Some(fixed) = x11_fix_setup(&setup, &auth) else {
        // wrong cookie: somebody else on the remote host; refuse
        return Err(std::io::Error::other("X11 authentication failed"));
    };
    let mut x = x11_connect(&auth.display).await?;
    x.write_all(&fixed).await?;
    tokio::io::copy_bidirectional(&mut x, &mut stream).await?;
    Ok(())
}

// ---------------------------------------------------------------- forwarding

async fn local_forward(handle: Arc<Handle<Client>>, f: Forward, ev: Events) {
    let bind = if f.bind_addr.is_empty() { "127.0.0.1" } else { f.bind_addr.as_str() };
    let listener = match tokio::net::TcpListener::bind((bind, f.from_port)).await {
        Ok(l) => l,
        Err(e) => {
            ev.notice(
                "TTSSH",
                format!(
                    "Some socket(s) required for port forwarding could not be initialized.\n{}: {e}",
                    f.to_spec()
                ),
                true,
            );
            return;
        }
    };
    loop {
        let Ok((mut tcp, peer)) = listener.accept().await else { break };
        let _ = tcp.set_nodelay(true);
        let handle = handle.clone();
        let f = f.clone();
        tokio::spawn(async move {
            let (host, port) = if f.kind == FwdKind::Dynamic {
                match socks_accept(&mut tcp).await {
                    Ok(t) => t,
                    Err(_) => return,
                }
            } else {
                (f.to_host.clone(), f.to_port)
            };
            match handle
                .channel_open_direct_tcpip(host, port as u32, peer.ip().to_string(), peer.port() as u32)
                .await
            {
                Ok(channel) => {
                    if f.kind == FwdKind::Dynamic {
                        let _ = socks_reply(&mut tcp, true).await;
                    }
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                }
                Err(_) => {
                    if f.kind == FwdKind::Dynamic {
                        let _ = socks_reply(&mut tcp, false).await;
                    }
                }
            }
        });
    }
}

thread_local! {
    static SOCKS_VER: std::cell::Cell<u8> = const { std::cell::Cell::new(5) };
}

/// Minimal SOCKS4/4a/5 server side: returns the requested target.
async fn socks_accept(s: &mut tokio::net::TcpStream) -> std::io::Result<(String, u16)> {
    let bad = || std::io::Error::other("SOCKS");
    let ver = s.read_u8().await?;
    if ver == 4 {
        let cmd = s.read_u8().await?;
        let port = s.read_u16().await?;
        let mut ip = [0u8; 4];
        s.read_exact(&mut ip).await?;
        // user id
        loop {
            if s.read_u8().await? == 0 {
                break;
            }
        }
        if cmd != 1 {
            return Err(bad());
        }
        let host = if ip[0] == 0 && ip[1] == 0 && ip[2] == 0 && ip[3] != 0 {
            let mut name = Vec::new();
            loop {
                let b = s.read_u8().await?;
                if b == 0 {
                    break;
                }
                name.push(b);
                if name.len() > 255 {
                    return Err(bad());
                }
            }
            String::from_utf8_lossy(&name).into_owned()
        } else {
            std::net::Ipv4Addr::from(ip).to_string()
        };
        s.write_all(&[0, 90, 0, 0, 0, 0, 0, 0]).await?;
        SOCKS_VER.with(|v| v.set(4));
        return Ok((host, port));
    }
    if ver != 5 {
        return Err(bad());
    }
    let n = s.read_u8().await? as usize;
    let mut methods = vec![0u8; n];
    s.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        s.write_all(&[5, 0xFF]).await?;
        return Err(bad());
    }
    s.write_all(&[5, 0]).await?;
    let mut h = [0u8; 4];
    s.read_exact(&mut h).await?;
    if h[0] != 5 || h[1] != 1 {
        s.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Err(bad());
    }
    let host = match h[3] {
        1 => {
            let mut ip = [0u8; 4];
            s.read_exact(&mut ip).await?;
            std::net::Ipv4Addr::from(ip).to_string()
        }
        4 => {
            let mut ip = [0u8; 16];
            s.read_exact(&mut ip).await?;
            std::net::Ipv6Addr::from(ip).to_string()
        }
        3 => {
            let l = s.read_u8().await? as usize;
            let mut name = vec![0u8; l];
            s.read_exact(&mut name).await?;
            String::from_utf8_lossy(&name).into_owned()
        }
        _ => return Err(bad()),
    };
    let port = s.read_u16().await?;
    SOCKS_VER.with(|v| v.set(5));
    Ok((host, port))
}

async fn socks_reply(s: &mut tokio::net::TcpStream, ok: bool) -> std::io::Result<()> {
    // SOCKS4 was answered in socks_accept already
    let mut peek = [0u8; 1];
    let _ = &mut peek;
    if SOCKS_VER.with(|v| v.get()) == 5 {
        s.write_all(&[5, if ok { 0 } else { 5 }, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    }
    Ok(())
}

async fn start_forwards(handle: &Arc<Handle<Client>>, sh: &Arc<Shared>, list: &[Forward], tasks: &mut Vec<tokio::task::JoinHandle<()>>) {
    let mut described = Vec::new();
    for f in list {
        match f.kind {
            FwdKind::Local | FwdKind::Dynamic => {
                tasks.push(tokio::spawn(local_forward(handle.clone(), f.clone(), sh.ev.clone())));
                described.push(f.describe());
            }
            FwdKind::Remote => {
                let bind = if f.bind_addr.is_empty() { "localhost" } else { f.bind_addr.as_str() };
                match handle.tcpip_forward(bind, f.from_port as u32).await {
                    Ok(_) => {
                        sh.remote_forwards.lock().unwrap().push(f.clone());
                        described.push(f.describe());
                    }
                    Err(e) => sh.ev.notice(
                        "TTSSH",
                        format!("The server refused the remote port forwarding {}\n{e}", f.to_spec()),
                        true,
                    ),
                }
            }
            FwdKind::X11 => described.push(f.describe()),
        }
    }
    info_slot().lock().unwrap().forwards = described;
}

// ------------------------------------------------------------------------ SCP

static SCP_IDS: AtomicU32 = AtomicU32::new(1);

pub fn next_transfer_id() -> u32 {
    SCP_IDS.fetch_add(1, Ordering::Relaxed)
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-~+@%:,".contains(c)) {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

async fn scp_ack(ch: &mut Channel<Msg>, buf: &mut Vec<u8>) -> Result<(), String> {
    // one byte: 0 ok, 1 warning, 2 fatal; the latter two followed by a line
    loop {
        if !buf.is_empty() {
            let code = buf.remove(0);
            if code == 0 {
                return Ok(());
            }
            while !buf.contains(&b'\n') {
                match ch.wait().await {
                    Some(ChannelMsg::Data { data }) => buf.extend_from_slice(&data),
                    Some(ChannelMsg::ExtendedData { .. }) => {}
                    _ => break,
                }
            }
            let end = buf.iter().position(|b| *b == b'\n').unwrap_or(buf.len());
            let msg = String::from_utf8_lossy(&buf[..end]).into_owned();
            return Err(if msg.is_empty() { "SCP error".into() } else { msg });
        }
        match ch.wait().await {
            Some(ChannelMsg::Data { data }) => buf.extend_from_slice(&data),
            Some(ChannelMsg::ExtendedData { data, .. }) => {
                let m = String::from_utf8_lossy(&data).trim().to_owned();
                if !m.is_empty() {
                    return Err(m);
                }
            }
            Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => return Err("SCP: connection closed".into()),
            _ => {}
        }
    }
}

async fn scp_send(handle: Arc<Handle<Client>>, id: u32, local: PathBuf, remote_dir: String, ev: Events) -> Result<(), String> {
    let name = local
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or("bad file name")?;
    let mut file = tokio::fs::File::open(&local)
        .await
        .map_err(|e| format!("Can't open file for reading: {}\n{e}", local.display()))?;
    let meta = file.metadata().await.map_err(|e| e.to_string())?;
    let size = meta.len();
    use std::os::unix::fs::PermissionsExt;
    let mode = meta.permissions().mode() & 0o777;
    let mut ch = handle.channel_open_session().await.map_err(|e| e.to_string())?;
    let dest = if remote_dir.trim().is_empty() { ".".to_owned() } else { remote_dir.clone() };
    ch.exec(true, format!("scp -t {}", shell_quote(&dest)))
        .await
        .map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    scp_ack(&mut ch, &mut buf).await?;
    ch.data(format!("C{mode:04o} {size} {name}\n").as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    scp_ack(&mut ch, &mut buf).await?;
    let mut done = 0u64;
    let mut chunk = vec![0u8; 32 * 1024];
    let mut last = std::time::Instant::now();
    loop {
        let n = file.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        ch.data(&chunk[..n]).await.map_err(|e| e.to_string())?;
        done += n as u64;
        if last.elapsed() > Duration::from_millis(100) {
            last = std::time::Instant::now();
            ev.send(CommEvent::Transfer(TransferEvent::Progress {
                id,
                name: name.clone(),
                done,
                total: size,
            }));
        }
    }
    ch.data(&[0u8][..]).await.map_err(|e| e.to_string())?;
    scp_ack(&mut ch, &mut buf).await?;
    let _ = ch.eof().await;
    let _ = ch.close().await;
    Ok(())
}

async fn scp_recv(handle: Arc<Handle<Client>>, id: u32, remote: String, local_dir: PathBuf, ev: Events) -> Result<(), String> {
    let mut ch = handle.channel_open_session().await.map_err(|e| e.to_string())?;
    ch.exec(true, format!("scp -f {}", shell_quote(&remote)))
        .await
        .map_err(|e| e.to_string())?;
    ch.data(&[0u8][..]).await.map_err(|e| e.to_string())?;
    let mut buf: Vec<u8> = Vec::new();
    let mut stderr = String::new();
    // header line: C<mode> <size> <name>
    let header = loop {
        if let Some(pos) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&line[..line.len() - 1]).into_owned();
            match text.as_bytes().first() {
                Some(b'C') => break text,
                Some(b'T') => {
                    // time stamps are acknowledged and ignored
                    ch.data(&[0u8][..]).await.map_err(|e| e.to_string())?;
                }
                Some(1) | Some(2) => return Err(text[1..].to_owned()),
                _ => return Err(format!("SCP: unexpected response: {text}")),
            }
            continue;
        }
        match ch.wait().await {
            Some(ChannelMsg::Data { data }) => buf.extend_from_slice(&data),
            Some(ChannelMsg::ExtendedData { data, .. }) => stderr.push_str(&String::from_utf8_lossy(&data)),
            Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => {
                let m = stderr.trim();
                return Err(if m.is_empty() { "SCP: no such file".into() } else { m.to_owned() });
            }
            _ => {}
        }
    };
    let mut f = header[1..].splitn(3, ' ');
    let mode = u32::from_str_radix(f.next().unwrap_or("0644"), 8).unwrap_or(0o644);
    let size: u64 = f.next().and_then(|s| s.parse().ok()).ok_or("SCP: bad header")?;
    let name = f.next().unwrap_or("file");
    let name = Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let path = local_dir.join(&name);
    let mut file = tokio::fs::File::create(&path)
        .await
        .map_err(|e| format!("Can't open file for writing: {}\n{e}", path.display()))?;
    ch.data(&[0u8][..]).await.map_err(|e| e.to_string())?;
    let mut done = 0u64;
    let mut last = std::time::Instant::now();
    while done < size {
        if buf.is_empty() {
            match ch.wait().await {
                Some(ChannelMsg::Data { data }) => buf.extend_from_slice(&data),
                Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => return Err("SCP: connection closed".into()),
                _ => continue,
            }
        }
        let take = buf.len().min((size - done) as usize);
        file.write_all(&buf[..take]).await.map_err(|e| e.to_string())?;
        buf.drain(..take);
        done += take as u64;
        if last.elapsed() > Duration::from_millis(100) {
            last = std::time::Instant::now();
            ev.send(CommEvent::Transfer(TransferEvent::Progress {
                id,
                name: name.clone(),
                done,
                total: size,
            }));
        }
    }
    file.flush().await.map_err(|e| e.to_string())?;
    drop(file);
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode & 0o777));
    scp_ack(&mut ch, &mut buf).await?;
    ch.data(&[0u8][..]).await.map_err(|e| e.to_string())?;
    let _ = ch.eof().await;
    let _ = ch.close().await;
    Ok(())
}

// --------------------------------------------------------------- connection

fn build_config(o: &SshOptions) -> client::Config {
    let mut c = client::Config::default();
    let mut p = russh::Preferred::default();
    let kex: Vec<russh::kex::Name> = o
        .kex
        .iter()
        .filter_map(|n| russh::kex::Name::try_from(n.as_str()).ok())
        .collect();
    if !kex.is_empty() {
        let mut k = kex;
        // strict key exchange and extension negotiation markers
        for ext in [
            russh::kex::EXTENSION_SUPPORT_AS_CLIENT,
            russh::kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
        ] {
            k.push(ext);
        }
        p.kex = Cow::Owned(k);
    }
    let ciphers: Vec<russh::cipher::Name> = o
        .ciphers
        .iter()
        .filter_map(|n| russh::cipher::Name::try_from(n.as_str()).ok())
        .collect();
    if !ciphers.is_empty() {
        p.cipher = Cow::Owned(ciphers);
    }
    let macs: Vec<russh::mac::Name> = o
        .macs
        .iter()
        .filter_map(|n| russh::mac::Name::try_from(n.as_str()).ok())
        .collect();
    if !macs.is_empty() {
        p.mac = Cow::Owned(macs);
    }
    let keys: Vec<keys::Algorithm> = o.host_keys.iter().filter_map(|n| hostkey_alg(n)).collect();
    if !keys.is_empty() {
        p.key = Cow::Owned(keys);
    }
    let comp: Vec<russh::compression::Name> = o
        .compression
        .iter()
        .filter_map(|n| russh::compression::Name::try_from(n.as_str()).ok())
        .collect();
    if !comp.is_empty() {
        p.compression = Cow::Owned(comp);
    }
    c.preferred = p;
    if o.heartbeat > 0 {
        c.keepalive_interval = Some(Duration::from_secs(o.heartbeat as u64));
        c.keepalive_max = 0;
    }
    c.nodelay = true;
    c
}

fn rsa_hash(o: &SshOptions, best: Option<Option<HashAlg>>) -> Option<HashAlg> {
    // what the server supports limits the user's preference order
    let server_max = match best {
        Some(h) => h,
        None => Some(HashAlg::Sha512),
    };
    for name in &o.rsa_sign {
        let want = match name.as_str() {
            "rsa-sha2-512" => Some(HashAlg::Sha512),
            "rsa-sha2-256" => Some(HashAlg::Sha256),
            _ => None,
        };
        match (want, server_max) {
            (None, _) => return None,
            (Some(_), None) => continue,
            (Some(HashAlg::Sha512), Some(HashAlg::Sha256)) => continue,
            (w, _) => return w,
        }
    }
    server_max
}

enum Tried {
    Success,
    Failed(Vec<String>),
    Cancelled,
}

fn method_names(set: &russh::MethodSet) -> Vec<String> {
    set.iter().map(|m| <&'static str>::from(m).to_owned()).collect()
}

async fn try_auth(handle: &mut Handle<Client>, sh: &Shared, c: &AuthChoice) -> Result<Tried, String> {
    let fail = |r: AuthResult| match r {
        AuthResult::Success => Tried::Success,
        AuthResult::Failure { remaining_methods, .. } => Tried::Failed(method_names(&remaining_methods)),
    };
    match c.method {
        AuthMethod::Password => {
            let r = handle
                .authenticate_password(c.user.clone(), c.password.clone())
                .await
                .map_err(|e| e.to_string())?;
            Ok(fail(r))
        }
        AuthMethod::PublicKey => {
            let path = crate::settings::expand_path(&c.keyfile);
            let mut pass: Option<String> = if c.password.is_empty() { None } else { Some(c.password.clone()) };
            let mut failed = false;
            let key = loop {
                match keys::load_secret_key(&path, pass.as_deref()) {
                    Ok(k) => break k,
                    Err(keys::Error::KeyIsEncrypted) | Err(keys::Error::SshKey(_)) if pass.is_none() || failed || true => {
                        if !path.is_file() {
                            return Err(format!("read error SSH2 private key file\n{}", path.display()));
                        }
                        match ask(
                            &sh.ev,
                            PromptKind::Passphrase {
                                key_file: path.display().to_string(),
                                failed,
                            },
                        ) {
                            Some(PromptReply::Passphrase(p)) => {
                                pass = Some(p);
                                failed = true;
                            }
                            _ => return Ok(Tried::Cancelled),
                        }
                    }
                    Err(e) => return Err(format!("read error SSH2 private key file\n{}\n{e}", path.display())),
                }
            };
            let best = handle.best_supported_rsa_hash().await.ok().flatten();
            let hash = rsa_hash(&sh.opts, best);
            let r = handle
                .authenticate_publickey(c.user.clone(), PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
                .map_err(|e| e.to_string())?;
            Ok(fail(r))
        }
        AuthMethod::Agent => {
            let mut agent = keys::agent::client::AgentClient::connect_env()
                .await
                .map_err(|_| "Can't connect to the SSH agent (SSH_AUTH_SOCK is not set or the agent is not running)".to_string())?;
            let ids = agent
                .request_identities()
                .await
                .map_err(|e| format!("The SSH agent refused to list its keys: {e}"))?;
            if ids.is_empty() {
                return Err("The SSH agent has no keys".into());
            }
            let best = handle.best_supported_rsa_hash().await.ok().flatten();
            let hash = rsa_hash(&sh.opts, best);
            let mut remaining = Vec::new();
            for id in ids {
                let key = id.public_key().into_owned();
                let h = if key.algorithm().is_rsa() { hash } else { None };
                match handle.authenticate_publickey_with(c.user.clone(), key, h, &mut agent).await {
                    Ok(AuthResult::Success) => return Ok(Tried::Success),
                    Ok(AuthResult::Failure { remaining_methods, .. }) => remaining = method_names(&remaining_methods),
                    Err(e) => return Err(e.to_string()),
                }
            }
            Ok(Tried::Failed(remaining))
        }
        AuthMethod::KeyboardInteractive => {
            let mut resp = handle
                .authenticate_keyboard_interactive_start(c.user.clone(), None::<String>)
                .await
                .map_err(|e| e.to_string())?;
            let mut first = true;
            loop {
                match resp {
                    KeyboardInteractiveAuthResponse::Success => return Ok(Tried::Success),
                    KeyboardInteractiveAuthResponse::Failure { remaining_methods, .. } => {
                        return Ok(Tried::Failed(method_names(&remaining_methods)))
                    }
                    KeyboardInteractiveAuthResponse::InfoRequest {
                        name,
                        instructions,
                        prompts,
                    } => {
                        let answers = if prompts.is_empty() {
                            Vec::new()
                        } else if first && prompts.len() == 1 && !prompts[0].echo && !c.password.is_empty() {
                            // the password typed in the dialog answers the first challenge
                            vec![c.password.clone()]
                        } else {
                            match ask(
                                &sh.ev,
                                PromptKind::Interactive {
                                    name,
                                    instructions,
                                    prompts: prompts.iter().map(|p| (p.prompt.clone(), p.echo)).collect(),
                                },
                            ) {
                                Some(PromptReply::Answers(a)) => a,
                                _ => return Ok(Tried::Cancelled),
                            }
                        };
                        first = false;
                        resp = handle
                            .authenticate_keyboard_interactive_respond(answers)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                }
            }
        }
    }
}

pub fn run(host: String, port: u16, opts: Options, ev: Events, out: Receiver<Out>) {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("tt-ssh")
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            ev.closed(Some(format!("Cannot start the SSH runtime: {e}")));
            return;
        }
    };
    // bridge the blocking command queue into the runtime
    let (otx, orx) = tmpsc::unbounded_channel::<Out>();
    std::thread::Builder::new()
        .name("tt-ssh-out".into())
        .spawn(move || {
            while let Ok(o) = out.recv() {
                let stop = matches!(o, Out::Ctl(Ctl::Close));
                if otx.send(o).is_err() || stop {
                    break;
                }
            }
        })
        .ok();
    let ev2 = ev.clone();
    let result = rt.block_on(session(host, port, opts, ev2, orx));
    rt.shutdown_timeout(Duration::from_millis(200));
    match result {
        Ok(()) => ev.closed(None),
        Err(e) => ev.closed(if e.is_empty() { None } else { Some(e) }),
    }
}

async fn session(host: String, port: u16, opts: Options, ev: Events, mut out: tmpsc::UnboundedReceiver<Out>) -> Result<(), String> {
    let o = opts.ssh.clone();
    // connect (through the proxy, if any) on a blocking thread
    let (h2, p2, proxy_cfg, ipv, timeout) = (host.clone(), port, opts.proxy.clone(), opts.ip_version, opts.connect_timeout);
    let std_stream = tokio::task::spawn_blocking(move || proxy::connect(&proxy_cfg, &h2, p2, ipv, timeout))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| super::tcp::error_text(&e, &host))?;
    std_stream.set_nonblocking(true).map_err(|e| e.to_string())?;
    let stream = tokio::net::TcpStream::from_std(std_stream).map_err(|e| e.to_string())?;

    let sh = Arc::new(Shared {
        host: host.clone(),
        port,
        ev: ev.clone(),
        opts: o.clone(),
        remote_forwards: Mutex::new(Vec::new()),
        x11: Mutex::new(None),
        agent_allowed: Mutex::new(false),
        key_info: Mutex::new((String::new(), String::new())),
    });
    let config = Arc::new(build_config(&o));
    let mut handle = match client::connect_stream(config, stream, Client { sh: sh.clone() }).await {
        Ok(h) => h,
        Err(SshError::Lib(russh::Error::UnknownKey)) => return Err(String::new()),
        Err(SshError::Lib(russh::Error::NoCommonAlgo { kind, ours, theirs })) => {
            return Err(format!(
                "unknown {kind:?} algorithm: no algorithm in common with the server.\nours: {}\nserver: {}",
                ours.join(","),
                theirs.join(",")
            ))
        }
        Err(SshError::Lib(russh::Error::Disconnect)) | Err(SshError::Lib(russh::Error::HUP)) => {
            return Err("Server disconnected before the key exchange was finished.".into())
        }
        Err(e) => return Err(format!("SSH connection failed.\n{e}")),
    };

    // ---- authentication
    let mut methods: Vec<String> = Vec::new();
    let mut choice: Option<AuthChoice> = None;
    let mut failed = false;
    if o.auto_login && !o.ask4passwd {
        choice = Some(AuthChoice {
            user: o.user.clone(),
            method: o.auth,
            password: o.password.clone().unwrap_or_default(),
            keyfile: o.keyfile.clone(),
            forward_agent: o.forward_agent,
            remember: o.remember_password,
        });
    } else if let Some(r) = remembered().lock().unwrap().clone() {
        // duplicated session in the same process tree
        if o.auto_login && r.user == o.user {
            choice = Some(r);
        }
    }
    if o.check_auth_list_first && !o.user.is_empty() {
        if let Ok(AuthResult::Failure { remaining_methods, .. }) = handle.authenticate_none(o.user.clone()).await {
            methods = method_names(&remaining_methods);
        }
    }
    let final_choice = loop {
        let c = match choice.take() {
            Some(c) => c,
            None => {
                let reply = ask(
                    &ev,
                    PromptKind::Auth {
                        host: host.clone(),
                        user: o.user.clone(),
                        methods: methods.clone(),
                        failed,
                        banner: String::new(),
                    },
                );
                match reply {
                    Some(PromptReply::Auth(c)) => c,
                    _ => {
                        let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "").await;
                        return Err(String::new());
                    }
                }
            }
        };
        if c.user.is_empty() {
            failed = true;
            continue;
        }
        match try_auth(&mut handle, &sh, &c).await {
            Ok(Tried::Success) => break c,
            Ok(Tried::Failed(remaining)) => {
                if !remaining.is_empty() {
                    methods = remaining;
                }
                failed = true;
            }
            Ok(Tried::Cancelled) => {}
            Err(msg) => {
                if handle.is_closed() {
                    return Err(format!("Authentication failed and the server closed the connection.\n{msg}"));
                }
                ev.notice("TTSSH", msg, true);
                failed = true;
            }
        }
        if handle.is_closed() {
            return Err("Server disconnected. Too many authentication failures?".into());
        }
    };
    if final_choice.remember {
        *remembered().lock().unwrap() = Some(final_choice.clone());
    }
    *sh.agent_allowed.lock().unwrap() = final_choice.forward_agent;
    {
        let ki = sh.key_info.lock().unwrap().clone();
        let mut info = info_slot().lock().unwrap();
        info.host_key = ki.0;
        info.fingerprint = ki.1;
        info.user = final_choice.user.clone();
        info.auth_method = final_choice.method.arg().to_owned();
    }

    // ---- terminal channel
    let handle = Arc::new(handle);
    let mut channel = handle
        .channel_open_session()
        .await
        .map_err(|e| format!("SSH2 session channel open error: {e}"))?;
    if final_choice.forward_agent {
        let _ = channel.agent_forward(false).await;
    }
    let want_x11 = o.forwards.iter().any(|f| f.kind == FwdKind::X11);
    if want_x11 {
        match x11_auth(&o.x11_display) {
            Some(auth) => {
                let screen = parse_display(&auth.display).map(|d| d.2).unwrap_or(0);
                let cookie_hex: String = auth.fake_cookie.iter().map(|b| format!("{b:02x}")).collect();
                let proto = if auth.real_proto.is_empty() {
                    "MIT-MAGIC-COOKIE-1".to_owned()
                } else {
                    auth.real_proto.clone()
                };
                *sh.x11.lock().unwrap() = Some(X11Auth {
                    real_proto: proto.clone(),
                    ..auth
                });
                let _ = channel.request_x11(false, false, proto, cookie_hex, screen).await;
            }
            None => ev.notice(
                "TTSSH",
                "X11 forwarding was requested but no local X display is available (DISPLAY is not set).",
                true,
            ),
        }
    }
    let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    start_forwards(&handle, &sh, &o.forwards, &mut tasks).await;

    match &o.command {
        Some(cmd) => {
            channel
                .exec(true, cmd.clone())
                .await
                .map_err(|e| format!("SSH2 exec request error: {e}"))?;
        }
        None => {
            let speed = opts.term_speed;
            channel
                .request_pty(
                    true,
                    &opts.term_type,
                    opts.cols as u32,
                    opts.rows as u32,
                    0,
                    0,
                    &[
                        (russh::Pty::VERASE, 0x7f),
                        (russh::Pty::TTY_OP_ISPEED, speed),
                        (russh::Pty::TTY_OP_OSPEED, speed),
                    ],
                )
                .await
                .map_err(|e| format!("SSH2 pty request error: {e}"))?;
            channel
                .request_shell(true)
                .await
                .map_err(|e| format!("SSH2 shell request error: {e}"))?;
        }
    }
    ev.connected(format!("{host}:{port}"));

    let shared = ev.shared.clone();
    let mut exit: Result<(), String> = Ok(());
    loop {
        tokio::select! {
            msg = channel.wait() => {
                match msg {
                    Some(ChannelMsg::Data { data }) => ev.data(data.to_vec()),
                    Some(ChannelMsg::ExtendedData { data, .. }) => ev.data(data.to_vec()),
                    Some(ChannelMsg::Close) | None => break,
                    Some(ChannelMsg::Eof) => {}
                    Some(ChannelMsg::Failure) => {}
                    _ => {}
                }
            }
            cmd = out.recv() => {
                match cmd {
                    Some(Out::Text(d)) | Some(Out::Binary(d)) | Some(Out::Raw(d)) => {
                        let n = d.len() as u64;
                        let r = channel.data(&d[..]).await;
                        shared.pending_out.fetch_sub(n, Ordering::Relaxed);
                        if let Err(e) = r {
                            exit = Err(format!("Connection lost: {e}"));
                            break;
                        }
                        shared.bytes_out.fetch_add(n, Ordering::Relaxed);
                    }
                    Some(Out::Ctl(Ctl::Resize { cols, rows, width_px, height_px })) => {
                        let _ = channel.window_change(cols as u32, rows as u32, width_px, height_px).await;
                    }
                    Some(Out::Ctl(Ctl::Break)) => {
                        let _ = channel.signal(russh::Sig::INT).await;
                    }
                    Some(Out::Ctl(Ctl::Ssh(req))) => match req {
                        SshRequest::ScpSend { id, local, remote_dir } => {
                            let (h, e) = (handle.clone(), ev.clone());
                            tokio::spawn(async move {
                                let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                let error = scp_send(h, id, local, remote_dir, e.clone()).await.err();
                                e.send(CommEvent::Transfer(TransferEvent::Finished { id, name, error }));
                            });
                        }
                        SshRequest::ScpRecv { id, remote, local_dir } => {
                            let (h, e) = (handle.clone(), ev.clone());
                            tokio::spawn(async move {
                                let name = remote.rsplit('/').next().unwrap_or("").to_owned();
                                let error = scp_recv(h, id, remote, local_dir, e.clone()).await.err();
                                e.send(CommEvent::Transfer(TransferEvent::Finished { id, name, error }));
                            });
                        }
                        SshRequest::SetForwards(list) => {
                            for t in tasks.drain(..) {
                                t.abort();
                            }
                            let old: Vec<Forward> = std::mem::take(&mut *sh.remote_forwards.lock().unwrap());
                            for f in old {
                                let bind = if f.bind_addr.is_empty() { "localhost".to_owned() } else { f.bind_addr.clone() };
                                let _ = handle.cancel_tcpip_forward(bind, f.from_port as u32).await;
                            }
                            start_forwards(&handle, &sh, &list, &mut tasks).await;
                        }
                    },
                    Some(Out::Ctl(Ctl::Close)) | None => break,
                    Some(Out::Ctl(_)) => {}
                }
            }
        }
    }
    for t in tasks {
        t.abort();
    }
    let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "").await;
    exit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forward_specs() {
        let f = Forward::parse("L8080:example.com:80").unwrap();
        assert_eq!((f.kind, f.from_port, f.to_host.as_str(), f.to_port), (FwdKind::Local, 8080, "example.com", 80));
        let f = Forward::parse("R0.0.0.0:2222:localhost:22").unwrap();
        assert_eq!((f.kind, f.bind_addr.as_str(), f.from_port), (FwdKind::Remote, "0.0.0.0", 2222));
        let f = Forward::parse("L1234:[::1]:80").unwrap();
        assert_eq!(f.to_host, "::1");
        assert_eq!(f.to_spec(), "L1234:[::1]:80");
        assert_eq!(Forward::parse("D1080").unwrap().kind, FwdKind::Dynamic);
        assert_eq!(Forward::parse("X").unwrap().kind, FwdKind::X11);
        assert!(Forward::parse("L80").is_none());
        let list = Forward::parse_list("L1:a:2;D9;X;bogus");
        assert_eq!(list.len(), 3);
        assert_eq!(Forward::list_to_spec(&list), "L1:a:2;D9;X");
    }

    #[test]
    fn algorithm_orders() {
        let k = enabled_names("?>=<;567:9842031", KEX_TABLE);
        assert_eq!(k[0], "mlkem768x25519-sha256");
        assert!(k.contains(&"curve25519-sha256".to_string()));
        // group-exchange-sha1 and group1 are after the 0 marker: disabled
        assert!(!k.contains(&"diffie-hellman-group1-sha1".to_string()));
        assert!(supported("kex", "curve25519-sha256"));
        assert!(!supported("kex", "sntrup761x25519-sha512"));
        assert!(supported("cipher", "chacha20-poly1305@openssh.com"));
        assert!(!supported("cipher", "arcfour"));
        assert!(supported("hostkey", "ssh-ed25519"));
        let c = enabled_names("MKN>H:J=G9LI<F8C7D;EB30A@?62", CIPHER_TABLE);
        assert_eq!(c[0], "aes256-gcm@openssh.com");
        assert!(!c.contains(&"arcfour".to_string()));
    }

    #[test]
    fn x11_cookie_substitution() {
        let auth = X11Auth {
            display: ":0".into(),
            fake_cookie: vec![0xAA; 16],
            real_proto: "MIT-MAGIC-COOKIE-1".into(),
            real_cookie: vec![0x55; 16],
        };
        let mut setup = vec![b'l', 0, 11, 0, 0, 0, 18, 0, 16, 0, 0, 0];
        setup.extend_from_slice(b"MIT-MAGIC-COOKIE-1");
        setup.extend_from_slice(&[0, 0]);
        setup.extend_from_slice(&[0xAA; 16]);
        let fixed = x11_fix_setup(&setup, &auth).unwrap();
        assert_eq!(&fixed[32..48], &[0x55; 16]);
        assert_eq!(fixed.len(), setup.len());
        let mut wrong = setup.clone();
        wrong[40] = 0;
        assert!(x11_fix_setup(&wrong, &auth).is_none());
        assert_eq!(parse_display(":1.2"), Some(("".into(), 1, 2)));
        assert_eq!(parse_display("host:10"), Some(("host".into(), 10, 0)));
    }

    #[test]
    fn auth_method_numbers() {
        for m in [
            AuthMethod::Password,
            AuthMethod::PublicKey,
            AuthMethod::KeyboardInteractive,
            AuthMethod::Agent,
        ] {
            assert_eq!(AuthMethod::from_ini(m.to_ini()), m);
            assert_eq!(AuthMethod::from_arg(m.arg()), Some(m));
        }
        assert_eq!(shell_quote("a b'c"), "'a b'\\''c'");
        assert_eq!(shell_quote("/tmp/x.txt"), "/tmp/x.txt");
    }
}
