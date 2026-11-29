//! Command line (ParseParam of ttset.c plus the options the TTSSH and
//! TTProxy plug-ins add).  The same syntax is used for host list entries
//! and for the macro command `connect`.

use crate::comm::proxy::{split_host_port, ProxyCfg};
use crate::comm::ssh::{AuthMethod, Forward};
use crate::comm::Target;
use crate::settings::{expand_path, resolve_path, Settings};
use std::path::PathBuf;

#[derive(Clone, Debug, Default)]
pub struct Launch {
    pub ini: Option<PathBuf>,
    pub target: Option<Target>,
    pub keyboard_cnf: Option<PathBuf>,
    pub macro_file: Option<String>,
    pub log_file: Option<PathBuf>,
    pub no_log: bool,
    pub hide_window: bool,
    pub minimize: bool,
    pub hide_title: bool,
    pub duplicate: bool,
    /// Name of the IPC endpoint a macro waits on (`/D=`).
    pub link_topic: Option<String>,
    pub ip_version: u8,
    pub no_tcp_echo_cr: bool,
    pub wait_com: bool,
    pub proxy: Option<ProxyCfg>,
    pub ssh_user: Option<String>,
    pub ssh_password: Option<String>,
    pub ssh_auth: Option<AuthMethod>,
    pub ssh_keyfile: Option<String>,
    pub ssh_ask4passwd: bool,
    pub ssh_forwards: Vec<Forward>,
    pub ssh_agent: Option<bool>,
    pub ssh_compress: Option<u8>,
    pub ssh_no_warning: bool,
    pub ssh_version: Option<u8>,
    pub errors: Vec<String>,
    pub show_help: bool,
    pub show_version: bool,
    /// Password handed over on an inherited descriptor (Duplicate session).
    pub password_fd: Option<i32>,
    /// Started as the macro runner (`--macro`): no terminal until `connect`.
    pub macro_only: bool,
}

fn port_by_name(s: &str) -> Option<u16> {
    if let Ok(n) = s.parse::<u16>() {
        return (n > 0).then_some(n);
    }
    Some(match s.to_ascii_lowercase().as_str() {
        "telnet" => 23,
        "ssh" => 22,
        "ftp" => 21,
        "smtp" => 25,
        "http" => 80,
        "https" => 443,
        "pop3" => 110,
        "nntp" => 119,
        "login" => 513,
        "shell" => 514,
        _ => return None,
    })
}

fn on_off(s: &str) -> bool {
    s.eq_ignore_ascii_case("on")
}

/// `/NAME=value`, case-insensitive on the name.
fn opt<'a>(arg: &'a str, name: &str) -> Option<&'a str> {
    let a = arg.as_bytes();
    let n = name.as_bytes();
    if a.len() >= n.len() && a[..n.len()].eq_ignore_ascii_case(n) {
        Some(&arg[n.len()..])
    } else {
        None
    }
}

fn flag(arg: &str, name: &str) -> bool {
    arg.eq_ignore_ascii_case(name)
}

/// Parse parameters (without the program name) and apply the ones that are
/// settings to `ts`.
pub fn parse(args: &[String], ts: &mut Settings) -> Launch {
    let mut l = Launch::default();
    let home = ts.path.parent().map(|p| p.to_path_buf()).unwrap_or_default();

    // the setup file comes first: other options override what it says
    for a in args {
        if let Some(f) = opt(a, "/F=") {
            let mut p = resolve_path(&home, f);
            if p.extension().is_none() {
                p.set_extension("INI");
            }
            if p.is_file() {
                *ts = Settings::load(Some(&p));
                l.ini = Some(p);
            } else {
                l.errors.push(format!("Cannot read the setup file {}", p.display()));
            }
            break;
        }
    }

    let mut host: Option<String> = None;
    let mut just_after_host = false;
    let mut host_flag = false;
    let mut is_serial = false;
    let mut is_pipe = false;
    let mut replay: Option<PathBuf> = None;
    let mut com: Option<String> = None;
    let mut tcp_port: Option<u16> = None;
    let mut telnet: Option<bool> = None;
    let mut ssh: Option<bool> = None;
    let mut local_shell = false;

    for a in args {
        let a = a.as_str();
        if host_flag {
            just_after_host = true;
            host_flag = false;
        }
        if opt(a, "/F=").is_some() {
            // handled above
        } else if let Some(v) = opt(a, "/AUTOWINCLOSE=") {
            ts.set_on("AutoWinClose", on_off(v));
        } else if let Some(v) = opt(a, "/SPEED=").or_else(|| opt(a, "/BAUD=")) {
            is_serial = true;
            if let Ok(n) = v.parse::<u32>() {
                ts.set_int("BaudRate", n as i64);
            }
        } else if flag(a, "/B") {
            ts.set_on("TelBin", true);
        } else if let Some(v) = opt(a, "/C=") {
            is_serial = true;
            com = Some(v.to_owned());
        } else if let Some(v) = opt(a, "/CDATABIT=") {
            is_serial = true;
            ts.set("DataBit", v);
        } else if let Some(v) = opt(a, "/CPARITY=") {
            is_serial = true;
            ts.set("Parity", v);
        } else if let Some(v) = opt(a, "/CSTOPBIT=") {
            is_serial = true;
            ts.set("StopBit", v);
        } else if let Some(v) = opt(a, "/CFLOWCTRL=") {
            is_serial = true;
            ts.set("FlowCtrl", v);
        } else if let Some(v) = opt(a, "/CDELAYPERCHAR=") {
            is_serial = true;
            ts.set("DelayPerChar", v);
        } else if let Some(v) = opt(a, "/CDELAYPERLINE=") {
            is_serial = true;
            ts.set("DelayPerLine", v);
        } else if flag(a, "/WAITCOM") {
            l.wait_com = true;
        } else if let Some(v) = opt(a, "/D=") {
            l.link_topic = Some(v.to_owned());
        } else if flag(a, "/DS") {
            ts.set_on("HostDialogOnStartup", false);
        } else if flag(a, "/E") {
            l.no_tcp_echo_cr = true;
        } else if flag(a, "/ES") {
            ts.set_on("HostDialogOnStartup", true);
        } else if let Some(v) = opt(a, "/FD=") {
            let p = expand_path(v);
            if p.is_dir() {
                ts.set("FileDir", p.to_string_lossy());
            }
        } else if flag(a, "/H") {
            l.hide_title = true;
            ts.set_on("HideTitle", true);
        } else if flag(a, "/I") {
            l.minimize = true;
        } else if let Some(v) = opt(a, "/K=") {
            let mut p = resolve_path(&home, v);
            if p.extension().is_none() {
                p.set_extension("CNF");
            }
            l.keyboard_cnf = Some(p);
        } else if let Some(v) = opt(a, "/KR=") {
            ts.set("KanjiReceive", v);
        } else if let Some(v) = opt(a, "/KT=") {
            ts.set("KanjiSend", v);
        } else if let Some(v) = opt(a, "/L=") {
            l.log_file = Some(resolve_path(&ts.log_default_dir(), v));
        } else if let Some(v) = opt(a, "/MN=") {
            ts.set("MulticastName", v);
        } else if let Some(v) = opt(a, "/M=") {
            l.macro_file = Some(if v.is_empty() { "*".into() } else { v.to_owned() });
        } else if flag(a, "/M") {
            l.macro_file = Some("*".into());
        } else if flag(a, "/NOLOG") {
            l.no_log = true;
            ts.set_on("LogAutoStart", false);
        } else if let Some(v) = opt(a, "/OSC52=") {
            let v = v.to_ascii_lowercase();
            ts.set(
                "ClipboardAccessFromRemote",
                match v.as_str() {
                    "on" | "readwrite" => "on",
                    "read" => "read",
                    "write" => "write",
                    _ => "off",
                },
            );
        } else if let Some(v) = opt(a, "/P=") {
            tcp_port = port_by_name(v);
        } else if flag(a, "/PIPE") || flag(a, "/NAMEDPIPE") {
            is_pipe = true;
        } else if let Some(v) = opt(a, "/R=") {
            if !v.is_empty() {
                replay = Some(resolve_path(&home, v));
            }
        } else if flag(a, "/T=0") {
            telnet = Some(false);
        } else if flag(a, "/T=1") {
            telnet = Some(true);
        } else if let Some(v) = opt(a, "/TEKICON=") {
            ts.set("TEKIcon", v);
        } else if let Some(v) = opt(a, "/THEME=") {
            ts.set_in("BG", "BGThemeFile", resolve_path(&home, v).to_string_lossy());
            ts.set_in("BG", "BGEnable", "1");
        } else if let Some(v) = opt(a, "/VTICON=") {
            ts.set("VTIcon", v);
        } else if flag(a, "/V") {
            l.hide_window = true;
        } else if let Some(v) = opt(a, "/W=") {
            ts.set("Title", v);
        } else if let Some(v) = opt(a, "/X=") {
            if let Ok(x) = v.parse::<i64>() {
                let mut pos = ts.ints("VTPos");
                pos.resize(2, 0);
                if pos[1] == i32::MIN as i64 {
                    pos[1] = 0;
                }
                pos[0] = x;
                ts.set_ints("VTPos", &pos);
            }
        } else if let Some(v) = opt(a, "/Y=") {
            if let Ok(y) = v.parse::<i64>() {
                let mut pos = ts.ints("VTPos");
                pos.resize(2, 0);
                if pos[0] == i32::MIN as i64 {
                    pos[0] = 0;
                }
                pos[1] = y;
                ts.set_ints("VTPos", &pos);
            }
        } else if flag(a, "/4") {
            l.ip_version = 4;
        } else if flag(a, "/6") {
            l.ip_version = 6;
        } else if flag(a, "/DUPLICATE") {
            l.duplicate = true;
        } else if let Some(v) = opt(a, "/TIMEOUT=") {
            if let Ok(n) = v.parse::<i64>() {
                if n >= 0 {
                    ts.set_int("ConnectingTimeout", n);
                }
            }
        // ---- TTSSH
        } else if flag(a, "/ssh") || flag(a, "/ssh2") {
            ssh = Some(true);
            l.ssh_version = Some(2);
        } else if flag(a, "/ssh1") {
            ssh = Some(true);
            l.ssh_version = Some(1);
        } else if flag(a, "/telnet") || flag(a, "/nossh") {
            ssh = Some(false);
        } else if let Some(v) = opt(a, "/auth=") {
            match AuthMethod::from_arg(v) {
                Some(m) => l.ssh_auth = Some(m),
                None => l.errors.push(format!("Unknown authentication method: {v}")),
            }
        } else if let Some(v) = opt(a, "/user=") {
            l.ssh_user = Some(v.to_owned());
        } else if let Some(v) = opt(a, "/passwd=") {
            l.ssh_password = Some(v.to_owned());
        } else if let Some(v) = opt(a, "/keyfile=") {
            l.ssh_keyfile = Some(v.to_owned());
        } else if flag(a, "/ask4passwd") {
            l.ssh_ask4passwd = true;
        } else if let Some(v) = opt(a, "/passwd-fd=") {
            l.password_fd = v.parse().ok();
        } else if flag(a, "/nosecuritywarning") {
            l.ssh_no_warning = true;
        } else if let Some(v) = opt(a, "/ssh-L") {
            l.ssh_forwards.extend(Forward::parse(&format!("L{v}")));
        } else if let Some(v) = opt(a, "/ssh-R") {
            l.ssh_forwards.extend(Forward::parse(&format!("R{v}")));
        } else if let Some(v) = opt(a, "/ssh-D") {
            l.ssh_forwards.extend(Forward::parse(&format!("D{v}")));
        } else if flag(a, "/ssh-X") {
            l.ssh_forwards.extend(Forward::parse("X"));
        } else if a == "/ssh-A" {
            l.ssh_agent = Some(true);
        } else if a == "/ssh-a" {
            l.ssh_agent = Some(false);
        } else if let Some(v) = opt(a, "/ssh-C") {
            l.ssh_compress = Some(v.trim_start_matches('=').parse().unwrap_or(6));
        } else if opt(a, "/ssh-").is_some() || opt(a, "/ssh").is_some() {
            // other TTSSH switches (/ssh-v, /ssh-f=...) have no effect here
        // ---- TTProxy
        } else if let Some(v) = opt(a, "/proxy=").or_else(|| opt(a, "-proxy=")) {
            let mut p = ProxyCfg::from_settings(ts);
            if p.parse_url(v) {
                l.proxy = Some(p);
            } else {
                l.errors.push(format!("Invalid proxy: {v}"));
            }
        } else if flag(a, "-noproxy") || flag(a, "/noproxy") {
            let mut p = ProxyCfg::from_settings(ts);
            p.parse_url("none://");
            l.proxy = Some(p);
        // ---- this port
        } else if flag(a, "/SHELL") || flag(a, "/CYGWIN") {
            local_shell = true;
        } else if flag(a, "--help") || flag(a, "-h") || flag(a, "/?") {
            l.show_help = true;
        } else if flag(a, "--version") {
            l.show_version = true;
        } else if !a.starts_with('/') && !a.is_empty() {
            if just_after_host {
                if let Some(p) = port_by_name(a) {
                    tcp_port = Some(p);
                    continue;
                }
            }
            host = Some(a.to_owned());
            host_flag = true;
            just_after_host = false;
        } else if a.starts_with('/') && std::path::Path::new(a).exists() && host.is_none() {
            // an absolute path: a serial device, a socket or a log to replay
            let p = std::path::Path::new(a);
            use std::os::unix::fs::FileTypeExt;
            match p.metadata().map(|m| m.file_type()) {
                Ok(t) if t.is_char_device() => {
                    is_serial = true;
                    com = Some(a.to_owned());
                }
                Ok(t) if t.is_socket() || t.is_fifo() => {
                    is_pipe = true;
                    host = Some(a.to_owned());
                }
                _ => {}
            }
        }
    }

    // ---- work out what to connect to
    if let Some(file) = replay {
        l.target = Some(Target::Replay { file });
    } else if local_shell {
        let configured = ts.str("LocalShell").trim().to_owned();
        l.target = Some(Target::Shell {
            command: host.clone().or((!configured.is_empty()).then_some(configured)),
            dir: None,
        });
    } else if is_pipe || host.as_deref().is_some_and(|h| h.starts_with("\\\\.\\pipe\\")) {
        if let Some(h) = host {
            l.target = Some(Target::Pipe { path: h });
        }
    } else if let Some(h) = host {
        let parsed = parse_host(&h);
        let mut use_ssh = ssh;
        let mut port = tcp_port;
        let mut tel = telnet;
        match parsed.scheme {
            Scheme::Ssh => use_ssh = use_ssh.or(Some(true)),
            Scheme::Telnet => {
                use_ssh = Some(false);
                tel = tel.or(Some(true));
                port = port.or(parsed.port).or(Some(23));
            }
            Scheme::None => {}
        }
        if let Some(u) = parsed.user {
            l.ssh_user.get_or_insert(u);
        }
        if let Some(pw) = parsed.password {
            l.ssh_password.get_or_insert(pw);
        }
        let port = port.or(parsed.port);
        // TTSSH: without /ssh or /telnet the port decides
        let ssh_enabled = ts.int_in("TTSSH", "Enabled") != 0;
        let default_port = ts.int_or("TCPPort", 22).clamp(1, 65535) as u16;
        let use_ssh = match use_ssh {
            Some(v) => v,
            None => ssh_enabled && tel != Some(true) && port.unwrap_or(default_port) == 22,
        };
        if use_ssh {
            l.target = Some(Target::Ssh {
                host: parsed.host,
                port: port.unwrap_or(22),
            });
        } else {
            let tel_port = ts.int("TelPort").clamp(1, 65535) as u16;
            let port = port.unwrap_or(if tel == Some(true) { tel_port } else { default_port.max(1) });
            if port != 0 {
                ts.set_int("TCPPort", port as i64);
            }
            if let Some(t) = tel {
                ts.set_on("Telnet", t);
            }
            l.target = Some(Target::Tcp {
                host: parsed.host,
                port,
                telnet: tel.unwrap_or_else(|| ts.on("Telnet")),
            });
        }
        ts.set("Port", "tcpip");
    } else if is_serial {
        ts.set("Port", "serial");
        if let Some(c) = com {
            let device = match c.parse::<u32>() {
                Ok(n) => {
                    ts.set_int("ComPort", n as i64);
                    crate::comm::serial::device_for_number(n)
                }
                Err(_) => c,
            };
            ts.set("ComPortDevice", &device);
            l.target = Some(Target::Serial { device });
        }
    }
    l
}

#[derive(Debug, PartialEq, Eq)]
pub enum Scheme {
    None,
    Ssh,
    Telnet,
}

#[derive(Debug, PartialEq, Eq)]
pub struct HostSpec {
    pub scheme: Scheme,
    pub user: Option<String>,
    pub password: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

/// `host`, `host:port`, `[v6]:port`, `user@host`, `ssh://user:pw@host:port/`,
/// `telnet://host/`.
pub fn parse_host(s: &str) -> HostSpec {
    let mut rest = s.trim();
    let mut scheme = Scheme::None;
    let lower = rest.to_ascii_lowercase();
    for (prefix, sc) in [
        ("ssh://", Scheme::Ssh),
        ("ssh1://", Scheme::Ssh),
        ("ssh2://", Scheme::Ssh),
        ("slogin://", Scheme::Ssh),
        ("slogin1://", Scheme::Ssh),
        ("slogin2://", Scheme::Ssh),
        ("telnet://", Scheme::Telnet),
        ("tn3270://", Scheme::Telnet),
    ] {
        if lower.starts_with(prefix) {
            rest = &rest[prefix.len()..];
            scheme = sc;
            break;
        }
    }
    if scheme != Scheme::None {
        rest = rest.split('/').next().unwrap_or(rest);
    }
    let (mut user, mut password) = (None, None);
    if let Some((cred, h)) = rest.rsplit_once('@') {
        let (u, p) = match cred.split_once(':') {
            Some((u, p)) => (u, Some(p.to_owned())),
            None => (cred, None),
        };
        user = Some(u.to_owned());
        password = p;
        rest = h;
    }
    // "host:service" with a service name
    let (host, mut port) = split_host_port(rest);
    let mut host = host;
    if port.is_none() && !rest.starts_with('[') && rest.matches(':').count() == 1 {
        if let Some((h, svc)) = rest.split_once(':') {
            if let Some(p) = port_by_name(svc) {
                host = h.to_owned();
                port = Some(p);
            }
        }
    }
    HostSpec {
        scheme,
        user,
        password,
        host,
        port,
    }
}

pub const USAGE: &str = "\
Usage: hatoba [host[:port]] [options]
       hatoba ssh://user@host[:port]
       hatoba telnet://host[:port]
       hatoba /C=<serial device or number> [/BAUD=<n>]

Connection
  /ssh /ssh2            connect with SSH        /telnet /nossh  do not use SSH
  /P=<port>             TCP port                /T=0|1          Telnet off/on
  /4  /6                force IPv4 / IPv6       /TIMEOUT=<sec>  connect timeout
  /C=<dev>              serial port (/dev/ttyUSB0, or n for the n-th port)
  /BAUD=<n> /CDATABIT=7|8 /CPARITY=none|odd|even|mark|space /CSTOPBIT=1|2
  /CFLOWCTRL=x|hard|rtscts|dsrdtr|none /CDELAYPERCHAR=<ms> /CDELAYPERLINE=<ms>
  /PIPE <path>          Unix domain socket or FIFO (named pipe)
  /SHELL [command]      local shell (\"Cygwin connection\" of the Windows version)
  /R=<file>             replay a log file
  /proxy=<type>://[user:pass@]host:port   type: http, socks, socks4, telnet

SSH
  /user=<name> /passwd=<password> /auth=password|publickey|challenge|pageant
  /keyfile=<file> /ask4passwd /nosecuritywarning
  /ssh-L<port>:<host>:<port> /ssh-R<port>:<host>:<port> /ssh-D<port> /ssh-X /ssh-A

Program
  /F=<file>             setup file (TERATERM.INI)   /K=<file>  keyboard setup file
  /L=<file>             start logging               /NOLOG     no automatic log
  /M=<file>             run a macro                 /W=<title> window title
  /X=<x> /Y=<y>         window position             /I         start minimized
  /V                    start hidden                /H         hide the title bar
  /KR=<enc> /KT=<enc>   receive / transmit encoding (UTF-8, SJIS, EUC, ...)
  /FD=<dir>             file transfer directory     /THEME=<file>
  /DS /ES               do not / do show the New connection dialog on start
  /AUTOWINCLOSE=on|off  /OSC52=on|off|read|write    /DUPLICATE

Other tools in this program: --macro (ttpmacro), --menu (ttpmenu), --keycode
";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ini::Ini;

    fn ts() -> Settings {
        Settings {
            ini: Ini::default(),
            path: PathBuf::from("/nonexistent/TERATERM.INI"),
        }
    }

    fn p(args: &[&str]) -> (Launch, Settings) {
        let mut t = ts();
        let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let l = parse(&a, &mut t);
        (l, t)
    }

    #[test]
    fn hosts() {
        assert_eq!(parse_host("example.com:2222").port, Some(2222));
        assert_eq!(parse_host("example.com:telnet").port, Some(23));
        let h = parse_host("ssh://bob:secret@[2001:db8::1]:22/");
        assert_eq!(
            (h.scheme, h.user.as_deref(), h.password.as_deref(), h.host.as_str(), h.port),
            (Scheme::Ssh, Some("bob"), Some("secret"), "2001:db8::1", Some(22))
        );
        let h = parse_host("telnet://host.example/");
        assert_eq!((h.scheme, h.host.as_str(), h.port), (Scheme::Telnet, "host.example", None));
        assert_eq!(parse_host("fe80::1").host, "fe80::1");
    }

    #[test]
    fn tcp_and_ssh_targets() {
        let (l, _) = p(&["myhost"]);
        assert_eq!(
            l.target,
            Some(Target::Ssh {
                host: "myhost".into(),
                port: 22
            })
        );
        let (l, t) = p(&["myhost:23"]);
        assert_eq!(
            l.target,
            Some(Target::Tcp {
                host: "myhost".into(),
                port: 23,
                telnet: true
            })
        );
        assert_eq!(t.int("TCPPort"), 23);
        let (l, _) = p(&["user@myhost:10022", "/ssh", "/auth=publickey", "/keyfile=id", "/ssh-L8080:in:80", "/ssh-X"]);
        assert_eq!(
            l.target,
            Some(Target::Ssh {
                host: "myhost".into(),
                port: 10022
            })
        );
        assert_eq!(l.ssh_user.as_deref(), Some("user"));
        assert_eq!(l.ssh_auth, Some(AuthMethod::PublicKey));
        assert_eq!(l.ssh_forwards.len(), 2);
        let (l, _) = p(&["host", "8023", "/T=0"]);
        assert_eq!(
            l.target,
            Some(Target::Tcp {
                host: "host".into(),
                port: 8023,
                telnet: false
            })
        );
        let (l, _) = p(&["telnet://box/"]);
        assert_eq!(
            l.target,
            Some(Target::Tcp {
                host: "box".into(),
                port: 23,
                telnet: true
            })
        );
        let (l, _) = p(&["host", "/nossh"]);
        assert!(matches!(l.target, Some(Target::Tcp { .. })));
    }

    #[test]
    fn serial_and_misc() {
        let (l, t) = p(&["/C=/dev/ttyUSB7", "/BAUD=115200", "/CPARITY=even"]);
        assert_eq!(
            l.target,
            Some(Target::Serial {
                device: "/dev/ttyUSB7".into()
            })
        );
        assert_eq!(t.int("BaudRate"), 115200);
        assert_eq!(t.str("Parity"), "even");
        assert_eq!(t.str("Port"), "serial");
        let (l, t) = p(&["/R=/tmp/x.log", "/W=My Title", "/X=10", "/Y=20", "/KR=SJIS", "/M=a.ttl", "/DS"]);
        assert!(matches!(l.target, Some(Target::Replay { .. })));
        assert_eq!(t.str("Title"), "My Title");
        assert_eq!(t.ints("VTPos"), vec![10, 20]);
        assert_eq!(t.str("KanjiReceive"), "SJIS");
        assert_eq!(l.macro_file.as_deref(), Some("a.ttl"));
        assert!(!t.on("HostDialogOnStartup"));
        let (l, _) = p(&["/proxy=socks://p:1080", "h"]);
        assert_eq!(l.proxy.unwrap().host, "p");
        let (l, _) = p(&["/SHELL"]);
        assert!(matches!(l.target, Some(Target::Shell { .. })));
        let (l, _) = p(&["\\\\.\\pipe\\vm-serial"]);
        assert!(matches!(l.target, Some(Target::Pipe { .. })));
    }
}
