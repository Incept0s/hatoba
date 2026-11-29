//! Proxy support (TTProxy): HTTP CONNECT, SOCKS4/4a, SOCKS5 and Telnet
//! proxies, configured in the `[TTProxy]` section or with `/proxy=`.

use crate::settings::Settings;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyType {
    None,
    Http,
    Socks4,
    Socks5,
    Telnet,
}

pub const PROXY_TYPES: &[(&str, ProxyType)] = &[
    ("none", ProxyType::None),
    ("http", ProxyType::Http),
    ("socks", ProxyType::Socks5),
    ("socks4", ProxyType::Socks4),
    ("socks5", ProxyType::Socks5),
    ("telnet", ProxyType::Telnet),
];

/// `http+ssl`, `socks5+ssl`, `ssl` ... -> the proxy type and the TLS flag.
pub fn parse_type(name: &str) -> Option<(ProxyType, bool)> {
    let name = name.trim().to_ascii_lowercase();
    if name == "ssl" {
        return Some((ProxyType::None, true));
    }
    let (base, tls) = match name.strip_suffix("+ssl") {
        Some(b) => (b, true),
        None => (name.as_str(), false),
    };
    PROXY_TYPES.iter().find(|(n, _)| *n == base).map(|x| (x.1, tls))
}

pub fn type_name(kind: ProxyType, tls: bool) -> String {
    let base = match kind {
        ProxyType::None => "none",
        ProxyType::Http => "http",
        ProxyType::Socks4 => "socks4",
        ProxyType::Socks5 => "socks",
        ProxyType::Telnet => "telnet",
    };
    match (kind, tls) {
        (ProxyType::None, true) => "ssl".to_owned(),
        (_, true) => format!("{base}+ssl"),
        _ => base.to_owned(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolve {
    Auto,
    Remote,
    Local,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProxyCfg {
    pub kind: ProxyType,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub pass: String,
    pub timeout: u32,
    pub resolve: Resolve,
    /// Host name prompt, user name prompt, password prompt, connected
    /// message and error message of a Telnet proxy.
    pub prompts: [String; 5],
    /// The "+ssl" types: TLS to the proxy (or, without a proxy, to the host).
    pub tls: bool,
}

impl Default for ProxyCfg {
    fn default() -> Self {
        Self {
            kind: ProxyType::None,
            host: String::new(),
            port: 0,
            user: String::new(),
            pass: String::new(),
            timeout: 10,
            resolve: Resolve::Auto,
            prompts: [
                ">> Host name: ".into(),
                "Username:".into(),
                "Password:".into(),
                "-- Connected to ".into(),
                "!!!!!!!!".into(),
            ],
            tls: false,
        }
    }
}

fn unquote(s: &str) -> String {
    let t = s.trim();
    t.strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .unwrap_or(t)
        .to_owned()
}

impl ProxyCfg {
    pub fn from_settings(ts: &Settings) -> Self {
        let g = |k: &str| unquote(ts.get("TTProxy", k));
        let mut c = Self::default();
        (c.kind, c.tls) = parse_type(&g("ProxyType")).unwrap_or((ProxyType::None, false));
        c.host = g("ProxyHost");
        c.port = g("ProxyPort").parse().unwrap_or(0);
        c.user = g("ProxyUser");
        c.pass = g("ProxyPass");
        c.timeout = g("ConnectionTimeout").parse().unwrap_or(10);
        c.resolve = match g("SocksResolve").to_ascii_lowercase().as_str() {
            "remote" => Resolve::Remote,
            "local" => Resolve::Local,
            _ => Resolve::Auto,
        };
        for (i, k) in [
            "TelnetHostnamePrompt",
            "TelnetUsernamePrompt",
            "TelnetPasswordPrompt",
            "TelnetConnectedMessage",
            "TelnetErrorMessage",
        ]
        .iter()
        .enumerate()
        {
            let v = g(k);
            if !v.is_empty() {
                c.prompts[i] = v;
            }
        }
        if c.host.is_empty() {
            c.kind = ProxyType::None;
        }
        c
    }

    pub fn store(&self, ts: &mut Settings) {
        let q = |s: &str| format!("\"{s}\"");
        ts.set_in("TTProxy", "ProxyType", q(&type_name(self.kind, self.tls)));
        ts.set_in("TTProxy", "ProxyHost", q(&self.host));
        ts.set_in("TTProxy", "ProxyPort", q(&self.port.to_string()));
        ts.set_in("TTProxy", "ProxyUser", q(&self.user));
        ts.set_in("TTProxy", "ProxyPass", q(&self.pass));
        ts.set_in("TTProxy", "ConnectionTimeout", q(&self.timeout.to_string()));
        ts.set_in(
            "TTProxy",
            "SocksResolve",
            q(match self.resolve {
                Resolve::Auto => "auto",
                Resolve::Remote => "remote",
                Resolve::Local => "local",
            }),
        );
        for (i, k) in [
            "TelnetHostnamePrompt",
            "TelnetUsernamePrompt",
            "TelnetPasswordPrompt",
            "TelnetConnectedMessage",
            "TelnetErrorMessage",
        ]
        .iter()
        .enumerate()
        {
            ts.set_in("TTProxy", k, q(&self.prompts[i]));
        }
    }

    /// `type://user:pass@host:port/` as given to `/proxy=`.
    pub fn parse_url(&mut self, url: &str) -> bool {
        let Some((scheme, rest)) = url.split_once("://") else { return false };
        let scheme = scheme.to_ascii_lowercase();
        let Some((kind, tls)) = parse_type(&scheme) else {
            return false;
        };
        self.kind = kind;
        self.tls = tls;
        let rest = rest.trim_end_matches('/');
        let (auth, hostport) = match rest.rsplit_once('@') {
            Some((a, h)) => (Some(a), h),
            None => (None, rest),
        };
        if let Some(a) = auth {
            let (u, p) = a.split_once(':').unwrap_or((a, ""));
            self.user = u.to_owned();
            self.pass = p.to_owned();
        }
        let (host, port) = split_host_port(hostport);
        self.host = host;
        self.port = port.unwrap_or(match kind {
            ProxyType::Http => 8080,
            ProxyType::Telnet => 23,
            _ => 1080,
        });
        if kind == ProxyType::None {
            self.host.clear();
        }
        true
    }

    pub fn to_url(&self) -> String {
        let name = type_name(self.kind, self.tls);
        if self.kind == ProxyType::None {
            return format!("{name}://");
        }
        let auth = if self.user.is_empty() {
            String::new()
        } else if self.pass.is_empty() {
            format!("{}@", self.user)
        } else {
            format!("{}:{}@", self.user, self.pass)
        };
        format!("{name}://{auth}{}:{}/", self.host, self.port)
    }
}

/// `host`, `host:port`, `[v6]`, `[v6]:port`
pub fn split_host_port(s: &str) -> (String, Option<u16>) {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            let host = rest[..end].to_owned();
            let port = rest[end + 1..].strip_prefix(':').and_then(|p| p.parse().ok());
            return (host, port);
        }
    }
    if s.matches(':').count() == 1 {
        if let Some((h, p)) = s.split_once(':') {
            if let Ok(port) = p.parse() {
                return (h.to_owned(), Some(port));
            }
        }
    }
    (s.to_owned(), None)
}

pub fn resolve(host: &str, port: u16, ip_version: u8) -> io::Result<Vec<SocketAddr>> {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    // "fe80::1%eth0" style scope ids are handled by the resolver
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()?
        .filter(|a| match ip_version {
            4 => a.is_ipv4(),
            6 => a.is_ipv6(),
            _ => true,
        })
        .collect();
    if addrs.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "Invalid host"));
    }
    Ok(addrs)
}

pub fn connect_direct(host: &str, port: u16, ip_version: u8, timeout: u32) -> io::Result<TcpStream> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "Invalid host");
    for a in resolve(host, port, ip_version)? {
        let r = if timeout > 0 {
            TcpStream::connect_timeout(&a, Duration::from_secs(timeout as u64))
        } else {
            TcpStream::connect(a)
        };
        match r {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn err(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionRefused, msg.into())
}

fn b64(data: &[u8]) -> String {
    crate::term::b64encode(data)
}

/// Connect to `host:port`, through the proxy when one is configured.
pub fn connect(cfg: &ProxyCfg, host: &str, port: u16, ip_version: u8, timeout: u32) -> io::Result<TcpStream> {
    connect_with(cfg, host, port, ip_version, timeout, None)
}

/// [`connect`] with an additional trusted TLS root certificate.
pub fn connect_with(
    cfg: &ProxyCfg,
    host: &str,
    port: u16,
    ip_version: u8,
    timeout: u32,
    extra_root: Option<rustls::pki_types::CertificateDer<'static>>,
) -> io::Result<TcpStream> {
    if cfg.kind == ProxyType::None && !cfg.tls {
        return connect_direct(host, port, ip_version, timeout);
    }
    let t = if cfg.timeout > 0 { cfg.timeout } else { timeout };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let mut s = if cfg.kind == ProxyType::None {
        connect_direct(host, port, ip_version, t)?
    } else {
        connect_direct(&cfg.host, cfg.port, 0, t)
            .map_err(|e| err(format!("Cannot connect to proxy {}:{}: {e}", cfg.host, cfg.port)))?
    };
    let io_timeout = Some(Duration::from_secs(t.max(5) as u64));
    s.set_read_timeout(io_timeout)?;
    s.set_write_timeout(io_timeout)?;
    if !cfg.tls {
        handshake(&mut s, cfg, host, port, ip_version)?;
        s.set_read_timeout(None)?;
        s.set_write_timeout(None)?;
        return Ok(s);
    }
    // "+ssl": TLS to the proxy (or straight to the host), the proxy
    // protocol inside it
    let peer = if cfg.kind == ProxyType::None { host } else { cfg.host.as_str() };
    let mut conn = tls::client(peer, extra_root)?;
    {
        let mut st = rustls::Stream::new(&mut conn, &mut s);
        handshake(&mut st, cfg, host, port, ip_version).map_err(|e| err(format!("TLS proxy {peer}: {e}")))?;
        st.flush()?;
    }
    s.set_read_timeout(None)?;
    s.set_write_timeout(None)?;
    tls::relay(conn, s)
}

fn handshake<S: Read + Write>(s: &mut S, cfg: &ProxyCfg, host: &str, port: u16, ip_version: u8) -> io::Result<()> {
    match cfg.kind {
        ProxyType::Http => http_connect(s, cfg, host, port),
        ProxyType::Socks5 => socks5(s, cfg, host, port, ip_version),
        ProxyType::Socks4 => socks4(s, cfg, host, port),
        ProxyType::Telnet => telnet_proxy(s, cfg, host, port),
        // plain TLS: complete the handshake now so errors show up here
        ProxyType::None => s.flush(),
    }
}

/// TLS for the "+ssl" proxy types.  The rest of the program works on a
/// `TcpStream`, so the encrypted connection is bridged to a loopback socket.
pub mod tls {
    use super::err;
    use rustls::pki_types::{CertificateDer, ServerName};
    use rustls::{ClientConfig, ClientConnection, RootCertStore};
    use std::io::{self, Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::Arc;

    /// A client session for `host`; `extra_root` is trusted in addition to
    /// the system's certificate store (used by the tests).
    pub fn client(host: &str, extra_root: Option<CertificateDer<'static>>) -> io::Result<ClientConnection> {
        let mut roots = RootCertStore::empty();
        let native = rustls_native_certs::load_native_certs();
        for c in native.certs {
            let _ = roots.add(c);
        }
        if roots.is_empty() {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        if let Some(c) = extra_root {
            roots.add(c).map_err(|e| err(e.to_string()))?;
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| err(e.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = ServerName::try_from(host.to_owned()).map_err(|_| err(format!("Invalid TLS host name: {host}")))?;
        ClientConnection::new(Arc::new(config), name).map_err(|e| err(e.to_string()))
    }

    /// A connected pair of loopback sockets.
    fn pair() -> io::Result<(TcpStream, TcpStream)> {
        let l = TcpListener::bind(("127.0.0.1", 0))?;
        let a = TcpStream::connect(l.local_addr()?)?;
        loop {
            let (b, from) = l.accept()?;
            // nobody else may slip in between
            if from == a.local_addr()? {
                let _ = a.set_nodelay(true);
                let _ = b.set_nodelay(true);
                return Ok((a, b));
            }
        }
    }

    fn readable(a: &TcpStream, b: &TcpStream) -> (bool, bool) {
        use std::os::fd::AsRawFd;
        let mut fds = [
            libc::pollfd { fd: a.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: b.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        let r = unsafe { libc::poll(fds.as_mut_ptr(), 2, 30_000) };
        if r < 0 {
            return (std::io::Error::last_os_error().kind() != io::ErrorKind::Interrupted, false);
        }
        (fds[0].revents != 0, fds[1].revents != 0)
    }

    fn flush_tls(conn: &mut ClientConnection, sock: &mut TcpStream) -> io::Result<()> {
        while conn.wants_write() {
            conn.write_tls(sock)?;
        }
        Ok(())
    }

    fn pump(mut conn: ClientConnection, mut sock: TcpStream, mut local: TcpStream) -> io::Result<()> {
        let mut buf = vec![0u8; 16 * 1024];
        // data that arrived with the end of the handshake
        let mut pending = true;
        loop {
            let (net, loc) = if pending { (false, false) } else { readable(&sock, &local) };
            if net {
                if conn.read_tls(&mut sock)? == 0 {
                    return Ok(());
                }
                conn.process_new_packets().map_err(|e| err(e.to_string()))?;
            }
            if net || pending {
                pending = false;
                loop {
                    match conn.reader().read(&mut buf) {
                        Ok(0) => return Ok(()),
                        Ok(n) => local.write_all(&buf[..n])?,
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                        Err(e) => return Err(e),
                    }
                }
            }
            if loc {
                let n = local.read(&mut buf)?;
                if n == 0 {
                    conn.send_close_notify();
                    flush_tls(&mut conn, &mut sock)?;
                    return Ok(());
                }
                conn.writer().write_all(&buf[..n])?;
            }
            flush_tls(&mut conn, &mut sock)?;
        }
    }

    /// Hand out a plain socket whose other end is the TLS connection.
    pub fn relay(conn: ClientConnection, sock: TcpStream) -> io::Result<TcpStream> {
        let (ours, theirs) = pair()?;
        std::thread::Builder::new().name("tls-relay".into()).spawn(move || {
            let (s2, l2) = (sock.try_clone(), theirs.try_clone());
            let _ = pump(conn, sock, theirs);
            for s in [s2, l2].into_iter().flatten() {
                let _ = s.shutdown(Shutdown::Both);
            }
        })?;
        Ok(ours)
    }
}

fn http_connect<S: Read + Write>(s: &mut S, cfg: &ProxyCfg, host: &str, port: u16) -> io::Result<()> {
    let target = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if !cfg.user.is_empty() {
        let cred = b64(format!("{}:{}", cfg.user, cfg.pass).as_bytes());
        req.push_str(&format!("Proxy-Authorization: Basic {cred}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes())?;
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut b)? == 0 {
            return Err(err("Proxy closed the connection"));
        }
        head.push(b[0]);
        if head.len() > 16 * 1024 {
            return Err(err("Proxy sent an invalid response"));
        }
    }
    let text = String::from_utf8_lossy(&head);
    let status = text.lines().next().unwrap_or("");
    let code = status.split_whitespace().nth(1).unwrap_or("");
    match code {
        "200" => Ok(()),
        "407" => Err(err("Proxy authorization failed!")),
        _ => Err(err(format!("Proxy prevent this connection!\n{status}"))),
    }
}

fn socks5<S: Read + Write>(s: &mut S, cfg: &ProxyCfg, host: &str, port: u16, ipver: u8) -> io::Result<()> {
    let with_auth = !cfg.user.is_empty();
    if with_auth {
        s.write_all(&[5, 2, 0, 2])?;
    } else {
        s.write_all(&[5, 1, 0])?;
    }
    let mut r = [0u8; 2];
    s.read_exact(&mut r)?;
    if r[0] != 5 {
        return Err(err("Proxy sent an invalid response"));
    }
    match r[1] {
        0 => {}
        2 => {
            let (u, p) = (cfg.user.as_bytes(), cfg.pass.as_bytes());
            if u.len() > 255 || p.len() > 255 {
                return Err(err("Proxy authorization failed!"));
            }
            let mut m = vec![1, u.len() as u8];
            m.extend_from_slice(u);
            m.push(p.len() as u8);
            m.extend_from_slice(p);
            s.write_all(&m)?;
            s.read_exact(&mut r)?;
            if r[1] != 0 {
                return Err(err("Proxy authorization failed!"));
            }
        }
        _ => return Err(err("Proxy prevent this connection!\nNo acceptable authentication method")),
    }
    let mut req = vec![5, 1, 0];
    let literal: Option<IpAddr> = host.parse().ok();
    let local = match cfg.resolve {
        Resolve::Local => true,
        Resolve::Remote => false,
        Resolve::Auto => literal.is_some(),
    };
    let addr: Option<IpAddr> = if local {
        literal.or(resolve(host, port, ipver)?.first().map(|a| a.ip()))
    } else {
        literal
    };
    match addr {
        Some(IpAddr::V4(a)) => {
            req.push(1);
            req.extend_from_slice(&a.octets());
        }
        Some(IpAddr::V6(a)) => {
            req.push(4);
            req.extend_from_slice(&a.octets());
        }
        None => {
            if host.len() > 255 {
                return Err(err("Invalid host"));
            }
            req.push(3);
            req.push(host.len() as u8);
            req.extend_from_slice(host.as_bytes());
        }
    }
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req)?;
    let mut h = [0u8; 4];
    s.read_exact(&mut h)?;
    if h[1] != 0 {
        let why = match h[1] {
            1 => "general SOCKS server failure",
            2 => "connection not allowed by ruleset",
            3 => "network unreachable",
            4 => "host unreachable",
            5 => "connection refused",
            6 => "TTL expired",
            7 => "command not supported",
            8 => "address type not supported",
            _ => "unknown error",
        };
        return Err(err(format!("Proxy prevent this connection!\n{why}")));
    }
    let skip = match h[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut l = [0u8; 1];
            s.read_exact(&mut l)?;
            l[0] as usize
        }
        _ => return Err(err("Proxy sent an invalid response")),
    };
    let mut rest = vec![0u8; skip + 2];
    s.read_exact(&mut rest)?;
    Ok(())
}

fn socks4<S: Read + Write>(s: &mut S, cfg: &ProxyCfg, host: &str, port: u16) -> io::Result<()> {
    let literal: Option<std::net::Ipv4Addr> = host.parse().ok();
    let local = match cfg.resolve {
        Resolve::Local => true,
        Resolve::Remote => false,
        Resolve::Auto => literal.is_some(),
    };
    let ip = if local {
        match literal {
            Some(a) => Some(a),
            None => resolve(host, port, 4)?.iter().find_map(|a| match a.ip() {
                IpAddr::V4(v) => Some(v),
                _ => None,
            }),
        }
    } else {
        literal
    };
    let mut req = vec![4, 1];
    req.extend_from_slice(&port.to_be_bytes());
    match ip {
        Some(a) => req.extend_from_slice(&a.octets()),
        None => req.extend_from_slice(&[0, 0, 0, 1]), // SOCKS4a
    }
    req.extend_from_slice(cfg.user.as_bytes());
    req.push(0);
    if ip.is_none() {
        req.extend_from_slice(host.as_bytes());
        req.push(0);
    }
    s.write_all(&req)?;
    let mut r = [0u8; 8];
    s.read_exact(&mut r)?;
    if r[1] != 90 {
        return Err(err("Proxy prevent this connection!"));
    }
    Ok(())
}

fn telnet_proxy<S: Read + Write>(s: &mut S, cfg: &ProxyCfg, host: &str, port: u16) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(cfg.timeout.max(10) as u64 * 3);
    let mut seen: Vec<u8> = Vec::new();
    let mut b = [0u8; 256];
    loop {
        if Instant::now() > deadline {
            return Err(err("Proxy prevent this connection!"));
        }
        let n = s.read(&mut b)?;
        if n == 0 {
            return Err(err("Proxy closed the connection"));
        }
        seen.extend_from_slice(&b[..n]);
        // the earliest prompt in the collected text wins
        let hit = cfg
            .prompts
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.is_empty())
            .filter_map(|(i, p)| find(&seen, p.as_bytes()).map(|pos| (pos, i, p.len())))
            .min();
        let Some((pos, which, len)) = hit else {
            if seen.len() > 8192 {
                seen.drain(..seen.len() - 256);
            }
            continue;
        };
        seen.drain(..pos + len);
        match which {
            0 => {
                let line = if host.contains(':') {
                    format!("[{host}]:{port}\n")
                } else {
                    format!("{host}:{port}\n")
                };
                s.write_all(line.as_bytes())?;
            }
            1 => s.write_all(format!("{}\n", cfg.user).as_bytes())?,
            2 => s.write_all(format!("{}\n", cfg.pass).as_bytes())?,
            3 => return Ok(()),
            _ => return Err(err("Proxy prevent this connection!")),
        }
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn url_roundtrip() {
        let mut c = ProxyCfg::default();
        assert!(c.parse_url("socks://u:p@proxy.example:1081/"));
        assert_eq!((c.kind, c.host.as_str(), c.port), (ProxyType::Socks5, "proxy.example", 1081));
        assert_eq!((c.user.as_str(), c.pass.as_str()), ("u", "p"));
        assert_eq!(c.to_url(), "socks://u:p@proxy.example:1081/");
        assert!(c.parse_url("http://10.0.0.1"));
        assert_eq!(c.port, 8080);
        assert!(!c.parse_url("bogus://x"));
        assert_eq!(split_host_port("[::1]:22"), ("::1".into(), Some(22)));
        assert_eq!(split_host_port("fe80::1"), ("fe80::1".into(), None));
    }

    /// A proxy that speaks `kind` on one connection and then echoes.
    fn fake_proxy(kind: ProxyType) -> (u16, std::thread::JoinHandle<String>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut log = String::new();
            let mut b = [0u8; 512];
            match kind {
                ProxyType::Http => {
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") {
                        let n = s.read(&mut b).unwrap();
                        head.extend_from_slice(&b[..n]);
                    }
                    log = String::from_utf8_lossy(&head).into_owned();
                    s.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").unwrap();
                }
                ProxyType::Socks5 => {
                    s.read_exact(&mut b[..4]).unwrap();
                    s.write_all(&[5, 2]).unwrap();
                    let n = s.read(&mut b).unwrap();
                    log.push_str(&format!("auth={:?};", &b[..n]));
                    s.write_all(&[1, 0]).unwrap();
                    let n = s.read(&mut b).unwrap();
                    log.push_str(&format!("req={:?}", &b[..n]));
                    s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
                }
                ProxyType::Socks4 => {
                    let n = s.read(&mut b).unwrap();
                    log = format!("{:?}", &b[..n]);
                    s.write_all(&[0, 90, 0, 0, 0, 0, 0, 0]).unwrap();
                }
                ProxyType::Telnet => {
                    s.write_all(b"Welcome\r\n>> Host name: ").unwrap();
                    let n = s.read(&mut b).unwrap();
                    log = String::from_utf8_lossy(&b[..n]).into_owned();
                    s.write_all(b"-- Connected to there\r\n").unwrap();
                }
                ProxyType::None => {}
            }
            let n = s.read(&mut b).unwrap_or(0);
            let _ = s.write_all(&b[..n]);
            log
        });
        (port, h)
    }

    fn through(kind: ProxyType, host: &str) -> String {
        let (port, h) = fake_proxy(kind);
        let cfg = ProxyCfg {
            kind,
            host: "127.0.0.1".into(),
            port,
            user: "bob".into(),
            pass: "pw".into(),
            ..Default::default()
        };
        let mut s = connect(&cfg, host, 2323, 0, 5).unwrap();
        s.write_all(b"ping").unwrap();
        let mut b = [0u8; 4];
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        // the telnet proxy's trailing text may precede the echo
        let mut got = Vec::new();
        while !got.ends_with(b"ping") {
            let n = s.read(&mut b).unwrap();
            assert!(n > 0);
            got.extend_from_slice(&b[..n]);
        }
        h.join().unwrap()
    }

    #[test]
    fn http_proxy() {
        let log = through(ProxyType::Http, "target.example");
        assert!(log.starts_with("CONNECT target.example:2323 HTTP/1.1\r\n"));
        assert!(log.contains("Proxy-Authorization: Basic Ym9iOnB3\r\n"));
    }

    #[test]
    fn socks5_proxy_remote_resolve() {
        let log = through(ProxyType::Socks5, "target.example");
        assert!(log.contains("auth=[1, 3, 98, 111, 98, 2, 112, 119]"));
        // domain name address type with the port 2323
        assert!(log.contains("req=[5, 1, 0, 3, 14, 116"));
        assert!(log.ends_with("9, 19]"));
    }

    #[test]
    fn socks4a_proxy() {
        let log = through(ProxyType::Socks4, "target.example");
        assert!(log.starts_with("[4, 1, 9, 19, 0, 0, 0, 1, 98, 111, 98, 0, 116"));
    }

    #[test]
    fn telnet_proxy_prompts() {
        assert_eq!(through(ProxyType::Telnet, "target.example"), "target.example:2323\n");
    }
    /// An HTTP proxy that only speaks TLS ("http+ssl").
    #[test]
    fn http_proxy_over_tls() {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer};
        use std::sync::Arc;
        let ck = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        let cert: CertificateDer<'static> = ck.cert.der().clone();
        let key = PrivateKeyDer::Pkcs8(ck.key_pair.serialize_der().into());
        let server_cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.clone()], key)
            .unwrap();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (tcp, _) = l.accept().unwrap();
            let conn = rustls::ServerConnection::new(Arc::new(server_cfg)).unwrap();
            let mut st = rustls::StreamOwned::new(conn, tcp);
            let mut head = Vec::new();
            let mut b = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                st.read_exact(&mut b).unwrap();
                head.push(b[0]);
            }
            let head = String::from_utf8(head).unwrap();
            assert!(head.starts_with("CONNECT target.example:2323 HTTP/1.1\r\n"), "{head}");
            assert!(head.contains("Proxy-Authorization: Basic dTpw\r\n"), "{head}");
            st.write_all(b"HTTP/1.1 200 Connection established\r\n\r\nhello from the far side\n").unwrap();
            // echo in upper case until the client closes
            let mut buf = [0u8; 256];
            loop {
                match st.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => st.write_all(&buf[..n].to_ascii_uppercase()).unwrap(),
                }
            }
        });
        let mut cfg = ProxyCfg::default();
        assert!(cfg.parse_url(&format!("http+ssl://u:p@localhost:{port}/")));
        assert!(cfg.tls && cfg.kind == ProxyType::Http);
        assert_eq!(cfg.to_url(), format!("http+ssl://u:p@localhost:{port}/"));
        let mut s = connect_with(&cfg, "target.example", 2323, 0, 5, Some(cert)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut got = [0u8; 24];
        s.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"hello from the far side\n");
        // more than one TLS record each way
        let big = vec![b'a'; 100_000];
        s.write_all(&big).unwrap();
        let mut back = vec![0u8; big.len()];
        s.read_exact(&mut back).unwrap();
        assert!(back.iter().all(|b| *b == b'A'));
        drop(s);
        server.join().unwrap();
        // an untrusted certificate is refused
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        cfg.port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let (mut tcp, _) = l.accept().unwrap();
            let mut junk = [0u8; 64];
            let _ = tcp.read(&mut junk);
        });
        assert!(connect_with(&cfg, "target.example", 23, 0, 5, None).is_err());
        t.join().unwrap();
    }

    #[test]
    fn tls_type_names() {
        assert_eq!(parse_type("socks5+ssl"), Some((ProxyType::Socks5, true)));
        assert_eq!(parse_type("SSL"), Some((ProxyType::None, true)));
        assert_eq!(parse_type("none+ssl"), Some((ProxyType::None, true)));
        assert_eq!(parse_type("telnet"), Some((ProxyType::Telnet, false)));
        assert_eq!(parse_type("gopher"), None);
        assert_eq!(type_name(ProxyType::Http, true), "http+ssl");
        assert_eq!(type_name(ProxyType::None, true), "ssl");
        assert_eq!(parse_type(&type_name(ProxyType::Socks5, true)), Some((ProxyType::Socks5, true)));
    }
}
