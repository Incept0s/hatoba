use super::*;
use crate::ini::Ini;
use std::path::PathBuf;

fn settings(pairs: &[(&str, &str)]) -> Settings {
    let mut s = Settings {
        ini: Ini::default(),
        path: PathBuf::from("/nonexistent/TERATERM.INI"),
    };
    for (k, v) in pairs {
        s.set(k, v);
    }
    s
}

fn term() -> Term {
    Term::new(&settings(&[]))
}

fn row(t: &Term, y: usize) -> String {
    t.lines[y].text(0, usize::MAX, true)
}

fn reply(t: &mut Term) -> String {
    String::from_utf8_lossy(&std::mem::take(&mut t.reply)).into_owned()
}

#[test]
fn plain_text_and_newline() {
    let mut t = term();
    t.feed(b"hello\r\nworld");
    assert_eq!(row(&t, 0), "hello");
    assert_eq!(row(&t, 1), "world");
    assert_eq!((t.x, t.y), (5, 1));
}

#[test]
fn autowrap_marks_line_and_copies_joined() {
    let mut t = term();
    let long: String = "x".repeat(85);
    t.feed(long.as_bytes());
    assert_eq!(row(&t, 0).len(), 80);
    assert_eq!(row(&t, 1), "xxxxx");
    assert!(t.lines[0].wrapped);
    let sb = t.scrollback.len();
    let txt = t.text_range(Pos { line: sb, col: 0 }, Pos { line: sb + 1, col: 80 }, false, true);
    assert_eq!(txt, long);
    let txt = t.text_range(Pos { line: sb, col: 0 }, Pos { line: sb + 1, col: 80 }, false, false);
    assert_eq!(txt.lines().count(), 2);
}

#[test]
fn wrap_is_deferred_until_next_char() {
    let mut t = term();
    t.feed("y".repeat(80).as_bytes());
    assert_eq!((t.x, t.y), (79, 0));
    t.feed(b"\r\nz");
    assert_eq!(row(&t, 1), "z");
    assert!(!t.lines[0].wrapped);
}

#[test]
fn scrolling_fills_scrollback() {
    let mut t = term();
    for i in 0..30 {
        t.feed(format!("line{i}\r\n").as_bytes());
    }
    assert_eq!(t.scrollback.len(), 7);
    assert_eq!(t.scrollback[0].text(0, usize::MAX, true), "line0");
    assert_eq!(row(&t, 0), "line7");
    assert_eq!(t.scrolled_total, 7);
}

#[test]
fn scrollback_limit() {
    let mut t = Term::new(&settings(&[("ScrollBuffSize", "5")]));
    for i in 0..40 {
        t.feed(format!("{i}\r\n").as_bytes());
    }
    assert_eq!(t.scrollback.len(), 5);
}

#[test]
fn cursor_addressing_and_erase() {
    let mut t = term();
    t.feed(b"\x1b[5;10Habc\x1b[1;1Hx\x1b[5;11H\x1b[K");
    assert_eq!(row(&t, 4), "         a");
    assert_eq!(row(&t, 0), "x");
    t.feed(b"\x1b[2J");
    assert_eq!(row(&t, 4), "");
}

#[test]
fn ed2_scrolls_screen_into_history() {
    let mut t = term();
    t.feed(b"one\r\ntwo\x1b[2J");
    assert_eq!(t.scrollback.len(), 2);
    assert_eq!(t.scrollback[1].text(0, usize::MAX, true), "two");
    let mut t = Term::new(&settings(&[("ScrollWindowClearScreen", "off")]));
    t.feed(b"one\r\ntwo\x1b[2J");
    assert_eq!(t.scrollback.len(), 0);
}

#[test]
fn sgr_colors() {
    let mut t = term();
    t.feed(b"\x1b[1;4;31;44mA\x1b[0mB\x1b[38;5;200mC\x1b[48;2;1;2;3mD\x1b[38:2::9:8:7mE\x1b[91mF");
    let c = &t.lines[0].cells;
    assert_eq!(c[0].attr & (A_BOLD | A_UNDER), A_BOLD | A_UNDER);
    assert_eq!((c[0].fg, c[0].bg), (2, 5));
    assert_eq!((c[1].attr, c[1].fg, c[1].bg), (0, 0, 0));
    assert_eq!(c[2].fg, 201);
    assert_eq!(c[3].bg, TRUE_COLOR | 0x010203);
    assert_eq!(c[4].fg, TRUE_COLOR | 0x090807);
    assert_eq!(c[5].fg, 10);
}

#[test]
fn erase_uses_background_colour() {
    let mut t = term();
    t.feed(b"\x1b[42m\x1b[K");
    assert_eq!(t.lines[0].cells[10].bg, 3);
}

#[test]
fn scroll_region_and_origin_mode() {
    let mut t = term();
    for i in 1..=5 {
        t.feed(format!("\x1b[{i};1Hrow{i}").as_bytes());
    }
    t.feed(b"\x1b[2;4r\x1b[4;1H\n");
    assert_eq!(row(&t, 0), "row1");
    assert_eq!(row(&t, 1), "row3");
    assert_eq!(row(&t, 2), "row4");
    assert_eq!(row(&t, 3), "");
    assert_eq!(row(&t, 4), "row5");
    assert_eq!(t.scrollback.len(), 0);
    t.feed(b"\x1b[?6h\x1b[1;1HO\x1b[6n");
    assert_eq!(row(&t, 1), "Oow3");
    assert_eq!(reply(&mut t), "\x1b[1;2R");
    t.feed(b"\x1bM");
    assert_eq!(row(&t, 1), "");
    assert_eq!(row(&t, 2), "Oow3");
}

#[test]
fn insert_delete_lines_and_chars() {
    let mut t = term();
    t.feed(b"abcdef\r\nsecond\x1b[1;1H\x1b[L");
    assert_eq!(row(&t, 0), "");
    assert_eq!(row(&t, 1), "abcdef");
    t.feed(b"\x1b[M\x1b[1;3H\x1b[2P");
    assert_eq!(row(&t, 0), "abef");
    t.feed(b"\x1b[2@");
    assert_eq!(row(&t, 0), "ab  ef");
    t.feed(b"\x1b[4hXY\x1b[4l");
    assert_eq!(row(&t, 0), "abXY  ef");
    t.feed(b"\x1b[1;1H\x1b[3X");
    assert_eq!(row(&t, 0), "   Y  ef");
}

#[test]
fn left_right_margins() {
    let mut t = term();
    t.feed(b"\x1b[?69h\x1b[11;20s");
    t.feed(b"\x1b[1;11H0123456789AB");
    assert_eq!(&row(&t, 0)[10..20], "0123456789");
    assert_eq!(&row(&t, 1)[10..12], "AB");
    assert_eq!(row(&t, 1).trim_start().len(), 2);
    t.feed(b"\x1b[?69l");
    t.feed(b"\x1b[3;1H\x1b[s");
    t.feed(b"\x1b[10;10H\x1b[u*");
    assert_eq!(row(&t, 2), "*");
}

#[test]
fn alternate_screen() {
    let mut t = term();
    t.feed(b"main\x1b[?1049h");
    assert!(t.alt_screen);
    assert_eq!(row(&t, 0), "");
    t.feed(b"alt");
    for _ in 0..40 {
        t.feed(b"\r\n");
    }
    assert_eq!(t.scrollback.len(), 0);
    t.feed(b"\x1b[?1049l");
    assert_eq!(row(&t, 0), "main");
    assert_eq!((t.x, t.y), (4, 0));
}

#[test]
fn device_reports() {
    let mut t = term();
    t.feed(b"\x1b[c");
    assert_eq!(reply(&mut t), "\x1b[?1;2c");
    t.feed(b"\x1b[>c\x1b[5n");
    assert_eq!(reply(&mut t), "\x1b[>32;331;0c\x1b[0n");
    t.feed(b"\x1b[?7$p\x1b[?2004$p\x1b[4$p\x1b[?9999$p");
    assert_eq!(reply(&mut t), "\x1b[?7;1$y\x1b[?2004;2$y\x1b[4;2$y\x1b[?9999;0$y");
    t.feed(b"\x1b[18t");
    assert_eq!(reply(&mut t), "\x1b[8;24;80t");
    let mut t = Term::new(&settings(&[("TerminalID", "VT420")]));
    t.feed(b"\x1b[c");
    assert_eq!(reply(&mut t), "\x1b[?64;1;2;6;7;8;9;15;18;19;21c");
}

#[test]
fn decrqss() {
    let mut t = term();
    t.feed(b"\x1b[1;31m\x1bP$qm\x1b\\");
    assert_eq!(reply(&mut t), "\x1bP1$r0;1;31m\x1b\\");
    t.feed(b"\x1b[3;10r\x1bP$qr\x1b\\");
    assert_eq!(reply(&mut t), "\x1bP1$r3;10r\x1b\\");
    t.feed(b"\x1bP$qz\x1b\\");
    assert_eq!(reply(&mut t), "\x1bP0$r\x1b\\");
}

#[test]
fn osc_title_and_stack() {
    let mut t = term();
    t.feed(b"\x1b]0;my title\x07");
    assert_eq!(t.title_remote.as_deref(), Some("my title"));
    assert!(t.events.contains(&Event::TitleChanged));
    assert_eq!(t.display_title(), "my title");
    t.feed(b"\x1b[22;0t\x1b]2;other\x1b\\");
    assert_eq!(t.display_title(), "other");
    t.feed(b"\x1b[23;0t");
    assert_eq!(t.display_title(), "my title");
    let mut t = Term::new(&settings(&[("AcceptTitleChangeRequest", "off")]));
    t.feed(b"\x1b]0;x\x07");
    assert_eq!(t.display_title(), "Hatoba");
    let mut t = Term::new(&settings(&[("AcceptTitleChangeRequest", "ahead")]));
    t.feed(b"\x1b]0;x\x9c");
    assert_eq!(t.display_title(), "x Hatoba");
}

#[test]
fn osc_colours() {
    let mut t = term();
    t.feed(b"\x1b]4;1;rgb:12/34/56\x07\x1b]4;1;?\x07");
    assert_eq!(t.colors.pal[1], Rgb(0x12, 0x34, 0x56));
    assert_eq!(reply(&mut t), "\x1b]4;1;rgb:1212/3434/5656\x07");
    t.feed(b"\x1b]11;#102030\x1b\\\x1b]11;?\x1b\\");
    assert_eq!(t.colors.bg, Rgb(0x10, 0x20, 0x30));
    assert_eq!(reply(&mut t), "\x1b]11;rgb:1010/2020/3030\x1b\\");
    t.feed(b"\x1b]104\x07\x1b]111\x07");
    assert_eq!(t.colors, t.default_colors);
}

#[test]
fn osc52_respects_settings() {
    let mut t = term();
    t.events.clear();
    t.feed(b"\x1b]52;c;aGk=\x07");
    assert!(!t.events.iter().any(|e| matches!(e, Event::ClipboardSet(_))));
    let mut t = Term::new(&settings(&[("ClipboardAccessFromRemote", "write")]));
    t.feed(b"\x1b]52;c;aGk=\x07\x1b]52;c;?\x07");
    assert!(t.events.contains(&Event::ClipboardSet("hi".into())));
    assert!(!t.events.iter().any(|e| matches!(e, Event::ClipboardGet { .. })));
}

#[test]
fn wide_and_combining_characters() {
    let mut t = term();
    t.feed("漢字a".as_bytes());
    let c = &t.lines[0].cells;
    assert_eq!(c[0].c, '漢');
    assert!(c[0].attr & A_WIDE != 0 && c[1].attr & A_PAD != 0);
    assert_eq!(c[4].c, 'a');
    assert_eq!(t.x, 5);
    assert_eq!(row(&t, 0), "漢字a");
    // overwrite half of a wide char
    t.feed(b"\x1b[1;2Hz");
    assert_eq!(row(&t, 0), " z字a");
    let mut t = term();
    t.feed("e\u{301}x".as_bytes());
    assert_eq!(t.x, 2);
    assert_eq!(row(&t, 0), "e\u{301}x");
}

#[test]
fn wide_char_at_right_edge_wraps() {
    let mut t = term();
    t.feed(b"\x1b[1;80H");
    t.feed("漢".as_bytes());
    assert_eq!(t.lines[1].cells[0].c, '漢');
    assert_eq!(t.lines[0].cells[79].c, ' ');
}

#[test]
fn dec_special_graphics_and_shifts() {
    let mut t = term();
    t.feed(b"\x1b(0lqk\x1b(Bx\x0eq\x0fq");
    assert_eq!(row(&t, 0), "┌─┐x─q");
}

#[test]
fn tabs() {
    let mut t = term();
    t.feed(b"a\tb\t\tc");
    assert_eq!((t.lines[0].cells[8].c, t.lines[0].cells[24].c), ('b', 'c'));
    t.feed(b"\r\x1b[3g\x1b[5G\x1bH\r\tX");
    assert_eq!(t.lines[0].cells[4].c, 'X');
    t.feed(b"\r\x1b[2I");
    assert_eq!(t.x, 79);
    t.feed(b"\x1b[Z");
    assert_eq!(t.x, 4);
}

#[test]
fn rep_and_rectangles() {
    let mut t = term();
    t.feed(b"-\x1b[4b");
    assert_eq!(row(&t, 0), "-----");
    t.feed(b"\x1b[42;2;2;3;4$x");
    assert_eq!(row(&t, 1), " ***");
    assert_eq!(row(&t, 2), " ***");
    t.feed(b"\x1b[2;2;3;4;1;5;10;1$v");
    assert_eq!(&row(&t, 4)[9..12], "***");
    t.feed(b"\x1b[2;2;2;3$z");
    assert_eq!(row(&t, 1), "   *");
    t.feed(b"\x1b[2*x\x1b[3;2;3;3;7$r");
    assert!(t.lines[2].cells[1].attr & A_REVERSE != 0);
    assert!(t.lines[2].cells[3].attr & A_REVERSE == 0);
}

#[test]
fn selective_erase() {
    let mut t = term();
    t.feed(b"ab\x1b[1\"qCD\x1b[0\"qef\x1b[1;1H\x1b[?2K");
    assert_eq!(row(&t, 0), "  CD");
}

#[test]
fn save_restore_cursor_and_attrs() {
    let mut t = term();
    t.feed(b"\x1b[5;5H\x1b[1m\x1b7\x1b[H\x1b[0m\x1b8Z");
    assert_eq!((t.y, t.lines[4].cells[4].c), (4, 'Z'));
    assert!(t.lines[4].cells[4].attr & A_BOLD != 0);
}

#[test]
fn mouse_reports() {
    let mut t = term();
    t.win.cell_px = (10, 20);
    assert!(!t.mouse_report(MouseEvent::Down, 0, 15, 25, false, false, false, true));
    t.feed(b"\x1b[?1000h");
    assert!(t.mouse_report(MouseEvent::Down, 0, 15, 25, false, false, false, true));
    assert_eq!(reply(&mut t), "\x1b[M \"\"");
    t.mouse_report(MouseEvent::Up, 0, 15, 25, false, false, false, true);
    assert_eq!(reply(&mut t), "\x1b[M#\"\"");
    t.feed(b"\x1b[?1006h");
    t.mouse_report(MouseEvent::Down, 2, 0, 0, true, false, false, true);
    t.mouse_report(MouseEvent::Up, 2, 0, 0, false, false, false, true);
    t.mouse_report(MouseEvent::Wheel, 1, 0, 0, false, false, false, true);
    assert_eq!(reply(&mut t), "\x1b[<6;1;1M\x1b[<2;1;1m\x1b[<65;1;1M");
    assert!(!t.mouse_report(MouseEvent::Down, 0, 0, 0, false, false, true, true));
    t.feed(b"\x1b[?1004h");
    t.focus_changed(true);
    assert_eq!(reply(&mut t), "\x1b[I");
}

#[test]
fn modes_for_the_keyboard() {
    let mut t = term();
    t.feed(b"\x1b[?1h\x1b=\x1b[?2004h\x1b[20h");
    assert!(t.appl_cursor && t.appl_keypad && t.bracketed_paste && t.lf_mode);
    assert!(t.events.contains(&Event::CrSendCrLf(true)));
    t.feed(b"\x1b[!p");
    assert!(!t.appl_cursor && !t.appl_keypad);
    t.feed(b"\x1bc");
    assert!(!t.bracketed_paste && !t.lf_mode);
}

#[test]
fn resize_keeps_content() {
    let mut t = term();
    for i in 0..24 {
        t.feed(format!("\x1b[{};1HL{i}", i + 1).as_bytes());
    }
    t.resize(80, 10);
    assert_eq!(t.rows, 10);
    assert_eq!(row(&t, 9), "L23");
    assert_eq!(t.scrollback.len(), 14);
    t.resize(100, 24);
    assert_eq!(row(&t, 0), "L0");
    assert_eq!(t.lines[0].cells.len(), 100);
    assert_eq!(t.scrollback.len(), 0);
}

#[test]
fn deccolm_requests_resize() {
    let mut t = term();
    t.feed(b"\x1b[?3h");
    assert!(t.events.contains(&Event::Resize(132, 24)));
    assert_eq!(t.cols, 132);
}

#[test]
fn status_line() {
    let mut t = term();
    t.feed(b"main\x1b[2$~\x1b[1$}status\x1b[0$}!");
    assert!(t.status_shown);
    assert_eq!(t.visible_rows(), 25);
    assert_eq!(row(&t, 24), "status");
    assert_eq!(row(&t, 0), "main!");
    t.feed(b"\x1b[0$~");
    assert_eq!(t.visible_rows(), 24);
}

#[test]
fn cr_receive_modes() {
    let mut t = Term::new(&settings(&[("CRReceive", "CRLF")]));
    t.feed(b"a\rb");
    assert_eq!((row(&t, 0), row(&t, 1)), ("a".into(), "b".into()));
    let mut t = Term::new(&settings(&[("CRReceive", "LF")]));
    t.feed(b"a\nb");
    assert_eq!(row(&t, 1), "b");
    let mut t = Term::new(&settings(&[("CRReceive", "AUTO")]));
    t.feed(b"a\r\nb\nc\rd");
    assert_eq!((row(&t, 1), row(&t, 2), row(&t, 3)), ("b".into(), "c".into(), "d".into()));
}

#[test]
fn zmodem_autostart_stops_feeding() {
    let mut t = Term::new(&settings(&[("ZmodemAuto", "on")]));
    let data = b"rz\r**\x18B00000000000000\r\n";
    let n = t.feed(data);
    assert!(t.events.contains(&Event::ZmodemAutoRecv));
    assert_eq!(n, 9);
    let mut t = term();
    assert_eq!(t.feed(data), data.len());
}

#[test]
fn udk_and_termcap() {
    let mut t = term();
    t.feed(b"\x1bP1;1|17/414243;18/44\x1b\\");
    assert_eq!(t.udk.get(&6).map(|v| v.as_slice()), Some(&b"ABC"[..]));
    assert_eq!(t.udk.get(&7).map(|v| v.as_slice()), Some(&b"D"[..]));
    t.feed(b"\x1bP+q544e\x1b\\");
    assert_eq!(reply(&mut t), "\x1bP1+r544e=787465726D\x1b\\");
}

#[test]
fn tap_collects_text() {
    let mut t = term();
    t.tap_enabled = true;
    t.feed(b"\x1b[1mhi\x1b[0m\r\nyo");
    assert_eq!(t.tap, "hi\r\nyo");
}

#[test]
fn eight_bit_controls() {
    let mut t = Term::new(&settings(&[("KanjiReceive", "ISO8859-1")]));
    t.feed(b"\x9b5;5HX");
    assert_eq!(t.lines[4].cells[4].c, 'X');
    let mut t = term();
    t.feed("\u{9b}3;3HY".as_bytes());
    assert_eq!(t.lines[2].cells[2].c, 'Y');
}

#[test]
fn word_selection() {
    let mut t = term();
    t.feed(b"foo bar-baz qux");
    let (a, b) = t.word_at(Pos { line: 0, col: 5 }, " ", false).unwrap();
    assert_eq!((a.col, b.col), (4, 11));
    let (a, b) = t.word_at(Pos { line: 0, col: 5 }, " -", false).unwrap();
    assert_eq!((a.col, b.col), (4, 7));
}

#[test]
fn garbage_never_panics() {
    let mut t = term();
    let mut seed = 0x1234_5678u32;
    let mut buf = vec![0u8; 4096];
    for round in 0..200 {
        for b in buf.iter_mut() {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let r = (seed >> 16) as u8;
            // bias towards escape sequences
            *b = match r % 16 {
                0 => 0x1B,
                1 => b'[',
                2 => b';',
                3 => b'?',
                4..=6 => b'0' + (r >> 4) % 10,
                7 => b"hlmrstJKHLMP@XABCDSTdGfgbcinpqxvz$\"' !"[(r as usize >> 2) % 38],
                _ => r,
            };
        }
        t.feed(&buf);
        if round % 17 == 0 {
            t.resize(1 + (seed as usize >> 8) % 200, 1 + (seed as usize >> 20) % 70);
        }
        t.events.clear();
        t.reply.clear();
        t.tek_replay.clear();
        assert!(t.x < t.cols && t.y < t.visible_rows());
        assert!(t.lines.iter().all(|l| l.cells.len() == t.cols));
    }
}
