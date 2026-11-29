//! TTL commands that do not need the terminal: strings, files, system.

use super::{bytes_to_string, lower, n, s, string_bytes, OpenFile, Res, Ttl, Value, Var};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

fn sub(st: &str, from: usize, len: usize) -> String {
    let b = st.as_bytes();
    let from = from.min(b.len());
    let to = from.saturating_add(len).min(b.len());
    bytes_to_string(b[from..to].to_vec())
}

/// `\n`, `\t`, `\x41`, `\101` ... (strspecial, dispstr).
pub fn special(st: &str) -> String {
    bytes_to_string(crate::plugins::unescape(st))
}

pub fn crc16(data: &[u8]) -> u16 {
    // CRC-16/CCITT as used by the macro (reflected, initial value 0)
    let mut crc = 0u16;
    for b in data {
        crc ^= *b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0x8408 } else { crc >> 1 };
        }
    }
    crc
}

/// C style `%` formatting for integers and strings.
pub fn format(fmt: &str, args: &[Value]) -> Result<String, String> {
    let f: Vec<char> = fmt.chars().collect();
    let mut out = String::new();
    let mut ai = 0;
    let mut i = 0;
    while i < f.len() {
        if f[i] != '%' {
            out.push(f[i]);
            i += 1;
            continue;
        }
        i += 1;
        if f.get(i) == Some(&'%') {
            out.push('%');
            i += 1;
            continue;
        }
        let (mut left, mut zero, mut plus, mut space, mut alt) = (false, false, false, false, false);
        while let Some(c) = f.get(i) {
            match c {
                '-' => left = true,
                '0' => zero = true,
                '+' => plus = true,
                ' ' => space = true,
                '#' => alt = true,
                _ => break,
            }
            i += 1;
        }
        let mut num = |i: &mut usize| -> Option<usize> {
            let st = *i;
            while f.get(*i).is_some_and(|c| c.is_ascii_digit()) {
                *i += 1;
            }
            f[st..*i].iter().collect::<String>().parse().ok()
        };
        let width = num(&mut i).unwrap_or(0);
        let prec = if f.get(i) == Some(&'.') {
            i += 1;
            Some(num(&mut i).unwrap_or(0))
        } else {
            None
        };
        let conv = *f.get(i).ok_or("Invalid format")?;
        i += 1;
        let arg = args.get(ai).ok_or("Too few arguments for the format")?;
        ai += 1;
        let body = match (conv, arg) {
            ('d' | 'i', Value::Int(v)) => {
                let mut b = v.unsigned_abs().to_string();
                if let Some(p) = prec {
                    b = format!("{b:0>p$}");
                }
                let sign = if *v < 0 { "-" } else if plus { "+" } else if space { " " } else { "" };
                if zero && !left && prec.is_none() {
                    let w = width.saturating_sub(sign.len());
                    b = format!("{b:0>w$}");
                }
                format!("{sign}{b}")
            }
            ('u' | 'x' | 'X' | 'o', Value::Int(v)) => {
                let u = *v as u32;
                let mut b = match conv {
                    'u' => u.to_string(),
                    'x' => format!("{u:x}"),
                    'X' => format!("{u:X}"),
                    _ => format!("{u:o}"),
                };
                if let Some(p) = prec {
                    b = format!("{b:0>p$}");
                }
                let pre = match conv {
                    'x' if alt && u != 0 => "0x",
                    'X' if alt && u != 0 => "0X",
                    'o' if alt => "0",
                    _ => "",
                };
                if zero && !left && prec.is_none() {
                    let w = width.saturating_sub(pre.len());
                    b = format!("{b:0>w$}");
                }
                format!("{pre}{b}")
            }
            ('c', Value::Int(v)) => bytes_to_string(vec![*v as u8]),
            ('s', Value::Str(v)) => match prec {
                Some(p) => v.chars().take(p).collect(),
                None => v.clone(),
            },
            ('e' | 'E' | 'f' | 'g' | 'G' | 'a' | 'A', Value::Int(v)) => {
                let x = *v as f64;
                let p = prec.unwrap_or(6);
                match conv {
                    'f' => format!("{x:.p$}"),
                    'e' => format!("{x:.p$e}"),
                    'E' => format!("{x:.p$E}"),
                    _ => format!("{x}"),
                }
            }
            _ => return Err("Type mismatch in the format".into()),
        };
        let pad = width.saturating_sub(body.chars().count());
        if left {
            out.push_str(&body);
            out.push_str(&" ".repeat(pad));
        } else {
            out.push_str(&" ".repeat(pad));
            out.push_str(&body);
        }
    }
    Ok(out)
}

/// Windows file specification with `*` and `?` against a directory.
fn glob(spec: &Path) -> Vec<PathBuf> {
    let dir = spec.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let pat = spec.file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.file_name().is_some_and(|f| crate::bgtheme::wild(&pat, &f.to_string_lossy().to_lowercase())))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

impl Ttl<'_> {
    fn regex(&self, pattern: &str) -> Res<onig::Regex> {
        onig::Regex::with_options(pattern, self.regex_opt, onig::Syntax::ruby()).map_err(|e| format!("Invalid regular expression: {e}"))
    }

    /// Store the groups of a match in `matchstr` / `groupmatchstrN`.
    pub(crate) fn set_groups(&mut self, text: &str, caps: &onig::Captures) {
        self.set_str("matchstr", caps.at(0).unwrap_or(""));
        for i in 1..=9 {
            self.set_str(&format!("groupmatchstr{i}"), caps.at(i).unwrap_or(""));
        }
        let _ = text;
    }

    pub(crate) fn string_cmd(&mut self, w: &str) -> Res<bool> {
        match w {
            "code2str" => {
                let t = self.get_target()?;
                let c = self.get_int()? as u32;
                let bytes: Vec<u8> = c.to_be_bytes().iter().copied().skip_while(|b| *b == 0).collect();
                self.store(&t, Value::Str(bytes_to_string(bytes)))?;
            }
            "str2code" => {
                let t = self.get_target()?;
                let st = self.get_str()?;
                let v = st.bytes().take(4).fold(0u32, |a, b| (a << 8) | b as u32);
                self.store(&t, n(v as i32))?;
            }
            "int2str" => {
                let t = self.get_target()?;
                let v = self.get_int()?;
                self.store(&t, Value::Str(v.to_string()))?;
            }
            "str2int" => {
                let t = self.get_target()?;
                let st = self.get_str()?;
                let st = st.trim();
                let v = match st.strip_prefix('$') {
                    Some(h) => u32::from_str_radix(h, 16).ok().map(|v| v as i32),
                    None => st.parse::<i32>().ok(),
                };
                match v {
                    Some(v) => {
                        self.store(&t, n(v))?;
                        self.set_result(1);
                    }
                    None => self.set_result(0),
                }
            }
            "sprintf" | "sprintf2" => {
                let t = if w == "sprintf2" { Some(self.get_target()?) } else { None };
                let fmt = self.get_str()?;
                let mut args = Vec::new();
                while !self.at_end() {
                    args.push(self.get_val()?);
                }
                match format(&fmt, &args) {
                    Ok(out) => {
                        match t {
                            Some(t) => self.store(&t, Value::Str(out))?,
                            None => self.set_str("inputstr", out),
                        }
                        self.set_result(0);
                    }
                    Err(_) => self.set_result(if args.is_empty() { 1 } else { 3 }),
                }
            }
            "strcompare" => {
                let (a, b) = (self.get_str()?, self.get_str()?);
                self.set_result(match a.as_bytes().cmp(b.as_bytes()) {
                    std::cmp::Ordering::Less => -1,
                    std::cmp::Ordering::Equal => 0,
                    std::cmp::Ordering::Greater => 1,
                });
            }
            "strconcat" => {
                let t = self.get_target()?;
                let add = self.get_str()?;
                let cur = self.target_str(&t)?;
                self.store(&t, Value::Str(cur + &add))?;
            }
            "strcopy" => {
                let st = self.get_str()?;
                let (pos, len) = (self.get_int()?, self.get_int()?);
                let out = if pos < 1 || len < 0 { String::new() } else { sub(&st, pos as usize - 1, len as usize) };
                self.store_str(out)?;
            }
            "strinsert" => {
                let t = self.get_target()?;
                let idx = self.get_int()?;
                let ins = self.get_str()?;
                let cur = self.target_str(&t)?;
                if idx < 1 || idx as usize > cur.len() + 1 {
                    return Err("Invalid parameter: index".into());
                }
                let i = idx as usize - 1;
                let out = sub(&cur, 0, i) + &ins + &sub(&cur, i, usize::MAX);
                self.store(&t, Value::Str(out))?;
            }
            "strremove" => {
                let t = self.get_target()?;
                let (idx, len) = (self.get_int()?, self.get_int()?);
                let cur = self.target_str(&t)?;
                if idx < 1 || len < 0 || idx as usize > cur.len() {
                    return Err("Invalid parameter: index".into());
                }
                let i = idx as usize - 1;
                let out = sub(&cur, 0, i) + &sub(&cur, i + len as usize, usize::MAX);
                self.store(&t, Value::Str(out))?;
            }
            "strjoin" => {
                let t = self.get_target()?;
                let sep = self.get_str()?;
                let count = self.opt_int()?.unwrap_or(9).clamp(1, 9);
                let parts: Vec<String> = (1..=count).map(|i| self.str_var(&format!("groupmatchstr{i}"))).collect();
                self.store(&t, Value::Str(parts.join(&sep)))?;
            }
            "strsplit" => {
                let st = self.get_str()?;
                let sep = self.get_str()?;
                let count = self.opt_int()?.unwrap_or(9).clamp(1, 9) as usize;
                let parts: Vec<&str> = if sep.is_empty() { vec![st.as_str()] } else { st.splitn(count, sep.as_str()).collect() };
                for i in 1..=9 {
                    self.set_str(&format!("groupmatchstr{i}"), parts.get(i - 1).copied().unwrap_or(""));
                }
                self.set_result(parts.len() as i32);
            }
            "strlen" => {
                let st = self.get_str()?;
                self.set_result(st.len() as i32);
            }
            "strscan" => {
                let (st, what) = (self.get_str()?, self.get_str()?);
                self.set_result(if what.is_empty() { 0 } else { st.find(&what).map_or(0, |i| i as i32 + 1) });
            }
            "strmatch" => {
                let (st, pat) = (self.get_str()?, self.get_str()?);
                let re = self.regex(&pat)?;
                match re.captures(&st) {
                    Some(c) => {
                        self.set_groups(&st, &c);
                        self.set_result(c.pos(0).map_or(0, |p| p.0 as i32 + 1));
                    }
                    None => self.set_result(0),
                }
            }
            "strreplace" => {
                let t = self.get_target()?;
                let idx = self.get_int()?;
                let (pat, new) = (self.get_str()?, self.get_str()?);
                let cur = self.target_str(&t)?;
                if idx < 1 || idx as usize > cur.len().max(1) {
                    return Err("Invalid parameter: index".into());
                }
                let from = idx as usize - 1;
                let re = self.regex(&pat)?;
                let region = re.captures(&cur[from.min(cur.len())..]);
                match region {
                    Some(c) => {
                        let (a, b) = c.pos(0).unwrap();
                        // \1 .. \9 refer to the groups
                        let mut rep = String::new();
                        let mut it = new.chars().peekable();
                        while let Some(ch) = it.next() {
                            match (ch, it.peek().and_then(|d| d.to_digit(10))) {
                                ('\\', Some(d)) => {
                                    it.next();
                                    rep.push_str(c.at(d as usize).unwrap_or(""));
                                }
                                _ => rep.push(ch),
                            }
                        }
                        let out = format!("{}{}{}", &cur[..from + a], rep, &cur[from + b..]);
                        self.set_groups(&cur, &c);
                        self.store(&t, Value::Str(out))?;
                        self.set_result(1);
                    }
                    None => self.set_result(0),
                }
            }
            "strspecial" => {
                let t = self.get_target()?;
                let src = match self.opt_str()? {
                    Some(v) => v,
                    None => self.target_str(&t)?,
                };
                self.store(&t, Value::Str(special(&src)))?;
            }
            "strtrim" => {
                let t = self.get_target()?;
                let chars = special(&self.get_str()?);
                let cur = self.target_str(&t)?;
                let out = cur.trim_matches(|c| chars.contains(c)).to_owned();
                self.store(&t, Value::Str(out))?;
            }
            "tolower" | "toupper" => {
                let t = self.get_target()?;
                let st = self.get_str()?;
                let out = if w == "tolower" { st.to_ascii_lowercase() } else { st.to_ascii_uppercase() };
                self.store(&t, Value::Str(out))?;
            }
            "expandenv" => {
                let t = self.get_target()?;
                let src = match self.opt_str()? {
                    Some(v) => v,
                    None => self.target_str(&t)?,
                };
                let out = expand_env(&src);
                self.store(&t, Value::Str(out))?;
            }
            "regexoption" => {
                use onig::RegexOptions as O;
                while let Some(o) = self.ident() {
                    match o.as_str() {
                        "regex_ignorecase" | "ignorecase" => self.regex_opt |= O::REGEX_OPTION_IGNORECASE,
                        "regex_multiline" | "multiline" => self.regex_opt |= O::REGEX_OPTION_MULTILINE,
                        "regex_extend" | "extend" => self.regex_opt |= O::REGEX_OPTION_EXTEND,
                        "regex_none" | "none" => self.regex_opt = O::REGEX_OPTION_NONE,
                        // encodings and syntaxes: everything is UTF-8 / Ruby
                        _ => {}
                    }
                }
            }
            "basename" | "dirname" => {
                let t = self.get_target()?;
                let p = self.get_str()?.replace('\\', "/");
                let p = p.trim_end_matches('/');
                let out = match (w, p.rsplit_once('/')) {
                    ("basename", Some((_, b))) => b.to_owned(),
                    ("basename", None) => p.to_owned(),
                    (_, Some((d, _))) => if d.is_empty() { "/".to_owned() } else { d.to_owned() },
                    (_, None) => ".".to_owned(),
                };
                self.store(&t, Value::Str(out))?;
            }
            "makepath" => {
                let t = self.get_target()?;
                let (dir, name) = (self.get_str()?, self.get_str()?);
                let out = Path::new(&dir.replace('\\', "/")).join(name).to_string_lossy().into_owned();
                self.store(&t, Value::Str(out))?;
            }
            "strdim" | "intdim" => {
                let name = self.ident().ok_or("Syntax error")?;
                let size = self.get_int()?;
                if !(1..=65536).contains(&size) {
                    return Err("Invalid parameter: array size".into());
                }
                let v = if w == "strdim" { Var::StrArr(vec![String::new(); size as usize]) } else { Var::IntArr(vec![0; size as usize]) };
                self.vars.insert(name, v);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn target_str(&self, t: &(String, Option<usize>)) -> Res<String> {
        match (self.vars.get(&t.0), t.1) {
            (Some(Var::Str(v)), None) => Ok(v.clone()),
            (Some(Var::StrArr(a)), Some(i)) => a.get(i).cloned().ok_or_else(|| "Index out of range".into()),
            (None, _) => Err(format!("Undefined variable: {}", t.0)),
            _ => Err("Type mismatch".into()),
        }
    }

    fn fh(&mut self) -> Res<Option<&mut OpenFile>> {
        let h = self.get_int()?;
        Ok(self.fhandles.get_mut(h.max(0) as usize).filter(|_| h >= 0).and_then(|f| f.as_mut()))
    }

    fn new_handle(&mut self, f: std::fs::File, path: PathBuf) -> i32 {
        let of = Some(OpenFile { f, mark: 0, path });
        match self.fhandles.iter().position(|x| x.is_none()) {
            Some(i) => {
                self.fhandles[i] = of;
                i as i32
            }
            None => {
                self.fhandles.push(of);
                self.fhandles.len() as i32 - 1
            }
        }
    }

    pub(crate) fn file_cmd(&mut self, w: &str) -> Res<bool> {
        match w {
            "fileopen" | "filecreate" => {
                let t = self.get_target()?;
                let name = self.get_str()?;
                let path = self.path(&name);
                let (append, readonly) = if w == "fileopen" {
                    (self.get_int()? != 0, self.opt_int()?.unwrap_or(0) != 0)
                } else {
                    (false, false)
                };
                let mut o = std::fs::OpenOptions::new();
                if w == "filecreate" {
                    o.read(true).write(true).create(true).truncate(true);
                } else if readonly {
                    o.read(true);
                } else {
                    o.read(true).write(true).create(true);
                }
                match o.open(&path) {
                    Ok(mut f) => {
                        if append {
                            let _ = f.seek(SeekFrom::End(0));
                        }
                        let h = self.new_handle(f, path);
                        self.store(&t, n(h))?;
                        self.set_result(0);
                    }
                    Err(_) => {
                        self.store(&t, n(-1))?;
                        self.set_result(-1);
                    }
                }
            }
            "fileclose" => {
                let h = self.get_int()?;
                if let Some(slot) = self.fhandles.get_mut(h.max(0) as usize) {
                    *slot = None;
                }
            }
            "fileread" => {
                let h = self.get_int()?;
                let count = self.get_int()?.clamp(0, super::MAX_STR as i32) as usize;
                let t = self.get_target()?;
                let mut buf = vec![0u8; count];
                let got = match self.fhandles.get_mut(h.max(0) as usize).and_then(|f| f.as_mut()) {
                    Some(f) => f.f.read(&mut buf).unwrap_or(0),
                    None => return Err("Invalid file handle".into()),
                };
                buf.truncate(got);
                self.store(&t, Value::Str(bytes_to_string(buf)))?;
                self.set_result((got < count) as i32);
            }
            "filereadln" => {
                let h = self.get_int()?;
                let t = self.get_target()?;
                let Some(f) = self.fhandles.get_mut(h.max(0) as usize).and_then(|f| f.as_mut()) else {
                    return Err("Invalid file handle".into());
                };
                let mut line = Vec::new();
                let mut any = false;
                let mut b = [0u8; 1];
                loop {
                    match f.f.read(&mut b) {
                        Ok(1) => {
                            any = true;
                            match b[0] {
                                b'\n' => break,
                                b'\r' => {
                                    // swallow the LF of a CR LF pair
                                    if f.f.read(&mut b).unwrap_or(0) == 1 && b[0] != b'\n' {
                                        let _ = f.f.seek(SeekFrom::Current(-1));
                                    }
                                    break;
                                }
                                c => line.push(c),
                            }
                        }
                        _ => break,
                    }
                }
                if any {
                    self.store(&t, Value::Str(bytes_to_string(line)))?;
                    self.set_result(0);
                } else {
                    self.store(&t, Value::Str(String::new()))?;
                    self.set_result(1);
                }
            }
            "filewrite" | "filewriteln" => {
                let h = self.get_int()?;
                let v = self.get_val()?;
                let mut data = match v {
                    Value::Str(st) => string_bytes(&st),
                    Value::Int(i) => vec![i as u8],
                };
                if w == "filewriteln" {
                    data.push(b'\n');
                }
                let ok = match self.fhandles.get_mut(h.max(0) as usize).and_then(|f| f.as_mut()) {
                    Some(f) => f.f.write_all(&data).is_ok(),
                    None => false,
                };
                self.set_result(if ok { 0 } else { -1 });
            }
            "fileseek" => {
                let h = self.get_int()?;
                let (off, origin) = (self.get_int()? as i64, self.get_int()?);
                let pos = match origin {
                    0 => SeekFrom::Start(off.max(0) as u64),
                    1 => SeekFrom::Current(off),
                    2 => SeekFrom::End(off),
                    _ => return Err("Invalid parameter: origin".into()),
                };
                let ok = self.fhandles.get_mut(h.max(0) as usize).and_then(|f| f.as_mut()).is_some_and(|f| f.f.seek(pos).is_ok());
                self.set_result(if ok { 1 } else { 0 });
            }
            "filemarkptr" => {
                if let Some(f) = self.fh()? {
                    f.mark = f.f.stream_position().unwrap_or(0);
                }
            }
            "fileseekback" => {
                if let Some(f) = self.fh()? {
                    let m = f.mark;
                    let _ = f.f.seek(SeekFrom::Start(m));
                }
            }
            "filestrseek" | "filestrseek2" => {
                let h = self.get_int()?;
                let what = string_bytes(&self.get_str()?);
                let Some(f) = self.fhandles.get_mut(h.max(0) as usize).and_then(|f| f.as_mut()) else {
                    return Err("Invalid file handle".into());
                };
                let pos = f.f.stream_position().unwrap_or(0);
                let mut all = Vec::new();
                let _ = f.f.seek(SeekFrom::Start(0));
                let _ = f.f.read_to_end(&mut all);
                let found = if what.is_empty() {
                    None
                } else if w == "filestrseek" {
                    all[(pos as usize).min(all.len())..].windows(what.len()).position(|x| x == what).map(|i| pos as usize + i + what.len())
                } else {
                    all[..(pos as usize).min(all.len())].windows(what.len()).rposition(|x| x == what)
                };
                let _ = f.f.seek(SeekFrom::Start(found.map_or(pos, |p| p as u64)));
                self.set_result(found.is_some() as i32);
            }
            "filelock" => {
                let h = self.get_int()?;
                let timeout = self.opt_int()?.unwrap_or(0).max(0) as u64;
                let Some(f) = self.fhandles.get(h.max(0) as usize).and_then(|f| f.as_ref()) else {
                    return Err("Invalid file handle".into());
                };
                use std::os::fd::AsRawFd;
                let fd = f.f.as_raw_fd();
                let end = std::time::Instant::now() + std::time::Duration::from_secs(timeout);
                let mut ok;
                loop {
                    ok = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } == 0;
                    if ok || std::time::Instant::now() >= end {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                self.set_result(if ok { 0 } else { 1 });
            }
            "fileunlock" => {
                use std::os::fd::AsRawFd;
                let r = match self.fh()? {
                    Some(f) => unsafe { libc::flock(f.f.as_raw_fd(), libc::LOCK_UN) },
                    None => -1,
                };
                self.set_result(if r == 0 { 0 } else { 1 });
            }
            "fileconcat" => {
                let (a, b) = (self.get_str()?, self.get_str()?);
                let (a, b) = (self.path(&a), self.path(&b));
                let r = std::fs::read(&b).and_then(|d| std::fs::OpenOptions::new().append(true).create(true).open(&a)?.write_all(&d));
                self.set_result(if a == b { 2 } else if r.is_ok() { 0 } else { 3 });
            }
            "filecopy" => {
                let (a, b) = (self.get_str()?, self.get_str()?);
                let (a, b) = (self.path(&a), self.path(&b));
                self.set_result(if a == b { -1 } else if std::fs::copy(&a, &b).is_ok() { 0 } else { -1 });
            }
            "filedelete" => {
                let p = self.get_str()?;
                let p = self.path(&p);
                self.set_result(if std::fs::remove_file(p).is_ok() { 0 } else { -1 });
            }
            "filerename" => {
                let (a, b) = (self.get_str()?, self.get_str()?);
                let (a, b) = (self.path(&a), self.path(&b));
                self.set_result(if a != b && std::fs::rename(a, b).is_ok() { 0 } else { -1 });
            }
            "filesearch" | "foldersearch" => {
                let p = self.get_str()?;
                let p = self.path(&p);
                self.set_result(if w == "filesearch" { p.exists() } else { p.is_dir() } as i32);
            }
            "filestat" => {
                let p = self.get_str()?;
                let p = self.path(&p);
                match std::fs::metadata(&p) {
                    Ok(m) => {
                        self.store_int(m.len().min(i32::MAX as u64) as i32)?;
                        if !self.at_end() {
                            let when = m.modified().unwrap_or(std::time::UNIX_EPOCH);
                            self.store_str(crate::util::strftime_at("%Y-%m-%d %H:%M:%S", when, false))?;
                        }
                        if !self.at_end() {
                            self.store_str("")?;
                        }
                        self.set_result(0);
                    }
                    Err(_) => {
                        while !self.at_end() {
                            self.get_target()?;
                        }
                        self.set_result(-1);
                    }
                }
            }
            "filetruncate" => {
                let p = self.get_str()?;
                let size = self.get_int()?.max(0) as u64;
                let p = self.path(&p);
                let r = std::fs::OpenOptions::new().write(true).create(true).open(p).and_then(|f| f.set_len(size));
                self.set_result(if r.is_ok() { 0 } else { -1 });
            }
            "findfirst" => {
                let t = self.get_target()?;
                let spec = self.get_str()?;
                let list = glob(&self.path(&spec));
                let h = match self.find.iter().position(|x| x.is_none()) {
                    Some(i) => i,
                    None => {
                        self.find.push(None);
                        self.find.len() - 1
                    }
                };
                let first = list.first().and_then(|p| p.file_name()).map(|f| f.to_string_lossy().into_owned());
                match first {
                    Some(name) => {
                        self.find[h] = Some((list, 1));
                        self.store(&t, n(h as i32))?;
                        self.store_str(name)?;
                        self.set_result(1);
                    }
                    None => {
                        self.store(&t, n(-1))?;
                        self.store_str("")?;
                        self.set_result(0);
                    }
                }
            }
            "findnext" => {
                let h = self.get_int()?;
                let next = self.find.get_mut(h.max(0) as usize).and_then(|f| f.as_mut()).and_then(|(list, i)| {
                    let p = list.get(*i)?.file_name()?.to_string_lossy().into_owned();
                    *i += 1;
                    Some(p)
                });
                self.set_result(next.is_some() as i32);
                self.store_str(next.unwrap_or_default())?;
            }
            "findclose" => {
                let h = self.get_int()?;
                if let Some(f) = self.find.get_mut(h.max(0) as usize) {
                    *f = None;
                }
            }
            "foldercreate" => {
                let p = self.get_str()?;
                let p = self.path(&p);
                self.set_result(if std::fs::create_dir(p).is_ok() { 0 } else { -1 });
            }
            "folderdelete" => {
                let p = self.get_str()?;
                let p = self.path(&p);
                self.set_result(if std::fs::remove_dir(p).is_ok() { 0 } else { -1 });
            }
            "getfileattr" => {
                let p = self.get_str()?;
                let p = self.path(&p);
                self.set_result(match std::fs::metadata(&p) {
                    Ok(m) => {
                        // FILE_ATTRIBUTE_READONLY 1, HIDDEN 2, DIRECTORY 16, ARCHIVE 32
                        let mut a = if m.is_dir() { 16 } else { 32 };
                        if m.permissions().readonly() {
                            a |= 1;
                        }
                        if p.file_name().is_some_and(|f| f.to_string_lossy().starts_with('.')) {
                            a |= 2;
                        }
                        a
                    }
                    Err(_) => -1,
                });
            }
            "setfileattr" => {
                let p = self.get_str()?;
                let attr = self.get_int()?;
                let p = self.path(&p);
                let r = std::fs::metadata(&p).and_then(|m| {
                    let mut perm = m.permissions();
                    perm.set_readonly(attr & 1 != 0);
                    std::fs::set_permissions(&p, perm)
                });
                self.set_result(r.is_ok() as i32);
            }
            "getdir" => {
                let d = self.dir().to_string_lossy().into_owned();
                self.store_str(d)?;
            }
            "setdir" => {
                let p = self.get_str()?;
                let p = self.path(&p);
                let _ = std::env::set_current_dir(p);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn data_or_file(&mut self, file: bool) -> Res<Option<Vec<u8>>> {
        let st = self.get_str()?;
        if file {
            Ok(std::fs::read(self.path(&st)).ok())
        } else {
            Ok(Some(string_bytes(&st)))
        }
    }

    fn rand(&mut self) -> u64 {
        // xorshift64*
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub(crate) fn misc_cmd(&mut self, w: &str) -> Res<bool> {
        match w {
            "ifdefined" => {
                let name = self.ident().ok_or("Syntax error")?;
                let r = match self.vars.get(&name) {
                    Some(Var::Int(_)) => 1,
                    Some(Var::Str(_)) => 3,
                    Some(Var::IntArr(_)) => 5,
                    Some(Var::StrArr(_)) => 6,
                    None if self.files[self.file].labels.contains_key(&name) => 4,
                    None => 0,
                };
                self.set_result(r);
            }
            "random" => {
                let t = self.get_target()?;
                let max = self.get_int()?.max(0) as u64;
                let v = (self.rand() >> 11) % (max + 1);
                self.store(&t, n(v as i32))?;
            }
            "rotateleft" | "rotateright" => {
                let t = self.get_target()?;
                let (v, c) = (self.get_int()? as u32, self.get_int()?);
                let c = c.rem_euclid(32) as u32;
                let r = if w == "rotateleft" { v.rotate_left(c) } else { v.rotate_right(c) };
                self.store(&t, n(r as i32))?;
            }
            "checksum8" | "checksum16" | "checksum32" | "crc16" | "crc32" | "checksum8file" | "checksum16file"
            | "checksum32file" | "crc16file" | "crc32file" => {
                let t = self.get_target()?;
                let file = w.ends_with("file");
                match self.data_or_file(file)? {
                    Some(d) => {
                        let sum = d.iter().fold(0u32, |a, b| a.wrapping_add(*b as u32));
                        let v = match w.trim_end_matches("file") {
                            "checksum8" => sum & 0xff,
                            "checksum16" => sum & 0xffff,
                            "checksum32" => sum,
                            "crc16" => crc16(&d) as u32,
                            _ => crate::xfer::crc32(&d),
                        };
                        self.store(&t, n(v as i32))?;
                        self.set_result(0);
                    }
                    None => self.set_result(-1),
                }
            }
            "getdate" | "gettime" => {
                let t = self.get_target()?;
                let fmt = self.opt_str()?.unwrap_or_else(|| if w == "getdate" { "%Y-%m-%d".into() } else { "%H:%M:%S".into() });
                let tz = self.opt_str()?;
                let out = match tz {
                    Some(tz) => {
                        // a POSIX TZ string selects the zone for this call
                        let old = std::env::var("TZ").ok();
                        std::env::set_var("TZ", &tz);
                        unsafe { tzset() };
                        let v = crate::util::strftime(&fmt, false);
                        match old {
                            Some(o) => std::env::set_var("TZ", o),
                            None => std::env::remove_var("TZ"),
                        }
                        unsafe { tzset() };
                        v
                    }
                    None => crate::util::strftime(&fmt, false),
                };
                self.store(&t, Value::Str(out))?;
            }
            "setdate" | "settime" => {
                // setting the system clock needs privileges we do not have
                self.get_str()?;
                self.set_result(-1);
            }
            "getenv" => {
                let name = self.get_str()?;
                let v = crate::settings::env_compat(&name).unwrap_or_default();
                self.store_str(v)?;
            }
            "setenv" => {
                let (k, v) = (self.get_str()?, self.get_str()?);
                std::env::set_var(k, v);
            }
            "getspecialfolder" => {
                let t = self.get_target()?;
                let kind = lower(&self.get_str()?);
                let home = crate::settings::home_dir();
                let xdg = |var: &str, def: &str| std::env::var(var).map(PathBuf::from).unwrap_or_else(|_| home.join(def));
                let p = match kind.as_str() {
                    "desktop" | "commondesktop" => Some(home.join("Desktop")),
                    "mydocuments" | "commondocuments" => Some(home.join("Documents")),
                    "mypictures" => Some(home.join("Pictures")),
                    "mymusic" => Some(home.join("Music")),
                    "myvideo" => Some(home.join("Videos")),
                    "downloads" => Some(home.join("Downloads")),
                    "appdata" | "commonappdata" => Some(xdg("XDG_CONFIG_HOME", ".config")),
                    "localappdata" => Some(xdg("XDG_DATA_HOME", ".local/share")),
                    "profile" => Some(home.clone()),
                    "temp" => Some(std::env::temp_dir()),
                    "programs" | "startmenu" | "commonprograms" | "commonstartmenu" => Some(xdg("XDG_DATA_HOME", ".local/share").join("applications")),
                    "startup" | "commonstartup" => Some(xdg("XDG_CONFIG_HOME", ".config").join("autostart")),
                    "fonts" => Some(xdg("XDG_DATA_HOME", ".local/share").join("fonts")),
                    "programfiles" | "programfilescommon" | "programfilesx86" | "programfilescommonx86" => Some(PathBuf::from("/usr")),
                    "windows" | "system" | "systemx86" => Some(PathBuf::from("/")),
                    "favorites" | "sendto" | "recent" | "history" | "cookies" | "internetcache" | "nethood" | "printhood" | "templates" => {
                        Some(home.clone())
                    }
                    _ => None,
                };
                match p {
                    Some(p) => {
                        self.store(&t, Value::Str(p.to_string_lossy().into_owned()))?;
                        self.set_result(0);
                    }
                    None => self.set_result(1),
                }
            }
            "getver" => {
                let t = self.get_target()?;
                let cmp = self.opt_str()?;
                let ver = env!("CARGO_PKG_VERSION");
                self.store(&t, Value::Str(ver.to_owned()))?;
                if let Some(c) = cmp {
                    let parse = |v: &str| -> Vec<u32> { v.split('.').map(|x| x.trim().parse().unwrap_or(0)).collect() };
                    self.set_result(match parse(ver).cmp(&parse(&c)) {
                        std::cmp::Ordering::Less => -1,
                        std::cmp::Ordering::Equal => 0,
                        std::cmp::Ordering::Greater => 1,
                    });
                }
            }
            "uptime" => {
                let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
                unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
                let ms = ts.tv_sec as u64 * 1000 + ts.tv_nsec as u64 / 1_000_000;
                self.store_int(ms as u32 as i32)?;
            }
            "exec" => {
                let cmdline = self.get_str()?;
                let _show = self.opt_str()?;
                let wait = self.opt_int()?.unwrap_or(0) != 0;
                let dir = self.opt_str()?;
                let mut c = std::process::Command::new("/bin/sh");
                c.arg("-c").arg(&cmdline).stdin(std::process::Stdio::null());
                if let Some(d) = dir.filter(|d| !d.is_empty()) {
                    c.current_dir(self.path(&d));
                }
                match c.spawn() {
                    Ok(mut child) => {
                        if wait {
                            let code = child.wait().ok().and_then(|st| st.code()).unwrap_or(-1);
                            self.set_result(code);
                        } else {
                            // reap it when it is done
                            std::thread::spawn(move || {
                                let _ = child.wait();
                            });
                            self.set_result(0);
                        }
                    }
                    Err(_) => self.set_result(-1),
                }
            }
            "setexitcode" => self.exit_code = self.get_int()?,
            "pause" | "mpause" => {
                let v = self.get_int()?.max(0) as u64;
                let ms = if w == "pause" { v * 1000 } else { v };
                if self.link.call(super::Req::Sleep { ms }) == super::Reply::Stop {
                    return Err(super::STOPPED.into());
                }
            }
            "getipv4addr" | "getipv6addr" => {
                let name = self.ident().ok_or("Syntax error")?;
                let count = self.get_target()?;
                let want6 = w == "getipv6addr";
                let addrs = local_addrs(want6);
                let n_stored = match self.vars.get_mut(&name) {
                    Some(Var::StrArr(a)) => {
                        let k = addrs.len().min(a.len());
                        a[..k].clone_from_slice(&addrs[..k]);
                        k
                    }
                    _ => return Err("Type mismatch: string array expected".into()),
                };
                self.store(&count, n(n_stored as i32))?;
                self.set_result((n_stored == addrs.len()) as i32);
            }
            "getpassword" | "getpassword2" => {
                let (file, name) = (self.get_str()?, self.get_str()?);
                let t = self.get_target()?;
                let path = self.path(&file);
                let key = if w == "getpassword2" { Some(self.get_str()?) } else { None };
                let found = match &key {
                    Some(k) => super::pw::get2(&path, &name, k),
                    None => super::pw::get(&path, &name),
                };
                let pass = match found {
                    Some(p) => p,
                    None => {
                        // ask and remember, as ttpmacro does
                        let p = self.host_str("passwordbox", vec![s(&format!("Enter password for {name}")), s("Password")])?;
                        if !p.is_empty() {
                            let ok = match &key {
                                Some(k) => super::pw::set2(&path, &name, &p, k),
                                None => super::pw::set(&path, &name, &p),
                            };
                            if !ok {
                                self.set_result(0);
                            }
                        }
                        p
                    }
                };
                self.set_result(!pass.is_empty() as i32);
                self.store(&t, Value::Str(pass))?;
            }
            "setpassword" | "setpassword2" => {
                let (file, name, pass) = (self.get_str()?, self.get_str()?, self.get_str()?);
                let path = self.path(&file);
                let ok = if w == "setpassword2" {
                    let k = self.get_str()?;
                    super::pw::set2(&path, &name, &pass, &k)
                } else {
                    super::pw::set(&path, &name, &pass)
                };
                self.set_result(ok as i32);
            }
            "delpassword" | "delpassword2" => {
                let (file, name) = (self.get_str()?, self.get_str()?);
                let path = self.path(&file);
                let ok = if w == "delpassword2" { super::pw::del2(&path, &name) } else { super::pw::del(&path, &name) };
                self.set_result(ok as i32);
            }
            "ispassword" | "ispassword2" => {
                let (file, name) = (self.get_str()?, self.get_str()?);
                let path = self.path(&file);
                let ok = if w == "ispassword2" { super::pw::is2(&path, &name) } else { super::pw::get(&path, &name).is_some() };
                self.set_result(ok as i32);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

extern "C" {
    fn tzset();
}

/// `%NAME%` (Windows) and `$NAME` / `${NAME}` references.
pub fn expand_env(src: &str) -> String {
    let mut out = String::new();
    let mut rest = src;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        match rest[i + 1..].find('%') {
            Some(j) => {
                let name = &rest[i + 1..i + 1 + j];
                match crate::settings::env_compat(name) {
                    Some(v) if !name.is_empty() => out.push_str(&v),
                    _ => out.push_str(&rest[i..i + j + 2]),
                }
                rest = &rest[i + j + 2..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Addresses of the local interfaces.
fn local_addrs(v6: bool) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(list) = nix::ifaddrs::getifaddrs() {
        for ifa in list {
            let Some(addr) = ifa.address else { continue };
            if let Some(a) = addr.as_sockaddr_in() {
                if !v6 && !a.ip().is_loopback() {
                    out.push(a.ip().to_string());
                }
            } else if let Some(a) = addr.as_sockaddr_in6() {
                if v6 && !a.ip().is_loopback() {
                    out.push(a.ip().to_string());
                }
            }
        }
    }
    out.dedup();
    out
}
