use super::*;
use std::collections::VecDeque;

/// A scripted terminal: answers what is sent with canned output.
#[derive(Default)]
struct Mock {
    sent: Vec<String>,
    /// (text that triggers, text the "host" then prints)
    script: Vec<(String, String)>,
    incoming: VecDeque<String>,
    calls: Vec<(String, Vec<Value>)>,
    boxes: VecDeque<Reply>,
    state: VecDeque<i32>,
}

impl Link for Mock {
    fn call(&mut self, req: Req) -> Reply {
        match req {
            Req::Recv { .. } => Reply::Str(self.incoming.pop_front().unwrap_or_default()),
            Req::Sleep { .. } => Reply::None,
            Req::Cmd(name, args) => {
                self.calls.push((name.to_owned(), args.clone()));
                match name {
                    "send" => {
                        if let Some(Value::Str(t)) = args.first() {
                            self.sent.push(t.clone());
                            for (trigger, out) in &self.script {
                                if t.contains(trigger.as_str()) {
                                    self.incoming.push_back(out.clone());
                                }
                            }
                        }
                        Reply::None
                    }
                    "connect" => Reply::Int(1),
                    "connstate" | "xferstate" => Reply::Int(self.state.pop_front().unwrap_or(2)),
                    "testlink" => Reply::Int(2),
                    "messagebox" | "inputbox" | "yesnobox" | "listbox" | "passwordbox" | "filebox" => {
                        self.boxes.pop_front().unwrap_or(Reply::None)
                    }
                    "gettitle" => Reply::Str("the title".into()),
                    "xfer" => Reply::Int(1),
                    _ => Reply::None,
                }
            }
        }
    }
}

fn run_with(mock: &mut Mock, src: &str) -> (Result<(), String>, HashMap<String, Var>) {
    let mut t = Ttl::new(mock, Path::new("/tmp/test.ttl"), src, &["p1".to_owned(), "p2".to_owned()]);
    let r = t.run();
    let r = r.map_err(|e| format!("{e} at line {}", t.location().1));
    (r, std::mem::take(&mut t.vars))
}

fn run(src: &str) -> HashMap<String, Var> {
    let mut m = Mock::default();
    let (r, v) = run_with(&mut m, src);
    r.unwrap();
    v
}

fn int(v: &HashMap<String, Var>, k: &str) -> i32 {
    match v.get(k) {
        Some(Var::Int(i)) => *i,
        other => panic!("{k} is {other:?}"),
    }
}

fn st(v: &HashMap<String, Var>, k: &str) -> String {
    match v.get(k) {
        Some(Var::Str(i)) => i.clone(),
        other => panic!("{k} is {other:?}"),
    }
}

#[test]
fn expressions() {
    let v = run("a = 1 + 2 * 3\nb = (1+2)*3\nc = 10 / 3\nd = 10 % 3\ne = $ff and 15\nf = 1 << 4 | 1\n\
                 g = not 0\nh = 3 > 2 && 2 >= 2\ni = 1 <> 1 || 0\nj = -5 + 2\nk = !0\nl = 7 xor 2\nm = ~0\nn = -8 >>> 28\no = 5 = 5");
    for (k, want) in [("a", 7), ("b", 9), ("c", 3), ("d", 1), ("e", 15), ("f", 17), ("g", -1), ("h", 1), ("i", 0), ("j", -3), ("k", 1), ("l", 5), ("m", -1), ("n", 15), ("o", 1)] {
        assert_eq!(int(&v, k), want, "{k}");
    }
}

#[test]
fn strings_and_comments() {
    let v = run("a = 'abc'#13#10\"d'e\" ; comment\n/* block\n comment */ b = 'x;y'\nstrlen a\nn = result\nc = #$41#66");
    assert_eq!(st(&v, "a"), "abc\r\nd'e");
    assert_eq!(st(&v, "b"), "x;y");
    assert_eq!(int(&v, "n"), 8);
    assert_eq!(st(&v, "c"), "AB");
}

#[test]
fn control_flow() {
    let v = run("sum = 0\nfor i 1 10\n  if i = 3 continue\n  if i > 6 then\n    break\n  endif\n  sum = sum + i\nnext\n\
                 down = 0\nfor j 3 1\n down = down * 10 + j\nnext\n\
                 w = 0\nwhile w < 5\n w = w + 1\nendwhile\n\
                 u = 0\nuntil u >= 4\n u = u + 2\nenduntil\n\
                 d = 0\ndo\n d = d + 1\nloop while d < 3\n\
                 e = 0\ndo while e < 2\n e = e + 1\nloop\n\
                 if sum = 18 then\n r = 1\nelseif sum = 0 then\n r = 2\nelse\n r = 3\nendif\n\
                 if 0 then\n q = 1\nelseif 1 then\n q = 2\nelse\n q = 3\nendif\n\
                 if 0 then\n z = 1\nelse\n z = 3\nendif");
    assert_eq!(int(&v, "sum"), 1 + 2 + 4 + 5 + 6);
    assert_eq!(int(&v, "down"), 321);
    assert_eq!((int(&v, "w"), int(&v, "u"), int(&v, "d"), int(&v, "e")), (5, 4, 3, 2));
    assert_eq!((int(&v, "r"), int(&v, "q"), int(&v, "z")), (1, 2, 3));
}

#[test]
fn call_goto_arrays() {
    let v = run("intdim a 3\nstrdim s 2\na[0] = 5\na[2] = a[0] * 2\ns[1] = 'x'\ncall sub\ngoto fin\nx = 99\n:sub\nx = a[2] + 1\nreturn\n:fin\ny = 1\nifdefined sub\nl = result\nifdefined nothing\nu = result\nt = param1\nc = paramcnt");
    assert_eq!((int(&v, "x"), int(&v, "y"), int(&v, "l"), int(&v, "u")), (11, 1, 4, 0));
    assert_eq!(st(&v, "t"), "p1");
    assert_eq!(int(&v, "c"), 2);
}

#[test]
fn string_commands() {
    let v = run("s = 'Hello, World'\nstrcopy s 8 5 a\nstrscan s 'World'\np = result\nstrcompare 'a' 'b'\nc = result\n\
                 strconcat s '!'\nstrinsert s 1 '>> '\nstrremove s 1 3\ntolower lo s\ntoupper up s\n\
                 int2str i 42\nstr2int n '$1F'\nok = result\nstr2int bad 'zz'\nnok = result\n\
                 sprintf '%05d|%-4s|%x|%c' 42 'ab' 255 65\nf = inputstr\nsprintf2 g '%s=%d' 'k' 7\n\
                 strsplit 'a,b,,d' ','\ncnt = result\ng3 = groupmatchstr3\ng4 = groupmatchstr4\nstrjoin j '-' 4\n\
                 strmatch 'abc123def' '([a-z]+)(\\d+)'\nmp = result\nm1 = groupmatchstr2\nmm = matchstr\n\
                 r = 'foo bar foo'\nstrreplace r 1 'foo' 'baz'\nstrreplace r 5 '(f)oo' '\\1ee'\n\
                 t = '  xx  '\nstrtrim t ' '\nstrspecial sp 'a\\tb\\x41'\ncode2str cs $4142\nstr2code sc 'AB'\n\
                 basename bn '/a/b/c.txt'\ndirname dn '/a/b/c.txt'\nmakepath mk '/a/b' 'c'\nrotateleft rl 1 4\ncrc32 crc 'abc'\nchecksum8 cks 'abc'");
    assert_eq!(st(&v, "a"), "World");
    assert_eq!((int(&v, "p"), int(&v, "c")), (8, -1));
    assert_eq!(st(&v, "s"), "Hello, World!");
    assert_eq!(st(&v, "lo"), "hello, world!");
    assert_eq!(st(&v, "up"), "HELLO, WORLD!");
    assert_eq!((st(&v, "i"), int(&v, "n"), int(&v, "ok"), int(&v, "nok")), ("42".to_owned(), 31, 1, 0));
    assert_eq!(st(&v, "f"), "00042|ab  |ff|A");
    assert_eq!(st(&v, "g"), "k=7");
    assert_eq!((int(&v, "cnt"), st(&v, "g3"), st(&v, "g4")), (4, String::new(), "d".to_owned()));
    assert_eq!(st(&v, "j"), "a-b--d");
    assert_eq!((int(&v, "mp"), st(&v, "m1"), st(&v, "mm")), (1, "123".to_owned(), "abc123".to_owned()));
    assert_eq!(st(&v, "r"), "baz bar fee");
    assert_eq!(st(&v, "t"), "xx");
    assert_eq!(st(&v, "sp"), "a\tbA");
    assert_eq!((st(&v, "cs"), int(&v, "sc")), ("AB".to_owned(), 0x4142));
    assert_eq!((st(&v, "bn"), st(&v, "dn"), st(&v, "mk")), ("c.txt".to_owned(), "/a/b".to_owned(), "/a/b/c".to_owned()));
    assert_eq!(int(&v, "rl"), 16);
    assert_eq!(int(&v, "crc") as u32, 0x352441c2);
    assert_eq!(int(&v, "cks"), (97 + 98 + 99) & 0xff);
}

#[test]
fn file_commands() {
    let dir = crate::xfer::testing::temp_dir("ttl-files");
    let d = dir.to_string_lossy();
    let v = run(&format!(
        "f = '{d}/a.txt'\nfilecreate fh f\nfilewriteln fh 'line one'\nfilewrite fh 'line two'#13#10'three'\nfileclose fh\n\
         fileopen fh f 0\nfilereadln fh l1\nfilemarkptr fh\nfilereadln fh l2\nfilereadln fh l3\nfilereadln fh l4\neof = result\n\
         fileseekback fh\nfileread fh 4 part\nfileseek fh 0 0\nfilestrseek fh 'two'\nfound = result\nfileread fh 2 after\nfileclose fh\n\
         filecopy f '{d}/b.txt'\nfileconcat '{d}/b.txt' f\nfilestat '{d}/b.txt' size\nfilesearch '{d}/b.txt'\nex = result\n\
         filerename '{d}/b.txt' '{d}/c.txt'\nfilesearch '{d}/b.txt'\nex2 = result\n\
         foldercreate '{d}/sub'\nfoldersearch '{d}/sub'\nfs = result\ngetfileattr '{d}/sub'\nattr = result\n\
         findfirst dh '{d}/*.txt' n1\nfindnext dh n2\nfindnext dh n3\nlast = result\nfindclose dh\n\
         filedelete '{d}/c.txt'\nfolderdelete '{d}/sub'\nfileopen bad '{d}/nope/x' 0\n"
    ));
    assert_eq!((st(&v, "l1"), st(&v, "l2"), st(&v, "l3")), ("line one".to_owned(), "line two".to_owned(), "three".to_owned()));
    assert_eq!((int(&v, "eof"), st(&v, "part"), int(&v, "found"), st(&v, "after")), (1, "line".to_owned(), 1, "\r\n".to_owned()));
    assert_eq!(int(&v, "size"), 2 * 24);
    assert_eq!((int(&v, "ex"), int(&v, "ex2"), int(&v, "fs"), int(&v, "attr") & 16), (1, 0, 1, 16));
    assert_eq!((st(&v, "n1"), st(&v, "n2"), int(&v, "last")), ("a.txt".to_owned(), "c.txt".to_owned(), 0));
    assert_eq!(int(&v, "bad"), -1);
}

#[test]
fn send_and_wait() {
    let mut m = Mock::default();
    m.script = vec![
        ("login".into(), "Welcome\r\nUsername: ".into()),
        ("alice".into(), "Password: ".into()),
        ("secret".into(), "Last login: today\r\nhost42$ ".into()),
        ("uname".into(), "uname\r\nLinux 6.1\r\nhost42$ ".into()),
    ];
    let (r, v) = run_with(
        &mut m,
        "timeout = 1\nconnect 'example.org:22 /ssh'\nc = result\nsendln 'login'\nwait 'Password:' 'Username:'\nw1 = result\n\
         sendln 'alice'\nwait 'Password:'\nsendln 'secret'\nwaitregex 'host(\\d+)\\$'\nw2 = result\nnum = groupmatchstr1\n\
         sendln 'uname'\nrecvln\nrecvln\nline = inputstr\nwait 'never comes'\nw3 = result\nsend 'a' 13 'b'\ngettitle ti",
    );
    r.unwrap();
    assert_eq!((int(&v, "c"), int(&v, "w1"), int(&v, "w2"), int(&v, "w3")), (2, 2, 1, 0));
    assert_eq!(st(&v, "num"), "42");
    assert_eq!(st(&v, "line"), "Linux 6.1");
    assert_eq!(st(&v, "ti"), "the title");
    assert_eq!(m.sent, ["login\n", "alice\n", "secret\n", "uname\n", "a\rb"]);
    assert_eq!(m.calls[0], ("connect".to_owned(), vec![Value::Str("example.org:22 /ssh".into())]));
}

#[test]
fn dialogs_and_transfers() {
    let mut m = Mock::default();
    m.boxes = [Reply::Str("typed".into()), Reply::Int(1), Reply::Int(2), Reply::None].into();
    m.state = [-1, -1, 1].into();
    let (r, v) = run_with(
        &mut m,
        "inputbox 'Name?' 'Title' 'def'\na = inputstr\nyesnobox 'Sure?' 'T'\ny = result\nstrdim items 4\nitems[0]='x'\nitems[1]='y'\n\
         listbox 'Pick' 'T' items 1\nl = result\nmessagebox 'a\\nb' 'T' 1\nzmodemsend 'file.bin' 1\nz = result",
    );
    r.unwrap();
    assert_eq!((st(&v, "a"), int(&v, "y"), int(&v, "l"), int(&v, "z")), ("typed".to_owned(), 1, 2, 1));
    let lb = m.calls.iter().find(|c| c.0 == "listbox").unwrap();
    assert_eq!(lb.1.len(), 3 + 2);
    let mb = m.calls.iter().find(|c| c.0 == "messagebox").unwrap();
    assert_eq!(mb.1[0], Value::Str("a\nb".into()));
    let x = m.calls.iter().find(|c| c.0 == "xfer").unwrap();
    assert_eq!(x.1[0], Value::Str("zmodemsend".into()));
}

#[test]
fn include_and_errors() {
    let dir = crate::xfer::testing::temp_dir("ttl-inc");
    std::fs::write(dir.join("inc.ttl"), "v = v + 1\nif v > 100 exit\nw = 5\n").unwrap();
    let v = run(&format!("v = 1\ninclude '{}/inc.ttl'\nafter = 1\nv = 200\ninclude '{}/inc.ttl'\nend\nnever = 1", dir.display(), dir.display()));
    assert_eq!((int(&v, "v"), int(&v, "w"), int(&v, "after")), (201, 5, 1));
    assert!(!v.contains_key("never"));
    let mut m = Mock::default();
    let (r, _) = run_with(&mut m, "a = 1\nb = a +\n");
    assert!(r.unwrap_err().contains("line 2"));
    let (r, _) = run_with(&mut m, "a = 'x'\nb = a + 1");
    assert!(r.unwrap_err().contains("Type mismatch"));
    let (r, _) = run_with(&mut m, "frobnicate 1");
    assert!(r.unwrap_err().contains("unknown command"));
    let (r, _) = run_with(&mut m, "goto nowhere");
    assert!(r.unwrap_err().contains("Label not found"));
}

#[test]
fn shipped_sample_macros_parse() {
    // every command used by the macros that ship with Tera Term is known
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("upstream/installer/release");
    let known = |w: &str| {
        let mut m = Mock::default();
        let mut t = Ttl::new(&mut m, Path::new("x.ttl"), "", &[]);
        t.cur = Vec::new();
        t.pos = 0;
        matches!(t.control(w), Ok(Some(_)) | Err(_)) || !matches!(t.command(w), Ok(false))
    };
    let mut seen = 0;
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "ttl") {
            let (text, _) = crate::ini::decode_text(&std::fs::read(&p).unwrap());
            for l in load_lines(&text) {
                if l.word.is_empty() || l.text.starts_with(':') {
                    continue;
                }
                let rest = l.text[l.word.len()..].trim_start();
                if rest.starts_with('=') || rest.starts_with('[') {
                    continue;
                }
                assert!(known(&l.word), "{}: unknown command {:?} in {:?}", p.display(), l.word, l.text);
                seen += 1;
            }
        }
    }
    assert!(seen > 50, "only {seen} statements checked");
}
