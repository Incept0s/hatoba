//! The Tera Term Language (TTL) macro interpreter (ttpmacro: ttl.cpp,
//! ttmparse.cpp).  The interpreter runs on its own thread and reaches the
//! terminal through the [`Link`] trait, which keeps it testable.

mod cmds;
mod comm;
pub mod host;
pub mod pw;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const MAX_STR: usize = 511;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Int(i32),
    Str(String),
}

#[derive(Clone, Debug)]
pub enum Var {
    Int(i32),
    Str(String),
    IntArr(Vec<i32>),
    StrArr(Vec<String>),
}

/// A request of the macro to its host (the terminal window).
#[derive(Clone, Debug, PartialEq)]
pub enum Req {
    /// A named command with string and integer arguments, see `host.rs`.
    Cmd(&'static str, Vec<Value>),
    /// Text received from the host since the last call; waits up to `ms`.
    Recv { ms: u64 },
    /// Sleep while staying responsive to the End button.
    Sleep { ms: u64 },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    None,
    Int(i32),
    Str(String),
    /// Several values (e.g. window position).
    List(Vec<Value>),
    /// The user stopped the macro.
    Stop,
}

pub trait Link {
    fn call(&mut self, req: Req) -> Reply;
}

pub type Res<T> = Result<T, String>;

pub enum Flow {
    Next,
    End,
}

#[derive(Clone)]
struct Line {
    text: String,
    /// First word in lower case, for the scanning of control structures.
    word: String,
    /// Line number in the file (block comments may hide lines).
    no: usize,
}

struct File {
    path: PathBuf,
    lines: Vec<Line>,
    labels: HashMap<String, usize>,
}

enum Frame {
    For { var: String, end: i32, step: i32, line: usize },
    While { line: usize },
    Until { line: usize },
    /// `recheck`: the `do` line carries the condition and runs again.
    Do { line: usize, recheck: bool },
}

struct Ret {
    file: usize,
    line: usize,
    include: bool,
    frames: usize,
}

pub(crate) struct OpenFile {
    pub f: std::fs::File,
    pub mark: u64,
    pub path: PathBuf,
}

pub struct Ttl<'a> {
    pub link: &'a mut dyn Link,
    pub vars: HashMap<String, Var>,
    files: Vec<File>,
    file: usize,
    line: usize,
    frames: Vec<Frame>,
    stack: Vec<Ret>,
    /// Text of the line being executed and the read position in it.
    cur: Vec<char>,
    pos: usize,
    pub(crate) fhandles: Vec<Option<OpenFile>>,
    pub(crate) find: Vec<Option<(Vec<PathBuf>, usize)>>,
    pub(crate) recv_buf: String,
    pub(crate) regex_opt: onig::RegexOptions,
    pub exit_code: i32,
    pub(crate) rng: u64,
    pub(crate) linked_hint: bool,
}

pub(crate) fn lower(s: &str) -> String {
    s.to_ascii_lowercase()
}

/// Strip comments; returns the lines with block comments removed.
fn load_lines(text: &str) -> Vec<Line> {
    let mut out = Vec::new();
    let mut in_block = false;
    for (no, raw) in text.lines().enumerate() {
        let mut s = String::new();
        let cs: Vec<char> = raw.chars().collect();
        let mut i = 0;
        let mut quote: Option<char> = None;
        while i < cs.len() {
            let c = cs[i];
            if in_block {
                if c == '*' && cs.get(i + 1) == Some(&'/') {
                    in_block = false;
                    i += 1;
                }
            } else if let Some(q) = quote {
                s.push(c);
                if c == q {
                    quote = None;
                }
            } else if c == '\'' || c == '"' {
                quote = Some(c);
                s.push(c);
            } else if c == ';' {
                break;
            } else if c == '/' && cs.get(i + 1) == Some(&'*') {
                in_block = true;
                i += 1;
                s.push(' ');
            } else {
                s.push(c);
            }
            i += 1;
        }
        let t = s.trim();
        let word: String = t.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        out.push(Line { text: t.to_owned(), word: lower(&word), no: no + 1 });
    }
    out
}

fn make_file(path: &Path, text: &str) -> File {
    let lines = load_lines(text);
    let mut labels = HashMap::new();
    for (i, l) in lines.iter().enumerate() {
        if let Some(name) = l.text.strip_prefix(':') {
            labels.insert(lower(name.trim()), i);
        }
    }
    File { path: path.to_owned(), lines, labels }
}

impl<'a> Ttl<'a> {
    pub fn new(link: &'a mut dyn Link, path: &Path, text: &str, params: &[String]) -> Self {
        let mut vars = HashMap::new();
        for (k, v) in [("result", 0), ("timeout", 0), ("mtimeout", 0), ("paramcnt", params.len() as i32)] {
            vars.insert(k.to_owned(), Var::Int(v));
        }
        for k in ["inputstr", "matchstr"] {
            vars.insert(k.to_owned(), Var::Str(String::new()));
        }
        for i in 1..=9 {
            vars.insert(format!("groupmatchstr{i}"), Var::Str(String::new()));
            vars.insert(format!("param{i}"), Var::Str(params.get(i - 1).cloned().unwrap_or_default()));
        }
        let mut all = params.to_vec();
        all.resize(all.len().max(10), String::new());
        // params[1] is the macro file, as with ttpmacro
        all.insert(0, String::new());
        vars.insert("params".into(), Var::StrArr(all));
        Self {
            link,
            vars,
            files: vec![make_file(path, text)],
            file: 0,
            line: 0,
            frames: Vec::new(),
            stack: Vec::new(),
            cur: Vec::new(),
            pos: 0,
            fhandles: Vec::new(),
            find: Vec::new(),
            recv_buf: String::new(),
            regex_opt: onig::RegexOptions::REGEX_OPTION_NONE,
            exit_code: 0,
            rng: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(1)
                | 1,
            linked_hint: false,
        }
    }

    /// Where the interpreter is, for error messages.
    pub fn location(&self) -> (PathBuf, usize, String) {
        let f = &self.files[self.file];
        let l = f.lines.get(self.line.saturating_sub(1)).or(f.lines.last());
        (f.path.clone(), l.map_or(0, |l| l.no), l.map_or(String::new(), |l| l.text.clone()))
    }

    pub fn dir(&self) -> PathBuf {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }

    /// Resolve a file name relative to the current directory of the macro.
    pub(crate) fn path(&self, name: &str) -> PathBuf {
        let p = crate::settings::expand_path(&name.replace('\\', "/"));
        if p.is_absolute() {
            p
        } else {
            self.dir().join(p)
        }
    }

    // ------------------------------------------------------------ variables

    pub fn set_int(&mut self, name: &str, v: i32) {
        self.vars.insert(lower(name), Var::Int(v));
    }

    pub fn set_str(&mut self, name: &str, v: impl Into<String>) {
        let mut s: String = v.into();
        if s.len() > MAX_STR {
            let mut n = MAX_STR;
            while !s.is_char_boundary(n) {
                n -= 1;
            }
            s.truncate(n);
        }
        self.vars.insert(lower(name), Var::Str(s));
    }

    pub fn set_result(&mut self, v: i32) {
        self.set_int("result", v);
    }

    pub fn int_var(&self, name: &str) -> i32 {
        match self.vars.get(name) {
            Some(Var::Int(v)) => *v,
            _ => 0,
        }
    }

    pub fn str_var(&self, name: &str) -> String {
        match self.vars.get(name) {
            Some(Var::Str(v)) => v.clone(),
            _ => String::new(),
        }
    }

    // --------------------------------------------------------------- lexer

    fn skip_ws(&mut self) {
        while self.pos < self.cur.len() && (self.cur[self.pos].is_whitespace() || self.cur[self.pos] == ',') {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_ws();
        self.cur.get(self.pos).copied()
    }

    pub(crate) fn at_end(&mut self) -> bool {
        self.peek().is_none()
    }

    fn ident(&mut self) -> Option<String> {
        self.skip_ws();
        let start = self.pos;
        match self.cur.get(self.pos) {
            Some(c) if c.is_ascii_alphabetic() || *c == '_' => {}
            _ => return None,
        }
        while self.pos < self.cur.len() && (self.cur[self.pos].is_ascii_alphanumeric() || self.cur[self.pos] == '_') {
            self.pos += 1;
        }
        Some(lower(&self.cur[start..self.pos].iter().collect::<String>()))
    }

    fn eat(&mut self, s: &str) -> bool {
        self.skip_ws();
        let cs: Vec<char> = s.chars().collect();
        if self.cur.len() >= self.pos + cs.len() && self.cur[self.pos..self.pos + cs.len()] == cs[..] {
            self.pos += cs.len();
            true
        } else {
            false
        }
    }

    /// A keyword such as `then`, only when it is a whole word.
    fn eat_word(&mut self, w: &str) -> bool {
        let save = self.pos;
        if self.ident().as_deref() == Some(w) {
            true
        } else {
            self.pos = save;
            false
        }
    }

    /// String literal: quoted parts and `#n` codes glued together.
    fn str_literal(&mut self) -> Res<Option<String>> {
        self.skip_ws();
        let mut bytes: Vec<u8> = Vec::new();
        let mut any = false;
        loop {
            match self.cur.get(self.pos) {
                Some(&q) if q == '\'' || q == '"' => {
                    self.pos += 1;
                    let start = self.pos;
                    while self.pos < self.cur.len() && self.cur[self.pos] != q {
                        self.pos += 1;
                    }
                    if self.pos >= self.cur.len() {
                        return Err("Syntax error: unterminated string".into());
                    }
                    bytes.extend(self.cur[start..self.pos].iter().collect::<String>().bytes());
                    self.pos += 1;
                    any = true;
                }
                Some('#') => {
                    self.pos += 1;
                    let hex = self.cur.get(self.pos) == Some(&'$');
                    if hex {
                        self.pos += 1;
                    }
                    let start = self.pos;
                    while self.pos < self.cur.len() && self.cur[self.pos].is_ascii_hexdigit() && (hex || self.cur[self.pos].is_ascii_digit()) {
                        self.pos += 1;
                    }
                    let digits: String = self.cur[start..self.pos].iter().collect();
                    let v = i64::from_str_radix(&digits, if hex { 16 } else { 10 }).map_err(|_| "Syntax error")?;
                    bytes.push(v as u8);
                    any = true;
                }
                _ => break,
            }
        }
        Ok(any.then(|| bytes_to_string(bytes)))
    }

    fn index(&mut self) -> Res<Option<usize>> {
        if self.cur.get(self.pos) == Some(&'[') {
            self.pos += 1;
            let i = self.int_expr()?;
            if !self.eat("]") {
                return Err("Syntax error: ']' expected".into());
            }
            if i < 0 {
                return Err("Index out of range".into());
            }
            return Ok(Some(i as usize));
        }
        Ok(None)
    }

    fn var_value(&mut self, name: &str) -> Res<Value> {
        let idx = self.index()?;
        match (self.vars.get(name), idx) {
            (Some(Var::Int(v)), None) => Ok(Value::Int(*v)),
            (Some(Var::Str(v)), None) => Ok(Value::Str(v.clone())),
            (Some(Var::IntArr(a)), Some(i)) => a.get(i).map(|v| Value::Int(*v)).ok_or_else(|| "Index out of range".to_string()),
            (Some(Var::StrArr(a)), Some(i)) => a.get(i).map(|v| Value::Str(v.clone())).ok_or_else(|| "Index out of range".to_string()),
            (Some(_), _) => Err("Type mismatch".into()),
            (None, _) => Err(format!("Undefined variable: {name}")),
        }
    }

    fn primary(&mut self) -> Res<Value> {
        if let Some(s) = self.str_literal()? {
            return Ok(Value::Str(s));
        }
        match self.peek() {
            Some('(') => {
                self.pos += 1;
                let v = self.expr()?;
                if !self.eat(")") {
                    return Err("Syntax error: ')' expected".into());
                }
                Ok(v)
            }
            Some('$') => {
                self.pos += 1;
                let start = self.pos;
                while self.pos < self.cur.len() && self.cur[self.pos].is_ascii_hexdigit() {
                    self.pos += 1;
                }
                let s: String = self.cur[start..self.pos].iter().collect();
                u32::from_str_radix(&s, 16).map(|v| Value::Int(v as i32)).map_err(|_| "Syntax error".into())
            }
            Some(c) if c.is_ascii_digit() => {
                let start = self.pos;
                while self.pos < self.cur.len() && self.cur[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
                let s: String = self.cur[start..self.pos].iter().collect();
                s.parse::<i64>().map(|v| Value::Int(v as i32)).map_err(|_| "Syntax error".into())
            }
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                let save = self.pos;
                let name = self.ident().unwrap();
                if name == "not" {
                    return Ok(Value::Int(!self.unary_int()?));
                }
                self.var_value(&name).map_err(|e| {
                    self.pos = save;
                    e
                })
            }
            _ => Err("Syntax error".into()),
        }
    }

    fn unary_int(&mut self) -> Res<i32> {
        match self.unary()? {
            Value::Int(v) => Ok(v),
            Value::Str(_) => Err("Type mismatch".into()),
        }
    }

    fn unary(&mut self) -> Res<Value> {
        match self.peek() {
            Some('-') => {
                self.pos += 1;
                Ok(Value::Int(self.unary_int()?.wrapping_neg()))
            }
            Some('+') => {
                self.pos += 1;
                Ok(Value::Int(self.unary_int()?))
            }
            Some('~') => {
                self.pos += 1;
                Ok(Value::Int(!self.unary_int()?))
            }
            Some('!') if self.cur.get(self.pos + 1) != Some(&'=') => {
                self.pos += 1;
                Ok(Value::Int((self.unary_int()? == 0) as i32))
            }
            _ => self.primary(),
        }
    }

    /// Binary operators by precedence level, loosest first.
    fn binary(&mut self, level: usize) -> Res<Value> {
        const LEVELS: [&[&str]; 10] = [
            &["||"],
            &["&&"],
            &["==", "<>", "!=", "="],
            &["<=", ">=", "<", ">"],
            &["or", "|"],
            &["xor", "^"],
            &["and", "&"],
            &[">>>", ">>", "<<"],
            &["+", "-"],
            &["*", "/", "%"],
        ];
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut left = self.binary(level + 1)?;
        loop {
            self.skip_ws();
            let mut found = None;
            for op in LEVELS[level] {
                let save = self.pos;
                let word = op.chars().all(|c| c.is_ascii_alphabetic());
                let ok = if word { self.eat_word(op) } else { self.eat(op) };
                if ok {
                    // do not take the first half of a longer operator
                    let next = self.cur.get(self.pos).copied();
                    let clash = match *op {
                        "|" => next == Some('|'),
                        "&" => next == Some('&'),
                        "<" => matches!(next, Some('<') | Some('>') | Some('=')),
                        ">" => matches!(next, Some('>') | Some('=')),
                        "=" => false,
                        _ => false,
                    };
                    if clash {
                        self.pos = save;
                        continue;
                    }
                    found = Some(*op);
                    break;
                }
                self.pos = save;
            }
            let Some(op) = found else { return Ok(left) };
            let (Value::Int(a), b) = (left.clone(), self.binary(level + 1)?) else {
                return Err("Type mismatch".into());
            };
            let Value::Int(b) = b else { return Err("Type mismatch".into()) };
            let v = match op {
                "||" => (a != 0 || b != 0) as i32,
                "&&" => (a != 0 && b != 0) as i32,
                "=" | "==" => (a == b) as i32,
                "<>" | "!=" => (a != b) as i32,
                "<" => (a < b) as i32,
                ">" => (a > b) as i32,
                "<=" => (a <= b) as i32,
                ">=" => (a >= b) as i32,
                "or" | "|" => a | b,
                "xor" | "^" => a ^ b,
                "and" | "&" => a & b,
                ">>" => a.wrapping_shr(b as u32),
                ">>>" => ((a as u32).wrapping_shr(b as u32)) as i32,
                "<<" => a.wrapping_shl(b as u32),
                "+" => a.wrapping_add(b),
                "-" => a.wrapping_sub(b),
                "*" => a.wrapping_mul(b),
                "/" | "%" => {
                    if b == 0 {
                        return Err("Divide by zero".into());
                    }
                    if op == "/" { a.wrapping_div(b) } else { a.wrapping_rem(b) }
                }
                _ => unreachable!(),
            };
            left = Value::Int(v);
        }
    }

    pub(crate) fn expr(&mut self) -> Res<Value> {
        self.binary(0)
    }

    pub(crate) fn int_expr(&mut self) -> Res<i32> {
        match self.expr()? {
            Value::Int(v) => Ok(v),
            Value::Str(_) => Err("Type mismatch".into()),
        }
    }

    pub(crate) fn get_int(&mut self) -> Res<i32> {
        if self.at_end() {
            return Err("Syntax error: parameter missing".into());
        }
        self.int_expr()
    }

    pub(crate) fn get_str(&mut self) -> Res<String> {
        if self.at_end() {
            return Err("Syntax error: parameter missing".into());
        }
        match self.unary()? {
            Value::Str(s) => Ok(s),
            Value::Int(_) => Err("Type mismatch".into()),
        }
    }

    /// One parameter of either type (strings are never part of expressions).
    pub(crate) fn get_val(&mut self) -> Res<Value> {
        if self.at_end() {
            return Err("Syntax error: parameter missing".into());
        }
        let save = self.pos;
        match self.unary()? {
            Value::Str(s) => Ok(Value::Str(s)),
            Value::Int(_) => {
                self.pos = save;
                Ok(Value::Int(self.int_expr()?))
            }
        }
    }

    pub(crate) fn opt_int(&mut self) -> Res<Option<i32>> {
        if self.at_end() { Ok(None) } else { self.get_int().map(Some) }
    }

    pub(crate) fn opt_str(&mut self) -> Res<Option<String>> {
        if self.at_end() { Ok(None) } else { self.get_str().map(Some) }
    }

    /// Name of a variable to store into, with an optional array index.
    pub(crate) fn get_target(&mut self) -> Res<(String, Option<usize>)> {
        let name = self.ident().ok_or("Syntax error: variable expected")?;
        let idx = self.index()?;
        Ok((name, idx))
    }

    pub(crate) fn store(&mut self, target: &(String, Option<usize>), v: Value) -> Res<()> {
        let (name, idx) = target;
        match (idx, v) {
            (None, Value::Int(v)) => match self.vars.get(name) {
                Some(Var::Int(_)) | None => self.set_int(name, v),
                _ => return Err("Type mismatch".into()),
            },
            (None, Value::Str(v)) => match self.vars.get(name) {
                Some(Var::Str(_)) | None => self.set_str(name, v),
                _ => return Err("Type mismatch".into()),
            },
            (Some(i), Value::Int(v)) => match self.vars.get_mut(name) {
                Some(Var::IntArr(a)) => *a.get_mut(*i).ok_or("Index out of range")? = v,
                _ => return Err("Type mismatch".into()),
            },
            (Some(i), Value::Str(v)) => match self.vars.get_mut(name) {
                Some(Var::StrArr(a)) => *a.get_mut(*i).ok_or("Index out of range")? = v,
                _ => return Err("Type mismatch".into()),
            },
        }
        Ok(())
    }

    pub(crate) fn store_str(&mut self, v: impl Into<String>) -> Res<()> {
        let t = self.get_target()?;
        self.store(&t, Value::Str(v.into()))
    }

    pub(crate) fn store_int(&mut self, v: i32) -> Res<()> {
        let t = self.get_target()?;
        self.store(&t, Value::Int(v))
    }

    // -------------------------------------------------------- control flow

    fn lines(&self) -> &[Line] {
        &self.files[self.file].lines
    }

    /// Is this line an `if ... then` that opens a block?
    fn opens_if(l: &Line) -> bool {
        l.word == "if" && lower(&l.text).trim_end().ends_with("then")
    }

    /// From `self.line`, find the line that ends the block at depth 0.
    /// Returns the index of the matching line.
    fn scan(&self, open: &dyn Fn(&Line) -> bool, close: &dyn Fn(&Line) -> bool, stop: &dyn Fn(&Line) -> bool) -> Res<usize> {
        let lines = self.lines();
        let mut depth = 0;
        let mut i = self.line;
        while i < lines.len() {
            let l = &lines[i];
            if depth == 0 && stop(l) {
                return Ok(i);
            }
            if open(l) {
                depth += 1;
            } else if close(l) {
                if depth == 0 {
                    return Ok(i);
                }
                depth -= 1;
            }
            i += 1;
        }
        Err("Syntax error: block is not closed".into())
    }

    fn is_loop_open(l: &Line) -> bool {
        matches!(l.word.as_str(), "for" | "while" | "until" | "do")
    }

    fn is_loop_close(l: &Line) -> bool {
        matches!(l.word.as_str(), "next" | "endwhile" | "enduntil" | "loop")
    }

    /// Skip to the end of the innermost loop (the line after it).
    fn skip_loop(&mut self) -> Res<()> {
        let end = self.scan(&Self::is_loop_open, &Self::is_loop_close, &|_| false)?;
        self.line = end + 1;
        Ok(())
    }

    fn skip_if(&mut self, to_end: bool) -> Res<()> {
        let stop = |l: &Line| !to_end && matches!(l.word.as_str(), "elseif" | "else");
        let i = self.scan(&Self::opens_if, &|l| l.word == "endif", &stop)?;
        let l = self.lines()[i].clone();
        self.line = i + 1;
        if l.word == "elseif" {
            self.cur = l.text.chars().collect();
            self.pos = "elseif".len();
            let c = self.int_expr()?;
            if !self.eat_word("then") {
                return Err("Syntax error: 'then' expected".into());
            }
            if c == 0 {
                return self.skip_if(false);
            }
        }
        Ok(())
    }

    fn jump(&mut self, label: &str) -> Res<()> {
        match self.files[self.file].labels.get(&lower(label)) {
            Some(i) => {
                self.line = *i + 1;
                Ok(())
            }
            None => Err(format!("Label not found: {label}")),
        }
    }

    fn loop_cond(&mut self) -> Res<Option<bool>> {
        if self.eat_word("while") {
            Ok(Some(self.int_expr()? != 0))
        } else if self.eat_word("until") {
            Ok(Some(self.int_expr()? == 0))
        } else if self.at_end() {
            Ok(None)
        } else {
            Err("Syntax error".into())
        }
    }

    fn control(&mut self, word: &str) -> Res<Option<Flow>> {
        match word {
            "if" => {
                let c = self.int_expr()?;
                if self.eat_word("then") {
                    if !self.at_end() {
                        return Err("Syntax error".into());
                    }
                    if c == 0 {
                        self.skip_if(false)?;
                    }
                } else if c != 0 {
                    // single line form: the rest is a statement
                    return self.statement().map(Some);
                }
            }
            "elseif" | "else" => self.skip_if(true)?,
            "endif" => {}
            "for" => {
                let var = self.ident().ok_or("Syntax error")?;
                let (a, b) = (self.get_int()?, self.get_int()?);
                self.set_int(&var, a);
                self.frames.push(Frame::For { var, end: b, step: if a <= b { 1 } else { -1 }, line: self.line });
            }
            "next" => match self.frames.last() {
                Some(Frame::For { var, end, step, line }) => {
                    let (var, end, step, line) = (var.clone(), *end, *step, *line);
                    let v = self.int_var(&var);
                    if v == end {
                        self.frames.pop();
                    } else {
                        self.set_int(&var, v + step);
                        self.line = line;
                    }
                }
                _ => return Err("Syntax error: 'next' without 'for'".into()),
            },
            "while" | "until" => {
                let c = self.int_expr()? != 0;
                if c == (word == "while") {
                    let line = self.line - 1;
                    self.frames.push(if word == "while" { Frame::While { line } } else { Frame::Until { line } });
                } else {
                    self.skip_loop()?;
                }
            }
            "endwhile" | "enduntil" => match self.frames.pop() {
                Some(Frame::While { line }) if word == "endwhile" => self.line = line,
                Some(Frame::Until { line }) if word == "enduntil" => self.line = line,
                _ => return Err(format!("Syntax error: unexpected '{word}'")),
            },
            "do" => {
                match self.loop_cond()? {
                    Some(false) => self.skip_loop()?,
                    Some(true) => self.frames.push(Frame::Do { line: self.line - 1, recheck: true }),
                    None => self.frames.push(Frame::Do { line: self.line, recheck: false }),
                }
            }
            "loop" => match self.frames.last() {
                Some(Frame::Do { line, recheck }) => {
                    let (line, recheck) = (*line, *recheck);
                    if self.loop_cond()? == Some(false) {
                        self.frames.pop();
                    } else {
                        if recheck {
                            self.frames.pop();
                        }
                        self.line = line;
                    }
                }
                _ => return Err("Syntax error: 'loop' without 'do'".into()),
            },
            "break" => {
                if self.frames.pop().is_none() {
                    return Err("Syntax error: 'break' outside of a loop".into());
                }
                self.skip_loop()?;
            }
            "continue" => {
                if self.frames.is_empty() {
                    return Err("Syntax error: 'continue' outside of a loop".into());
                }
                self.line = self.scan(&Self::is_loop_open, &Self::is_loop_close, &|_| false)?;
            }
            "goto" => {
                let l = self.ident().ok_or("Syntax error: label expected")?;
                self.jump(&l)?;
            }
            "call" => {
                let l = self.ident().ok_or("Syntax error: label expected")?;
                self.stack.push(Ret { file: self.file, line: self.line, include: false, frames: self.frames.len() });
                self.jump(&l)?;
            }
            "return" => match self.stack.pop() {
                Some(r) if !r.include => {
                    self.file = r.file;
                    self.line = r.line;
                    self.frames.truncate(r.frames);
                }
                _ => return Err("Syntax error: 'return' without 'call'".into()),
            },
            "include" => {
                let name = self.get_str()?;
                let path = self.path(&name);
                let bytes = std::fs::read(&path).map_err(|e| format!("Can't open include file {}: {e}", path.display()))?;
                let (text, _) = crate::ini::decode_text(&bytes);
                if self.stack.len() > 64 {
                    return Err("Too many nested includes or calls".into());
                }
                self.stack.push(Ret { file: self.file, line: self.line, include: true, frames: self.frames.len() });
                self.files.push(make_file(&path, &text));
                self.file = self.files.len() - 1;
                self.line = 0;
            }
            "end" => return Ok(Some(Flow::End)),
            "exit" => {
                if !self.leave_include() {
                    return Ok(Some(Flow::End));
                }
            }
            _ => return Ok(None),
        }
        Ok(Some(Flow::Next))
    }

    /// Return from an included file; false when in the main file.
    fn leave_include(&mut self) -> bool {
        while let Some(r) = self.stack.pop() {
            if r.include {
                self.file = r.file;
                self.line = r.line;
                self.frames.truncate(r.frames);
                return true;
            }
        }
        false
    }

    fn statement(&mut self) -> Res<Flow> {
        if self.at_end() || self.cur.get(self.pos) == Some(&':') {
            return Ok(Flow::Next);
        }
        let save = self.pos;
        let Some(word) = self.ident() else { return Err("Syntax error".into()) };
        if let Some(f) = self.control(&word)? {
            return Ok(f);
        }
        // assignment?
        let after = self.pos;
        let idx = self.index();
        if let Ok(idx) = idx {
            if self.eat("=") && self.cur.get(self.pos) != Some(&'=') {
                let v = self.expr()?;
                self.store(&(word, idx), v)?;
                return self.finish();
            }
        }
        self.pos = after;
        if !self.command(&word)? {
            self.pos = save;
            return Err(format!("Syntax error: unknown command '{word}'"));
        }
        self.finish()
    }

    fn finish(&mut self) -> Res<Flow> {
        if self.at_end() {
            Ok(Flow::Next)
        } else {
            Err("Syntax error: unexpected text at the end of the line".into())
        }
    }

    fn command(&mut self, word: &str) -> Res<bool> {
        if self.string_cmd(word)? || self.file_cmd(word)? || self.misc_cmd(word)? || self.comm_cmd(word)? {
            return Ok(true);
        }
        Ok(false)
    }

    /// Run the macro to its end.  `Err` carries the message of a syntax or
    /// run time error; the position is available from [`Ttl::location`].
    pub fn run(&mut self) -> Res<()> {
        loop {
            if self.line >= self.files[self.file].lines.len() {
                if !self.leave_include() {
                    return Ok(());
                }
                continue;
            }
            let text = self.files[self.file].lines[self.line].text.clone();
            self.line += 1;
            self.cur = text.chars().collect();
            self.pos = 0;
            match self.statement() {
                Ok(Flow::Next) => {}
                Ok(Flow::End) => return Ok(()),
                Err(e) if e == STOPPED => return Ok(()),
                Err(e) => return Err(e),
            }
        }
    }

    /// Ask the host; a stopped macro unwinds through the error path.
    pub(crate) fn host(&mut self, name: &'static str, args: Vec<Value>) -> Res<Reply> {
        match self.link.call(Req::Cmd(name, args)) {
            Reply::Stop => Err(STOPPED.into()),
            r => Ok(r),
        }
    }

    pub(crate) fn host_int(&mut self, name: &'static str, args: Vec<Value>) -> Res<i32> {
        Ok(match self.host(name, args)? {
            Reply::Int(v) => v,
            _ => 0,
        })
    }

    pub(crate) fn host_str(&mut self, name: &'static str, args: Vec<Value>) -> Res<String> {
        Ok(match self.host(name, args)? {
            Reply::Str(v) => v,
            _ => String::new(),
        })
    }
}

pub(crate) const STOPPED: &str = "\u{1}stopped";

/// TTL strings are byte strings.  Bytes that are not valid UTF-8 (built
/// with `#128`..`#255`) are kept as private use characters so that they
/// survive until [`string_bytes`] turns the string back into bytes.
pub fn bytes_to_string(bytes: Vec<u8>) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut rest = &bytes[..];
    loop {
        match std::str::from_utf8(rest) {
            Ok(v) => {
                out.push_str(v);
                return out;
            }
            Err(e) => {
                let (good, bad) = rest.split_at(e.valid_up_to());
                out.push_str(std::str::from_utf8(good).unwrap_or(""));
                out.push(char::from_u32(0xF700 + bad[0] as u32).unwrap());
                rest = &bad[1..];
            }
        }
    }
}

pub fn string_bytes(st: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(st.len());
    for c in st.chars() {
        if ('\u{F780}'..='\u{F7FF}').contains(&c) {
            out.push((c as u32 - 0xF700) as u8);
        } else {
            out.extend_from_slice(c.encode_utf8(&mut [0u8; 4]).as_bytes());
        }
    }
    out
}

pub(crate) fn s(v: &str) -> Value {
    Value::Str(v.to_owned())
}

pub(crate) fn n(v: i32) -> Value {
    Value::Int(v)
}
