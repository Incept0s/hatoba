//! TTL commands that talk to the terminal: connection, send/wait, logging,
//! file transfers, dialogs.  Everything goes through [`super::Link`].

use super::{n, s, Reply, Req, Res, Ttl, Value, Var, STOPPED};
use std::time::{Duration, Instant};

/// Received text kept for the wait commands.
const KEEP: usize = 256 * 1024;

impl Ttl<'_> {
    fn deadline(&self) -> Option<Instant> {
        let ms = self.int_var("timeout").max(0) as u64 * 1000 + self.int_var("mtimeout").max(0) as u64;
        (ms > 0).then(|| Instant::now() + Duration::from_millis(ms))
    }

    /// Fetch more received text; `false` when the time is up.
    fn fill(&mut self, deadline: Option<Instant>) -> Res<bool> {
        let ms = match deadline {
            Some(d) => {
                let left = d.saturating_duration_since(Instant::now()).as_millis() as u64;
                if left == 0 {
                    // one last look without waiting
                    0
                } else {
                    left.min(200)
                }
            }
            None => 200,
        };
        match self.link.call(Req::Recv { ms }) {
            Reply::Stop => Err(STOPPED.into()),
            Reply::Str(t) => {
                let got = !t.is_empty();
                self.recv_buf.push_str(&t);
                if self.recv_buf.len() > KEEP {
                    let mut cut = self.recv_buf.len() - KEEP / 2;
                    while !self.recv_buf.is_char_boundary(cut) {
                        cut += 1;
                    }
                    self.recv_buf.drain(..cut);
                }
                Ok(got || ms > 0 || deadline.is_none())
            }
            _ => Ok(ms > 0),
        }
    }

    fn expired(deadline: Option<Instant>) -> bool {
        deadline.is_some_and(|d| Instant::now() >= d)
    }

    fn strings(&mut self, max: usize) -> Res<Vec<String>> {
        let mut v = Vec::new();
        while !self.at_end() && v.len() < max {
            // a string array passes all its elements
            let save = self.pos;
            if let Some(name) = self.ident() {
                if let (Some(Var::StrArr(a)), false) = (self.vars.get(&name), self.cur.get(self.pos) == Some(&'[')) {
                    v.extend(a.iter().filter(|x| !x.is_empty()).cloned());
                    continue;
                }
            }
            self.pos = save;
            v.push(self.get_str()?);
        }
        if v.is_empty() {
            return Err("Syntax error: parameter missing".into());
        }
        Ok(v)
    }

    /// Take the next complete line out of the receive buffer.
    fn take_line(&mut self) -> Option<String> {
        let i = self.recv_buf.find('\n')?;
        let line: String = self.recv_buf.drain(..=i).collect();
        Some(line.trim_end_matches(['\r', '\n']).to_owned())
    }

    fn wait(&mut self, w: &str) -> Res<()> {
        let deadline = self.deadline();
        match w {
            "wait" | "wait4all" => {
                let pats = self.strings(10)?;
                loop {
                    let hit = pats
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| !p.is_empty())
                        .filter_map(|(i, p)| self.recv_buf.find(p.as_str()).map(|at| (at, i, p.len())))
                        .min();
                    if let Some((at, i, len)) = hit {
                        self.recv_buf.drain(..at + len);
                        self.set_result(i as i32 + 1);
                        return Ok(());
                    }
                    if !self.fill(deadline)? && Self::expired(deadline) {
                        self.set_result(0);
                        return Ok(());
                    }
                }
            }
            "waitln" => {
                let pats = self.strings(10)?;
                loop {
                    while let Some(line) = self.take_line() {
                        if let Some(i) = pats.iter().position(|p| !p.is_empty() && line.contains(p.as_str())) {
                            self.set_str("inputstr", line);
                            self.set_result(i as i32 + 1);
                            return Ok(());
                        }
                    }
                    if !self.fill(deadline)? && Self::expired(deadline) {
                        self.set_result(0);
                        return Ok(());
                    }
                }
            }
            "recvln" => loop {
                if let Some(line) = self.take_line() {
                    self.set_str("inputstr", line);
                    self.set_result(1);
                    return Ok(());
                }
                if !self.fill(deadline)? && Self::expired(deadline) {
                    self.set_result(0);
                    return Ok(());
                }
            },
            "waitregex" => {
                let pats = self.strings(10)?;
                let mut res = Vec::new();
                for p in &pats {
                    res.push(
                        onig::Regex::with_options(p, self.regex_opt, onig::Syntax::ruby())
                            .map_err(|e| format!("Invalid regular expression: {e}"))?,
                    );
                }
                loop {
                    let buf = self.recv_buf.clone();
                    let hit = res
                        .iter()
                        .enumerate()
                        .filter_map(|(i, re)| re.captures(&buf).map(|c| (c.pos(0).unwrap(), i, c)))
                        .min_by_key(|(pos, i, _)| (pos.0, *i));
                    if let Some(((a, b), i, caps)) = hit {
                        self.set_groups(&buf, &caps);
                        let start = buf[..a].rfind('\n').map_or(0, |x| x + 1);
                        let end = buf[b..].find('\n').map_or(buf.len(), |x| b + x);
                        self.set_str("inputstr", buf[start..end].trim_end_matches('\r'));
                        self.recv_buf.drain(..b);
                        self.set_result(i as i32 + 1);
                        return Ok(());
                    }
                    if !self.fill(deadline)? && Self::expired(deadline) {
                        self.set_result(0);
                        return Ok(());
                    }
                }
            }
            "waitrecv" => {
                let sub = self.get_str()?;
                let (len, pos) = (self.get_int()?.max(0) as usize, self.get_int()?.max(1) as usize);
                loop {
                    let found = self
                        .recv_buf
                        .match_indices(sub.as_str())
                        .map(|(i, _)| i)
                        .find(|i| *i + 1 >= pos && !sub.is_empty());
                    if let Some(i) = found {
                        let start = i + 1 - pos;
                        if self.recv_buf.len() >= start + len {
                            let mut end = start + len;
                            while !self.recv_buf.is_char_boundary(end) {
                                end += 1;
                            }
                            let got = self.recv_buf[start..end].to_owned();
                            self.recv_buf.drain(..end);
                            self.set_str("inputstr", got);
                            self.set_result(1);
                            return Ok(());
                        }
                    }
                    if !self.fill(deadline)? && Self::expired(deadline) {
                        self.set_result(if found.is_some() { -1 } else { 0 });
                        return Ok(());
                    }
                }
            }
            "waitn" => {
                let count = self.get_int()?.max(0) as usize;
                loop {
                    if self.recv_buf.len() >= count {
                        let mut end = count;
                        while !self.recv_buf.is_char_boundary(end) {
                            end += 1;
                        }
                        let got: String = self.recv_buf.drain(..end).collect();
                        self.set_str("inputstr", got);
                        self.set_result(1);
                        return Ok(());
                    }
                    if !self.fill(deadline)? && Self::expired(deadline) {
                        self.set_result(0);
                        return Ok(());
                    }
                }
            }
            "waitevent" => {
                let mask = self.get_int()?;
                loop {
                    let ev = self.host_int("events", vec![n(mask)])?;
                    if ev & mask != 0 {
                        self.set_result(ev & mask);
                        return Ok(());
                    }
                    if Self::expired(deadline) {
                        self.set_result(1);
                        return Ok(());
                    }
                    self.sleep(50)?;
                }
            }
            _ => unreachable!(),
        }
    }

    fn sleep(&mut self, ms: u64) -> Res<()> {
        match self.link.call(Req::Sleep { ms }) {
            Reply::Stop => Err(STOPPED.into()),
            _ => Ok(()),
        }
    }

    /// Start something on the host and wait until `state` reports its end.
    fn until_done(&mut self, state: &'static str) -> Res<i32> {
        loop {
            let v = self.host_int(state, vec![])?;
            if v >= 0 {
                return Ok(v);
            }
            self.sleep(60)?;
        }
    }

    fn rest_values(&mut self) -> Res<Vec<Value>> {
        let mut v = Vec::new();
        while !self.at_end() {
            v.push(self.get_val()?);
        }
        Ok(v)
    }

    /// The data of `send`: strings as they are, integers as single bytes.
    fn send_data(&mut self) -> Res<String> {
        let mut out = Vec::new();
        for v in self.rest_values()? {
            match v {
                Value::Str(st) => out.extend(super::string_bytes(&st)),
                Value::Int(i) => out.push(i as u8),
            }
        }
        Ok(super::bytes_to_string(out))
    }

    pub(crate) fn comm_cmd(&mut self, w: &str) -> Res<bool> {
        match w {
            "wait" | "wait4all" | "waitln" | "recvln" | "waitregex" | "waitrecv" | "waitn" | "waitevent" => self.wait(w)?,
            "flushrecv" => {
                self.recv_buf.clear();
                self.host("flushrecv", vec![])?;
            }
            "connect" | "cygconnect" => {
                let param = if w == "connect" {
                    self.get_str()?
                } else {
                    format!("/SHELL {}", self.opt_str()?.unwrap_or_default())
                };
                self.recv_buf.clear();
                if self.host_int("connect", vec![s(&param)])? == 0 {
                    // already connected or the host refused
                    let st = self.host_int("testlink", vec![])?;
                    self.set_result(st);
                } else {
                    let r = self.until_done("connstate")?;
                    self.set_result(r);
                }
                self.linked_hint = true;
            }
            "disconnect" => {
                let confirm = self.opt_int()?.unwrap_or(1);
                self.host("disconnect", vec![n(confirm)])?;
            }
            "closett" => {
                self.host("closett", vec![])?;
            }
            "testlink" => {
                let r = self.host_int("testlink", vec![])?;
                self.set_result(r);
            }
            "unlink" => {
                self.host("unlink", vec![])?;
            }
            "send" | "sendln" | "sendtext" | "sendbinary" => {
                let mut data = self.send_data()?;
                if w == "sendln" {
                    data.push('\n');
                }
                self.host("send", vec![s(&data), n((w == "sendbinary") as i32)])?;
            }
            "sendbroadcast" | "sendlnbroadcast" | "sendmulticast" | "sendlnmulticast" => {
                let name = if w.contains("multicast") { self.get_str()? } else { String::new() };
                let mut data = self.send_data()?;
                if w.starts_with("sendln") {
                    data.push('\n');
                }
                self.host("broadcast", vec![s(&data), s(&name)])?;
            }
            "setmulticastname" => {
                let name = self.get_str()?;
                self.host("multicastname", vec![s(&name)])?;
            }
            "sendbreak" => {
                self.host("sendbreak", vec![])?;
            }
            "sendkcode" => {
                let (code, count) = (self.get_int()?, self.get_int()?);
                self.host("sendkcode", vec![n(code), n(count)])?;
            }
            "sendfile" => {
                let file = self.get_str()?;
                let bin = self.get_int()?;
                let path = self.path(&file).to_string_lossy().into_owned();
                if self.host_int("sendfile", vec![s(&path), n(bin)])? != 0 {
                    let r = self.until_done("xferstate")?;
                    self.set_result(r);
                } else {
                    self.set_result(0);
                }
            }
            "xmodemsend" | "xmodemrecv" | "ymodemsend" | "ymodemrecv" | "zmodemsend" | "zmodemrecv" | "kmtsend" | "kmtrecv"
            | "kmtget" | "kmtfinish" | "bplussend" | "bplusrecv" | "quickvansend" | "quickvanrecv" | "recvfile" => {
                let mut args = vec![s(w)];
                let mut first = true;
                while !self.at_end() {
                    let v = self.get_val()?;
                    args.push(match (v, first) {
                        (Value::Str(f), true) => s(&self.path(&f).to_string_lossy()),
                        (v, _) => v,
                    });
                    first = false;
                }
                if self.host_int("xfer", args)? != 0 {
                    let r = self.until_done("xferstate")?;
                    self.set_result(r);
                } else {
                    self.set_result(0);
                }
            }
            "scpsend" | "scprecv" => {
                let a = self.get_str()?;
                let b = self.opt_str()?.unwrap_or_default();
                let (a, b) = if w == "scpsend" {
                    (self.path(&a).to_string_lossy().into_owned(), b)
                } else {
                    (a, if b.is_empty() { b } else { self.path(&b).to_string_lossy().into_owned() })
                };
                if self.host_int(if w == "scpsend" { "scpsend" } else { "scprecv" }, vec![s(&a), s(&b)])? != 0 {
                    let r = self.until_done("scpstate")?;
                    self.set_result(r);
                } else {
                    self.set_result(0);
                }
            }
            "logopen" => {
                let file = self.get_str()?;
                let mut args = vec![s(&self.path(&file).to_string_lossy())];
                args.extend(self.rest_values()?);
                let r = self.host_int("logopen", args)?;
                self.set_result(r);
            }
            "logclose" | "logpause" | "logstart" => {
                self.host(match w {
                    "logclose" => "logclose",
                    "logpause" => "logpause",
                    _ => "logstart",
                }, vec![])?;
            }
            "logwrite" => {
                let st = self.get_str()?;
                self.host("logwrite", vec![s(&st)])?;
            }
            "loginfo" => {
                let t = self.get_target()?;
                match self.host("loginfo", vec![])? {
                    Reply::List(v) if v.len() == 2 => {
                        self.store(&t, v[0].clone())?;
                        if let Value::Int(f) = v[1] {
                            self.set_result(f);
                        }
                    }
                    _ => {
                        self.store(&t, s(""))?;
                        self.set_result(-1);
                    }
                }
            }
            "logrotate" => {
                let mut args = Vec::new();
                while let Some(word) = self.ident() {
                    args.push(s(&word));
                    while !self.at_end() && self.cur.get(self.pos).is_some_and(|c| c.is_ascii_digit() || *c == ' ') {
                        if self.peek().is_some_and(|c| c.is_ascii_digit()) {
                            args.push(n(self.get_int()?));
                        } else {
                            break;
                        }
                    }
                }
                self.host("logrotate", args)?;
            }
            "logautoclosemode" => {
                let v = self.get_int()?;
                self.host("logautoclose", vec![n(v)])?;
            }
            "gettitle" | "getttdir" | "gethostname" => {
                let t = self.get_target()?;
                let v = self.host_str(match w {
                    "gettitle" => "gettitle",
                    "getttdir" => "getttdir",
                    _ => "gethostname",
                }, vec![])?;
                self.store(&t, Value::Str(v))?;
            }
            "settitle" | "changedir" | "restoresetup" | "loadkeymap" | "var2clipb" => {
                let v = self.get_str()?;
                let v = if matches!(w, "restoresetup" | "loadkeymap") { self.path(&v).to_string_lossy().into_owned() } else { v };
                let name = match w {
                    "settitle" => "settitle",
                    "changedir" => "changedir",
                    "restoresetup" => "restoresetup",
                    "loadkeymap" => "loadkeymap",
                    _ => "var2clipb",
                };
                let r = self.host_int(name, vec![s(&v)])?;
                if w == "var2clipb" {
                    self.set_result(r);
                }
            }
            "clipb2var" => {
                let t = self.get_target()?;
                let offset = self.opt_int()?.unwrap_or(0).max(0) as usize;
                let text = self.host_str("clipb2var", vec![])?;
                if text.is_empty() {
                    self.set_result(0);
                } else if offset >= text.len() {
                    self.store(&t, s(""))?;
                    self.set_result(3);
                } else {
                    let mut from = offset;
                    while !text.is_char_boundary(from) {
                        from += 1;
                    }
                    let rest = &text[from..];
                    let more = rest.len() > super::MAX_STR;
                    self.store(&t, s(rest))?;
                    self.set_result(if more { 2 } else { 1 });
                }
            }
            "dispstr" => {
                let data = self.send_data()?;
                self.host("dispstr", vec![s(&data)])?;
            }
            "setecho" | "setsync" | "setdebug" | "setbaud" | "setspeed" | "setdtr" | "setrts" | "setflowctrl" | "enablekeyb"
            | "clearscreen" | "showtt" | "callmenu" | "show" | "setserialdelaychar" | "setserialdelayline" => {
                let v = self.get_int()?;
                let name = match w {
                    "setecho" => "setecho",
                    "setsync" => "setsync",
                    "setdebug" => "setdebug",
                    "setbaud" | "setspeed" => "setbaud",
                    "setdtr" => "setdtr",
                    "setrts" => "setrts",
                    "setflowctrl" => "setflowctrl",
                    "enablekeyb" => "enablekeyb",
                    "clearscreen" => "clearscreen",
                    "showtt" => "showtt",
                    "callmenu" => "callmenu",
                    "show" => "show",
                    "setserialdelaychar" => "delaychar",
                    _ => "delayline",
                };
                self.host(name, vec![n(v)])?;
            }
            "getmodemstatus" => {
                let t = self.get_target()?;
                match self.host("getmodemstatus", vec![])? {
                    Reply::Int(v) => {
                        self.store(&t, n(v))?;
                        self.set_result(0);
                    }
                    _ => self.set_result(1),
                }
            }
            "getttpos" => {
                let targets: Vec<_> = (0..9).map(|_| self.get_target()).collect::<Res<_>>()?;
                match self.host("getttpos", vec![])? {
                    Reply::List(v) if v.len() == 9 => {
                        for (t, v) in targets.iter().zip(v) {
                            self.store(t, v)?;
                        }
                        self.set_result(0);
                    }
                    _ => self.set_result(-1),
                }
            }
            "beep" => {
                let kind = self.opt_int()?.unwrap_or(0);
                self.host("beep", vec![n(kind)])?;
            }
            "bringupbox" | "closesbox" => {
                self.host(if w == "bringupbox" { "bringupbox" } else { "closesbox" }, vec![])?;
            }
            "setdlgpos" => {
                let x = self.opt_int()?;
                let y = self.opt_int()?;
                self.host("setdlgpos", vec![n(x.unwrap_or(i32::MIN)), n(y.unwrap_or(i32::MIN))])?;
            }
            "messagebox" | "yesnobox" | "statusbox" | "passwordbox" => {
                let (msg, title) = (self.get_str()?, self.get_str()?);
                let special = self.opt_int()?.unwrap_or(0) != 0;
                let msg = if special { super::cmds::special(&msg) } else { msg };
                let name = match w {
                    "messagebox" => "messagebox",
                    "yesnobox" => "yesnobox",
                    "statusbox" => "statusbox",
                    _ => "passwordbox",
                };
                match self.host(name, vec![s(&msg), s(&title)])? {
                    Reply::Int(v) => self.set_result(v),
                    Reply::Str(v) => self.set_str("inputstr", v),
                    _ => {}
                }
            }
            "inputbox" => {
                let (msg, title) = (self.get_str()?, self.get_str()?);
                let default = self.opt_str()?.unwrap_or_default();
                let special = self.opt_int()?.unwrap_or(0) != 0;
                let msg = if special { super::cmds::special(&msg) } else { msg };
                let v = self.host_str("inputbox", vec![s(&msg), s(&title), s(&default)])?;
                self.set_str("inputstr", v);
            }
            "listbox" => {
                let (msg, title) = (self.get_str()?, self.get_str()?);
                let name = self.ident().ok_or("Syntax error: string array expected")?;
                let sel = self.opt_int()?.unwrap_or(0);
                let Some(Var::StrArr(items)) = self.vars.get(&name) else {
                    return Err("Type mismatch: string array expected".into());
                };
                // the list ends at the first empty element
                let mut args = vec![s(&msg), s(&title), n(sel)];
                args.extend(items.iter().take_while(|x| !x.is_empty()).map(|x| s(x)));
                let r = self.host_int("listbox", args)?;
                self.set_result(r);
            }
            "filenamebox" | "dirnamebox" => {
                let title = self.get_str()?;
                let (kind, dir) = if w == "filenamebox" {
                    (self.opt_int()?.unwrap_or(0), self.opt_str()?.unwrap_or_default())
                } else {
                    (2, self.opt_str()?.unwrap_or_default())
                };
                let dir = if dir.is_empty() { self.dir() } else { self.path(&dir) };
                let v = self.host_str("filebox", vec![s(&title), n(kind), s(&dir.to_string_lossy())])?;
                self.set_result(!v.is_empty() as i32);
                self.set_str("inputstr", v);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
