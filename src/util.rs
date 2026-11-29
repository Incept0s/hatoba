//! Small helpers shared by several modules.

use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// `strftime` with the extra `%N` (milliseconds) Tera Term supports.
pub fn strftime_at(fmt: &str, when: SystemTime, utc: bool) -> String {
    let d = when.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs() as libc::time_t;
    let ms = d.subsec_millis();
    let fmt = fmt.replace("%N", &format!("{ms:03}"));
    if fmt.is_empty() {
        return String::new();
    }
    let Ok(cfmt) = CString::new(fmt.clone()) else { return fmt };
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if utc {
            libc::gmtime_r(&secs, &mut tm);
        } else {
            libc::localtime_r(&secs, &mut tm);
        }
        let mut buf = vec![0u8; fmt.len() * 8 + 128];
        let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), cfmt.as_ptr(), &tm);
        buf.truncate(n);
        String::from_utf8_lossy(&buf).into_owned()
    }
}

pub fn strftime(fmt: &str, utc: bool) -> String {
    strftime_at(fmt, SystemTime::now(), utc)
}

/// `days HH:MM:SS.mmm`, as strelapsedW().
pub fn elapsed_str(ms: u128) -> String {
    let msecs = ms % 1000;
    let s = ms / 1000;
    format!(
        "{} {:02}:{:02}:{:02}.{:03}",
        s / 86400,
        (s / 3600) % 24,
        (s / 60) % 60,
        s % 60,
        msecs
    )
}

/// Replace characters that are not allowed in file names on Windows too,
/// so names stay portable between the two versions.
pub fn sanitize_filename(name: &str, repl: char) -> String {
    name.chars()
        .map(|c| {
            if (c as u32) < 0x20 || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                repl
            } else {
                c
            }
        })
        .collect()
}

/// Split a command line the way the Windows version parses its parameters:
/// blanks separate, double quotes group, `""` inside quotes is a quote.
pub fn split_params(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_q = false;
    let mut any = false;
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            if in_q && chars.get(i + 1) == Some(&'"') {
                cur.push('"');
                i += 1;
            } else {
                in_q = !in_q;
            }
            any = true;
        } else if (c == ' ' || c == '\t') && !in_q {
            if any {
                out.push(std::mem::take(&mut cur));
                any = false;
            }
        } else if c == ';' && !in_q && !any {
            // the rest is a comment (host list entries)
            break;
        } else {
            cur.push(c);
            any = true;
        }
        i += 1;
    }
    if any {
        out.push(cur);
    }
    out
}

/// Quote one parameter for `split_params`.
pub fn quote_param(s: &str) -> String {
    if s.is_empty() || s.contains([' ', '\t', '"', ';']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

/// Start a program without waiting for it and without it becoming a zombie.
pub fn spawn_detached(program: &str, args: &[String]) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let mut cmd = std::process::Command::new(program);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Open a file, directory or URL with the desktop's default application.
pub fn open_external(what: &str) -> std::io::Result<()> {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    spawn_detached(opener, &[what.to_owned()])
}

/// Run a user configured command (`ViewlogEditor`, `ClickableUrlBrowser`).
/// A program name ending in `.exe` is a leftover of a Windows INI file and
/// falls back to the desktop default.
pub fn run_configured(program: &str, args: &str, target: &str) -> std::io::Result<()> {
    let p = program.trim();
    if p.is_empty() || p.to_ascii_lowercase().ends_with(".exe") {
        return open_external(target);
    }
    let mut argv = split_params(args);
    argv.push(target.to_owned());
    let parts = split_params(p);
    let (prog, mut pre) = match parts.split_first() {
        Some((a, rest)) => (a.clone(), rest.to_vec()),
        None => return open_external(target),
    };
    pre.extend(argv);
    spawn_detached(&prog, &pre)
}

pub fn this_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("hatoba"))
}

/// Start another instance of this program.
pub fn spawn_self(tool: &str, args: &[String]) -> std::io::Result<()> {
    let exe = this_exe();
    let mut argv = Vec::new();
    if tool != "hatoba" {
        argv.push(format!("--{tool}"));
    }
    argv.extend_from_slice(args);
    spawn_detached(&exe.to_string_lossy(), &argv)
}

pub fn hostname() -> String {
    nix::unistd::gethostname()
        .map(|h| h.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn username() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| {
            nix::unistd::User::from_uid(nix::unistd::getuid())
                .ok()
                .flatten()
                .map(|u| u.name)
                .unwrap_or_default()
        })
}

pub fn strerror(errno: i32) -> String {
    unsafe {
        let p = libc::strerror(errno);
        if p.is_null() {
            String::new()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }
}

/// A name that does not exist yet: `file`, `file1`, `file2`... keeping the
/// extension (AutoFileRename of the file transfer protocols).
pub fn unique_name(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|s| s.to_string_lossy().into_owned());
    let dir = path.parent().unwrap_or(Path::new("."));
    for i in 1..100_000 {
        let name = match &ext {
            Some(e) => format!("{stem}{i}.{e}"),
            None => format!("{stem}{i}"),
        };
        let p = dir.join(name);
        if !p.exists() {
            return p;
        }
    }
    path.to_path_buf()
}

pub fn human_size(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params() {
        assert_eq!(split_params(r#"host:23 /F="my file.ini" /X=10"#), ["host:23", "/F=my file.ini", "/X=10"]);
        assert_eq!(split_params(r#""a ""b"" c" d ;comment"#), [r#"a "b" c"#, "d"]);
        assert_eq!(split_params("/C=1 ;serial port"), ["/C=1"]);
        assert_eq!(quote_param("a b"), "\"a b\"");
        assert_eq!(split_params(&quote_param("x \"y\"")), ["x \"y\""]);
    }

    #[test]
    fn time_formats() {
        let t = UNIX_EPOCH + std::time::Duration::from_millis(86_400_000 + 3_723_045);
        assert_eq!(strftime_at("%Y-%m-%d %H:%M:%S.%N", t, true), "1970-01-02 01:02:03.045");
        assert_eq!(elapsed_str(90_061_007), "1 01:01:01.007");
    }

    #[test]
    fn names() {
        assert_eq!(sanitize_filename("a:b/c?", '_'), "a_b_c_");
        assert_eq!(human_size(1536), "1.5 KB");
    }
}
