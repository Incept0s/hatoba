//! Setup > Additional settings: the tabbed dialog.

use super::{ok_cancel, Dialog};
use crate::charset::ENCODINGS;
use crate::gui::theme::{c32, Palette};
use crate::gui::widgets as w;
use crate::gui::{App, PickKind};
use crate::i18n::{t, tl};
use crate::settings::{Rgb, Settings, SECTION};
use eframe::egui::{self, Ui, Vec2};

struct AddDlg {
    tab: usize,
    /// Working copy; written back on OK.
    ts: Settings,
    ansi: [Rgb; 16],
    ansi_sel: usize,
    /// Keyboard, TCP/IP, Serial port and General: the Setup dialogs as pages.
    pages: Vec<Box<dyn Dialog>>,
    theme_rev: u64,
}

pub fn open(app: &mut App) {
    open_tab(app, 0);
}

pub fn open_tab(app: &mut App, tab: usize) {
    let ts = app.s.ts.clone();
    let ansi = ts.ansi_colors();
    let mut pages: Vec<Box<dyn Dialog>> = Vec::new();
    for make in [super::setup::keyboard, super::setup::tcpip, super::setup::serial, super::setup::general] {
        make(app);
        if let Some(d) = app.dialogs.pop() {
            pages.push(d);
        }
    }
    app.dialogs.push(Box::new(AddDlg {
        tab,
        ts,
        ansi,
        ansi_sel: 1,
        pages,
        theme_rev: super::themedlg::REVISION.load(std::sync::atomic::Ordering::Relaxed),
    }));
}

fn chk(ui: &mut Ui, p: &Palette, ts: &mut Settings, key: &str, label: String) {
    let mut v = ts.on(key);
    if w::checkbox(ui, p, &mut v, label).changed() {
        ts.set_on(key, v);
    }
}

/// Check box for a setting whose meaning is the opposite of the label.
fn chk_not(ui: &mut Ui, p: &Palette, ts: &mut Settings, key: &str, label: String) {
    let mut v = !ts.on(key);
    if w::checkbox(ui, p, &mut v, label).changed() {
        ts.set_on(key, !v);
    }
}

fn num(ui: &mut Ui, ts: &mut Settings, key: &str, width: f32) {
    let mut s = ts.str(key).to_owned();
    if w::number_field(ui, &mut s, width).changed() {
        ts.set(key, s);
    }
}

fn text(ui: &mut Ui, ts: &mut Settings, key: &str, width: f32) {
    let mut s = ts.str(key).to_owned();
    if w::text_field(ui, &mut s, width).changed() {
        ts.set(key, s);
    }
}

fn choice(ui: &mut Ui, id: &str, ts: &mut Settings, key: &str, values: &[&str], labels: &[String], width: f32) {
    let cur = ts.str(key).to_ascii_lowercase();
    let mut i = values.iter().position(|v| v.eq_ignore_ascii_case(&cur)).unwrap_or(0);
    if w::combo(ui, id, &mut i, labels, width) {
        ts.set(key, values[i]);
    }
}

impl AddDlg {
    fn general(&mut self, ui: &mut Ui, p: &Palette) {
        let ts = &mut self.ts;
        chk(ui, p, ts, "EnableClickableUrl", tl("DLG_TAB_GENERAL_CLICKURL", "&Enable clickable URL"));
        chk(
            ui,
            p,
            ts,
            "DisableAcceleratorSendBreak",
            tl("DLG_TAB_GENERAL_DISABLESENDBREAK", "Disable accelerator &send break"),
        );
        chk(ui, p, ts, "AcceptBroadcast", tl("DLG_TAB_GENERAL_ACCEPTBROADCAST", "Accept &broadcast"));
        ui.horizontal(|ui| {
            ui.label(tl("DLG_TAB_GENERAL_MOUSEWHEEL_SCROLL_LINE", "Mouse &wheel scroll line"));
            num(ui, ts, "MouseWheelScrollLine", 50.0);
        });
        chk(
            ui,
            p,
            ts,
            "AutoScrollOnlyInBottomLine",
            tl("DLG_TAB_GENERAL_AUTOSCROLL_ONLY_IN_BOTTOM_LINE", "A&uto scroll only in bottom line"),
        );
        chk(
            ui,
            p,
            ts,
            "ClearOnResize",
            tl("DLG_TAB_GENERAL_CLEAR_ON_RESIZE", "&Clear display when window resized"),
        );
        chk(
            ui,
            p,
            ts,
            "AutoSuggest",
            "Suggest the rest of the command line from earlier input (Right arrow or End accepts)".into(),
        );
        chk(ui, p, ts, "ConfirmDisconnect", "Confirm before disconnecting".into());
        chk(ui, p, ts, "HostDialogOnStartup", "Show the New connection dialog on startup".into());
        w::group(ui, p, &t("DLG_TAB_GENERAL_TITLEFMT_GROUP", "Title format"), |ui| {
            let mut fmt = ts.int("TitleFormat");
            let mut bit = |ui: &mut Ui, mask: i64, label: String| {
                let mut v = fmt & mask != 0;
                if w::checkbox(ui, p, &mut v, label).changed() {
                    fmt = if v { fmt | mask } else { fmt & !mask };
                }
            };
            bit(ui, 4, tl("DLG_TAB_GENERAL_TITLEFMT_DISPHOSTNAME", "&Display host/port name"));
            bit(ui, 1, tl("DLG_TAB_GENERAL_TITLEFMT_DISPVTTEK", "Display &VT/TEK"));
            bit(ui, 8, tl("DLG_TAB_GENERAL_TITLEFMT_SWAPHOSTTITLE", "Swap hostname and &title position"));
            bit(ui, 16, tl("DLG_TAB_GENERAL_TITLEFMT_DISPTCPPORT", "Display tcp &port number"));
            bit(ui, 32, tl("DLG_TAB_GENERAL_TITLEFMT_DISPSERIALSPEED", "Display se&rial port speed"));
            ts.set_int("TitleFormat", fmt);
        });
    }

    fn sequence(&mut self, ui: &mut Ui, p: &Palette) {
        let ts = &mut self.ts;
        chk(
            ui,
            p,
            ts,
            "MouseEventTracking",
            tl("DLG_TAB_SEQUENCE_ACCEPT_MOUSE_EVENT_TRACKING", "Accept &mouse event tracking request"),
        );
        chk(
            ui,
            p,
            ts,
            "DisableMouseTrackingByCtrl",
            tl(
                "DLG_TAB_SEQUENCE_DISABLE_MOUSE_TRACKING_CTRL",
                "&Disable mouse event tracking when Control is pressed",
            ),
        );
        let lw = 250.0;
        w::row(
            ui,
            &tl("DLG_TAB_SEQUENCE_ACCEPT_TITLE_CHANGING", "Accept window &title change request"),
            lw,
            |ui| {
                let labels = vec![
                    t("DLG_TAB_SEQUENCE_ACCEPT_TITLE_CHANGING_OFF", "off"),
                    t("DLG_TAB_SEQUENCE_ACCEPT_TITLE_CHANGING_OVERWRITE", "overwrite"),
                    t("DLG_TAB_SEQUENCE_ACCEPT_TITLE_CHANGING_AHEAD", "ahead"),
                    t("DLG_TAB_SEQUENCE_ACCEPT_TITLE_CHANGING_LAST", "last"),
                ];
                choice(
                    ui,
                    "seq-title",
                    ts,
                    "AcceptTitleChangeRequest",
                    &["off", "overwrite", "ahead", "last"],
                    &labels,
                    120.0,
                );
            },
        );
        chk(ui, p, ts, "CursorCtrlSequence", tl("DLG_TAB_SEQUENCE_CURSOR_CTRL", "&Cursor control sequence"));
        chk(ui, p, ts, "WindowCtrlSequence", tl("DLG_TAB_SEQUENCE_WINDOW_CTRL", "&Window control sequence"));
        chk(ui, p, ts, "WindowReportSequence", tl("DLG_TAB_SEQUENCE_WINDOW_REPORT", "Window &report sequence"));
        w::row(ui, &tl("DLG_TAB_SEQUENCE_TITLE_REPORT", "Window t&itle report"), lw, |ui| {
            let labels = vec![
                t("DLG_TAB_SEQUENCE_TITLE_REPORT_IGNORE", "ignore"),
                t("DLG_TAB_SEQUENCE_TITLE_REPORT_ACCEPT", "accept"),
                t("DLG_TAB_SEQUENCE_TITLE_REPORT_EMPTY", "empty"),
            ];
            choice(ui, "seq-trep", ts, "TitleReportSequence", &["ignore", "accept", "empty"], &labels, 120.0);
        });
        w::row(
            ui,
            &tl("DLG_TAB_SEQUENCE_CLIPBOARD_ACCESS", "C&lipboard access from remote"),
            lw,
            |ui| {
                let labels = vec![
                    t("DLG_TAB_SEQUENCE_CLIPBOARD_ACCESS_OFF", "off"),
                    t("DLG_TAB_SEQUENCE_CLIPBOARD_ACCESS_ON", "read/write"),
                    t("DLG_TAB_SEQUENCE_CLIPBOARD_ACCESS_READ", "read only"),
                    t("DLG_TAB_SEQUENCE_CLIPBOARD_ACCESS_WRITE", "write only"),
                ];
                choice(
                    ui,
                    "seq-cb",
                    ts,
                    "ClipboardAccessFromRemote",
                    &["off", "on", "read", "write"],
                    &labels,
                    120.0,
                );
            },
        );
        chk(
            ui,
            p,
            ts,
            "NotifyClipboardAccess",
            tl("DLG_TAB_SEQUENCE_CLIPBOARD_NOTIFY", "&Notify clipboard access from remote"),
        );
        chk(
            ui,
            p,
            ts,
            "ClearScrollBufferFromRemote",
            tl("DLG_TAB_SEQUENCE_ACCEPT_CLEAR_SBUFF", "Accept clearing &scroll buffer from remote"),
        );
        chk_not(
            ui,
            p,
            ts,
            "PrinterCtrlSequence",
            tl("DLG_TAB_SEQUENCE_PRINT_START", "D&isable print start sequence"),
        );
        chk(ui, p, ts, "AlternateScreenBuffer", "Alternate screen buffer".into());
        chk(ui, p, ts, "BracketedSupport", "Bracketed paste mode".into());
        w::row(ui, &tl("DLG_TAB_SEQUENCE_BEEP_LABEL", "&Beep"), lw, |ui| {
            let labels = vec![
                t("DLG_TAB_SEQUENCE_BEEP_DISABLE", "disable"),
                t("DLG_TAB_SEQUENCE_BEEP_SOUND", "sound"),
                t("DLG_TAB_SEQUENCE_BEEP_VISUALBELL", "visualbell"),
            ];
            choice(ui, "seq-beep", ts, "Beep", &["off", "on", "visual"], &labels, 120.0);
        });
    }

    fn copy_paste(&mut self, ui: &mut Ui, p: &Palette, app: &mut App) {
        let ts = &mut self.ts;
        chk(
            ui,
            p,
            ts,
            "EnableContinuedLineCopy",
            tl("DLG_TAB_COPYPASTE_CONTINUE", "Enable continued &line copy"),
        );
        chk(
            ui,
            p,
            ts,
            "DisablePasteMouseRButton",
            tl("DLG_TAB_COPYPASTE_MOUSEPASTE", "&Disable mouse R button paste"),
        );
        chk(
            ui,
            p,
            ts,
            "ConfirmPasteMouseRButton",
            tl("DLG_TAB_COPYPASTE_CONFIRMPASTE", "&Confirm mouse R button paste"),
        );
        chk(
            ui,
            p,
            ts,
            "DisablePasteMouseMButton",
            tl("DLG_TAB_COPYPASTE_MOUSEPASTEM", "Disable mouse &M button paste"),
        );
        chk(
            ui,
            p,
            ts,
            "SelectOnlyByLButton",
            tl("DLG_TAB_COPYPASTE_SELECTLBUTTON", "Select &only by L button"),
        );
        chk(
            ui,
            p,
            ts,
            "TrimTrailingNLonPaste",
            tl("DLG_TAB_COPYPASTE_TRIM_TRAILING_NL", "&Trim trailing new line character when pasting"),
        );
        chk(
            ui,
            p,
            ts,
            "ConfirmChangePaste",
            tl("DLG_TAB_COPYPASTE_CONFIRM_CHANGE_PASTE", "Confirm change &paste"),
        );
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.label(tl("DLG_TAB_COPYPASTE_STRINGFILE", "&String file"));
            text(ui, ts, "ConfirmChangePasteStringFile", 260.0);
            if w::small_button(ui, "...").clicked() {
                app.pick(PickKind::Open, "String file", None, None, &[("txt", &["txt"])], |app, path| {
                    for d in app.dialogs.iter_mut() {
                        if let Some(x) = d.as_any().downcast_mut::<AddDlg>() {
                            x.ts.set("ConfirmChangePasteStringFile", path.to_string_lossy());
                        }
                    }
                });
            }
        });
        ui.horizontal(|ui| {
            ui.label(tl("DLG_TAB_COPYPASTE_DELIMITER", "Del&imiter characters"));
            text(ui, ts, "DelimList", 260.0);
        });
        ui.horizontal(|ui| {
            ui.label(tl("DLG_TAB_COPYPASTE_PASTEDELAY", "P&aste delay per line"));
            num(ui, ts, "PasteDelayPerLine", 60.0);
            ui.label(t("DLG_TAB_COPYPASTE_PASTEDELAY2", "ms"));
        });
        chk(
            ui,
            p,
            ts,
            "SelectOnActivate",
            tl(
                "DLG_TAB_COPYPASTE_SELECT_ON_ACTIVATE",
                "Ena&bling text selection when the window is activated by mouse",
            ),
        );
        chk(
            ui,
            p,
            ts,
            "AutoTextCopy",
            "Copy to the clipboard when text is selected".into(),
        );
    }

    fn visual(&mut self, ui: &mut Ui, p: &Palette) {
        let ts = &mut self.ts;
        w::group(ui, p, &t("DLG_TAB_VISUAL_ALPHA", "Window Opacity"), |ui| {
            for (key, label) in [
                ("AlphaBlendActive", tl("DLG_TAB_VISUAL_ALPHA_ACTIVE", "&Active")),
                ("AlphaBlend", tl("DLG_TAB_VISUAL_ALPHA_INACTIVE", "Ina&ctive")),
            ] {
                ui.horizontal(|ui| {
                    w::field_label(ui, &label, 70.0);
                    let mut v = ts.int(key).clamp(0, 255);
                    if ui.add(egui::Slider::new(&mut v, 20..=255)).changed() {
                        ts.set_int(key, v);
                    }
                    ui.label(w::dim(format!("{:.0} %", v as f32 * 100.0 / 255.0), p));
                });
            }
        });
        w::row(ui, &tl("DLG_TAB_VISUAL_MOUSE", "&Mouse cursor"), 110.0, |ui| {
            let labels: Vec<String> = ["ARROW", "IBEAM", "CROSS", "HAND"].iter().map(|s| s.to_string()).collect();
            choice(ui, "vis-cursor", ts, "MouseCursor", &["ARROW", "IBEAM", "CROSS", "HAND"], &labels, 110.0);
        });
        ui.columns(2, |c| {
            let ui = &mut c[0];
            chk(ui, p, ts, "EnableBoldAttrColor", tl("DLG_TAB_VISUAL_BOLD_COLOR", "Enable B&old attribute color"));
            chk(ui, p, ts, "EnableBlinkAttrColor", tl("DLG_TAB_VISUAL_BLINK", "Enable B&link attribute color"));
            chk(
                ui,
                p,
                ts,
                "EnableReverseAttrColor",
                tl("DLG_TAB_VISUAL_REVERSE", "Enable Re&verse attribute color"),
            );
            chk(ui, p, ts, "UnderlineAttrColor", tl("DLG_TAB_VISUAL_UNDERLINE_COLOR", "Enable Underline attribute color"));
            chk(ui, p, ts, "EnableURLColor", tl("DLG_TAB_VISUAL_URL_COLOR", "Enable &URL attribute color"));
            let ui = &mut c[1];
            chk(ui, p, ts, "EnableBold", tl("DLG_TAB_VISUAL_BOLD_FONT", "Enable B&old attribute font"));
            chk(ui, p, ts, "UnderlineAttrFont", tl("DLG_TAB_VISUAL_UNDERLINE_FONT", "Enable Underline attribute font"));
            chk(ui, p, ts, "URLUnderline", tl("DLG_TAB_VISUAL_URL_FONT", "Enable &URL attribute font"));
            chk(ui, p, ts, "EnableANSIColor", tl("DLG_TAB_VISUAL_ANSI", "Enable A&NSI color"));
            chk(ui, p, ts, "NonblinkingCursor", "Non-blinking cursor".into());
        });
        w::group(ui, p, &tl("DLG_TAB_VISUAL_ANSICOLOR", "AN&SI color"), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for i in 0..16 {
                    if w::swatch(ui, p, c32(self.ansi[i]), Vec2::new(24.0, 24.0), i == self.ansi_sel).clicked() {
                        self.ansi_sel = i;
                    }
                }
            });
            let c = &mut self.ansi[self.ansi_sel];
            ui.horizontal(|ui| {
                for (label, v) in [
                    (tl("DLG_TAB_VISUAL_RED", "&Red"), &mut c.0),
                    (tl("DLG_TAB_VISUAL_GREEN", "&Green"), &mut c.1),
                    (tl("DLG_TAB_VISUAL_BLUE", "&Blue"), &mut c.2),
                ] {
                    ui.label(label);
                    let mut x = *v as i32;
                    ui.add(egui::DragValue::new(&mut x).range(0..=255));
                    *v = x as u8;
                }
                ui.label(w::dim(format!("colour {}", self.ansi_sel), p));
            });
        });
        let ts = &mut self.ts;
        chk(
            ui,
            p,
            ts,
            "ClassicLook",
            "Original look (desktop window frame, grey menus and dialogs)".into(),
        );
        let mut round = !ts.on("WindowCornerDontround");
        if w::checkbox(ui, p, &mut round, "Rounded window corners").changed() {
            ts.set_on("WindowCornerDontround", !round);
        }
    }

    fn log(&mut self, ui: &mut Ui, p: &Palette, app: &mut App) {
        let ts = &mut self.ts;
        w::group(ui, p, &t("DLG_TAB_LOG_EDITOR", "View log editor"), |ui| {
            w::row(ui, "Program", 110.0, |ui| {
                text(ui, ts, "ViewlogEditor", 330.0);
            });
            w::row(ui, &tl("DLG_TAB_LOG_EDITOR_ARG", "a&rgs"), 110.0, |ui| {
                text(ui, ts, "ViewlogEditorArg", 330.0);
            });
        });
        ui.label(tl("DLG_TAB_LOG_FILENAME", "Default log &file name(strftime format)"));
        text(ui, ts, "LogDefaultName", 440.0);
        ui.label(w::dim("&h host name, &p port, &u user name", p));
        ui.label(tl("DLG_TAB_LOG_FILEPATH", "Default log &save folder"));
        ui.horizontal(|ui| {
            text(ui, ts, "LogDefaultPath", 440.0);
            if w::small_button(ui, "...").clicked() {
                app.pick(
                    PickKind::Folder,
                    &t("FILEDLG_SELECT_LOGDIR_TITLE", "Select log folder"),
                    None,
                    None,
                    &[],
                    |app, path| {
                        for d in app.dialogs.iter_mut() {
                            if let Some(x) = d.as_any().downcast_mut::<AddDlg>() {
                                x.ts.set("LogDefaultPath", path.to_string_lossy());
                            }
                        }
                    },
                );
            }
        });
        chk(ui, p, ts, "LogAutoStart", tl("DLG_TAB_LOG_AUTOSTART", "A&uto start logging"));
        w::group(ui, p, &tl("DLG_TAB_LOG_ROTATE", "&Log Rotate"), |ui| {
            let mut on = ts.int("LogRotate") == 1;
            if w::checkbox(ui, p, &mut on, tl("DLG_TAB_LOG_ROTATE", "&Log Rotate")).changed() {
                ts.set_int("LogRotate", on as i64);
            }
            ui.add_enabled_ui(on, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tl("DLG_TAB_LOG_ROTATE_SIZE_TEXT", "S&ize"));
                    num(ui, ts, "LogRotateSize", 80.0);
                    let labels: Vec<String> = ["Byte", "KB", "MB"].iter().map(|s| s.to_string()).collect();
                    choice(ui, "rot-unit", ts, "LogRotateSizeType", &["0", "1", "2"], &labels, 70.0);
                    ui.add_space(10.0);
                    ui.label(tl("DLG_TAB_LOG_ROTATESTEP", "&Rotate"));
                    num(ui, ts, "LogRotateStep", 50.0);
                });
            });
        });
        ui.horizontal(|ui| {
            ui.label("Timestamp format");
            text(ui, ts, "LogTimestampFormat", 250.0);
        });
    }

    fn encoding(&mut self, ui: &mut Ui, p: &Palette) {
        let ts = &mut self.ts;
        let values: Vec<&str> = ENCODINGS.iter().map(|e| e.0).collect();
        let labels: Vec<String> = ENCODINGS.iter().map(|e| e.1.to_owned()).collect();
        let lw = 150.0;
        w::row(ui, &tl("DLG_TERM_KANJI", "Encoding (r&eceive)"), lw, |ui| {
            choice(ui, "enc-recv", ts, "KanjiReceive", &values, &labels, 300.0);
        });
        w::row(ui, &tl("DLG_TERM_KANJISEND", "Encoding (tra&nsmit)"), lw, |ui| {
            choice(ui, "enc-send", ts, "KanjiSend", &values, &labels, 300.0);
        });
        let jis = ts.str("KanjiReceive").eq_ignore_ascii_case("JIS") || ts.str("KanjiSend").eq_ignore_ascii_case("JIS");
        ui.add_enabled_ui(jis, |ui| {
            ui.horizontal(|ui| {
                ui.label(tl("DLG_TERM_KANA", "Hal&f-width kana"));
                let l: Vec<String> = ["8 bit", "7 bit"].iter().map(|s| s.to_string()).collect();
                choice(ui, "kana-r", ts, "KatakanaReceive", &["8", "7"], &l, 70.0);
                ui.label(tl("DLG_TERM_KANASEND", "Half-wi&dth kana"));
                choice(ui, "kana-s", ts, "KatakanaSend", &["8", "7"], &l, 70.0);
            });
            ui.horizontal(|ui| {
                ui.label(tl("DLG_TERM_KIN", "Kanji-i&n:"));
                let l: Vec<String> = ["^[$@", "^[$B"].iter().map(|s| s.to_string()).collect();
                choice(ui, "kin", ts, "KanjiIn", &["@", "B"], &l, 80.0);
                ui.label(tl("DLG_TERM_KOUT", "Kanji-&out:"));
                let l: Vec<String> = ["^[(B", "^[(J"].iter().map(|s| s.to_string()).collect();
                choice(ui, "kout", ts, "KanjiOut", &["B", "J"], &l, 80.0);
            });
        });
        w::group(ui, p, "Unicode", |ui| {
            ui.horizontal(|ui| {
                ui.label("Ambiguous character width");
                let l: Vec<String> = ["1 cell", "2 cells"].iter().map(|s| s.to_string()).collect();
                choice(ui, "amb", ts, "UnicodeAmbiguousWidth", &["1", "2"], &l, 90.0);
            });
            ui.horizontal(|ui| {
                chk(ui, p, ts, "UnicodeEmojiOverride", "Override emoji width".into());
                let l: Vec<String> = ["1 cell", "2 cells"].iter().map(|s| s.to_string()).collect();
                choice(ui, "emoji-w", ts, "UnicodeEmojiWidth", &["1", "2"], &l, 90.0);
            });
            let mut ov = ts.on_in("UnicodeOverrideCharWidth", "Enable");
            if w::checkbox(
                ui,
                p,
                &mut ov,
                t("DLG_ENCODING_CHAR_WIDTH_PER_CHAR", "Override character width per character"),
            )
            .changed()
            {
                ts.set_in("UnicodeOverrideCharWidth", "Enable", if ov { "on" } else { "off" });
            }
        });
        w::group(ui, p, "DEC Special Graphics", |ui| {
            let mut dir = ts.int("DecSpMappingDir").clamp(0, 2);
            let before = dir;
            w::radio(
                ui,
                p,
                &mut dir,
                0,
                t("DLG_CODING_DECSP_UNICODE_TO_DEC", "Mapping Unicode to DEC Special Graphics"),
            );
            ui.indent("decsp", |ui| {
                ui.add_enabled_ui(dir == 0, |ui| {
                    let mut m = ts.int("UnicodeToDecSpMapping");
                    for (mask, label) in [
                        (
                            1,
                            t("DLG_CODING_UNICODE_TO_DEC_BOXDRAWING", "Box-drawing character (U+2500-U+257F)"),
                        ),
                        (
                            2,
                            t("DLG_CODING_UNICODE_TO_DEC_PUNCTUATION", "Punctuation, Block Elements, Shade"),
                        ),
                        (
                            4,
                            t("DLG_CODING_UNICODE_TO_DEC_MIDDLEDOT", "Middle dots (U+00B7,U+2024,U+2219)"),
                        ),
                    ] {
                        let mut v = m & mask != 0;
                        if w::checkbox(ui, p, &mut v, label).changed() {
                            m = if v { m | mask } else { m & !mask };
                        }
                    }
                    ts.set_int("UnicodeToDecSpMapping", m);
                });
            });
            w::radio(
                ui,
                p,
                &mut dir,
                1,
                t("DLG_CODING_DECSP_DEC_TO_UNICODE", "Mapping DEC Special Graphics to Unicode"),
            );
            w::radio(ui, p, &mut dir, 2, t("DLG_CODING_DECSP_DO_NOT_MAP", "Do not mapping"));
            if dir != before {
                ts.set_int("DecSpMappingDir", dir);
            }
        });
    }

    fn font(&mut self, ui: &mut Ui, p: &Palette, app: &mut App) {
        let ts = &mut self.ts;
        for (key, label) in [
            ("VTFont", tl("DLG_TAB_FONT_VTWINFONT", "&VTWindow Font")),
            ("DlgFont", tl("DLG_TAB_FONT_DLGFONT", "&Dialog Font")),
            ("TEKFont", t("DLG_TAB_FONT_TEKFONT", "TEK Font")),
        ] {
            w::row(ui, &label, 130.0, |ui| {
                let cur = ts.str(key).to_owned();
                ui.label(if cur.is_empty() { "(default)".to_owned() } else { cur });
                if w::small_button(ui, &tl("DLG_TAB_FONT_BTN_DEFAULT", "D&efault")).clicked() {
                    ts.set(key, "");
                }
            });
        }
        ui.label(w::dim(
            "The fonts are chosen with Setup > Font; for the dialog font enter a family name below.",
            p,
        ));
        w::row(ui, "Dialog font family", 130.0, |ui| {
            let mut name = ts.font("DlgFont").map(|f| f.name).unwrap_or_default();
            if w::text_field(ui, &mut name, 240.0).changed() {
                ts.set("DlgFont", if name.trim().is_empty() { String::new() } else { format!("{},0,-13,1", name.trim()) });
            }
        });
        w::group(ui, p, &t("DLG_TAB_FONT_CHARACTER_SPACE", "character space"), |ui| {
            let mut v = ts.ints("VTFontSpace");
            v.resize(4, 0);
            ui.horizontal(|ui| {
                for (i, label) in ["left", "right", "top", "bottom"].iter().enumerate() {
                    ui.label(*label);
                    let mut x = v[i] as i32;
                    ui.add(egui::DragValue::new(&mut x).range(-5..=20));
                    v[i] = x as i64;
                }
            });
            ts.set_ints("VTFontSpace", &v);
        });
        let _ = app;
    }

    fn theme(&mut self, ui: &mut Ui, p: &Palette, app: &mut App) {
        let ts = &mut self.ts;
        ui.label("Background image and colour theme at startup");
        let mut mode = ts.int_in("BG", "BGEnable").clamp(0, 2);
        let before = mode;
        w::radio(ui, p, &mut mode, 0, t("DLG_TAB_VISUAL_THEME_STARTUP_NO_USE", "no use"));
        w::radio(ui, p, &mut mode, 1, t("DLG_TAB_VISUAL_THEME_STARTUP_FIXED_THEME", "fixed theme file"));
        w::radio(ui, p, &mut mode, 2, t("DLG_TAB_VISUAL_THEME_STARTUP_RANDOM_THEME", "random theme file"));
        if mode != before {
            ts.set_in("BG", "BGEnable", mode.to_string());
        }
        ui.horizontal(|ui| {
            ui.label("Theme file");
            let mut f = ts.get("BG", "BGThemeFile").to_owned();
            if w::text_field(ui, &mut f, 330.0).changed() {
                ts.set_in("BG", "BGThemeFile", f);
            }
            if w::small_button(ui, "...").clicked() {
                let dir = crate::settings::data_dir().join("theme");
                app.pick(
                    PickKind::Open,
                    "Theme file",
                    Some(dir),
                    None,
                    &[("theme files (*.ini)", &["ini", "INI"])],
                    |app, path| {
                        for d in app.dialogs.iter_mut() {
                            if let Some(x) = d.as_any().downcast_mut::<AddDlg>() {
                                x.ts.set_in("BG", "BGThemeFile", path.to_string_lossy());
                                if x.ts.int_in("BG", "BGEnable") == 0 {
                                    x.ts.set_in("BG", "BGEnable", "1");
                                }
                            }
                        }
                    },
                );
            }
        });
        ui.add_space(6.0);
        ui.label("Colour themes");
        let dir = crate::settings::data_dir().join("theme/color");
        let mut themes: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|x| x.extension().is_some_and(|e| e.eq_ignore_ascii_case("ini")))
                    .collect()
            })
            .unwrap_or_default();
        themes.sort();
        w::list_frame(ui, p, "theme-list", 150.0, |ui| {
            for th in &themes {
                let name = th.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                if w::list_item(ui, p, false, &name).clicked() {
                    crate::bgtheme::apply_color_theme(&mut self.ts, th);
                    self.ansi = self.ts.ansi_colors();
                }
            }
        });
        ui.label(w::dim("Click a theme to load its colours into this dialog; OK applies them.", p));
        if w::button(ui, "Theme editor...").clicked() {
            super::themedlg::open(app);
        }
    }

    fn mouse(&mut self, ui: &mut Ui, p: &Palette) {
        let ts = &mut self.ts;
        chk(ui, p, ts, "EnableClickableUrl", tl("DLG_TAB_GENERAL_CLICKURL", "&Enable clickable URL"));
        ui.horizontal(|ui| {
            ui.label(tl("DLG_TAB_GENERAL_MOUSEWHEEL_SCROLL_LINE", "Mouse &wheel scroll line"));
            num(ui, ts, "MouseWheelScrollLine", 50.0);
        });
        chk(ui, p, ts, "MouseEventTracking", tl("DLG_TAB_SEQUENCE_ACCEPT_MOUSE_EVENT_TRACKING", "Accept &mouse event tracking request"));
        chk(
            ui,
            p,
            ts,
            "DisableMouseTrackingByCtrl",
            tl("DLG_TAB_SEQUENCE_DISABLE_MOUSE_TRACKING_CTRL", "&Disable mouse event tracking when Control is pressed"),
        );
        chk(ui, p, ts, "DisableWheelToCursorByCtrl", "Disable wheel to cursor keys when Control is pressed".into());
        chk(ui, p, ts, "TranslateWheelToCursor", "Translate wheel to cursor keys in the alternate screen".into());
        chk(ui, p, ts, "SelectOnlyByLButton", tl("DLG_TAB_COPYPASTE_SELECTLBUTTON", "Select &only by L button"));
        chk(ui, p, ts, "DisablePasteMouseRButton", tl("DLG_TAB_COPYPASTE_MOUSEPASTE", "&Disable mouse R button paste"));
        chk(ui, p, ts, "DisablePasteMouseMButton", tl("DLG_TAB_COPYPASTE_MOUSEPASTEM", "Disable mouse &M button paste"));
    }

    /// The Cygwin page: on Linux and macOS the local shell.
    fn shell(&mut self, ui: &mut Ui, p: &Palette) {
        let ts = &mut self.ts;
        ui.label("The \"Cygwin connection\" of Windows is a local shell here (File > Local shell, /SHELL).");
        w::row(ui, "Shell command", 130.0, |ui| {
            text(ui, ts, "LocalShell", 300.0);
        });
        ui.label(w::dim(format!("Empty: your login shell ({}).", crate::comm::pty::default_shell()), p));
        ui.label(w::dim("It is started as a login shell; TERM is the terminal type of Setup > TCP/IP.", p));
        chk(ui, p, ts, "AcceleratorCygwinConnection", "Alt+G opens a local shell".into());
    }

    fn debug(&mut self, ui: &mut Ui, p: &Palette, app: &mut App) {
        let ts = &mut self.ts;
        chk(ui, p, ts, "CodePopupEnable", "Enable character info popup".into());
        let keys: Vec<String> = ["Ctrl", "Shift", "Alt"].iter().map(|s| s.to_string()).collect();
        w::row(ui, "1st Key", 80.0, |ui| {
            choice(ui, "dbg-k1", ts, "CodePopupKey1", &["ctrl", "shift", "alt"], &keys, 100.0);
        });
        w::row(ui, "2nd Key", 80.0, |ui| {
            choice(ui, "dbg-k2", ts, "CodePopupKey2", &["ctrl", "shift", "alt"], &keys, 100.0);
        });
        ui.label(w::dim("Hold both keys and point at a character to see its code point and attributes.", p));
        chk(ui, p, ts, "Debug", "Debug mode (Shift+Esc cycles the display of received bytes)".into());
        if w::button(ui, "Dump").clicked() {
            let path = app.s.ts.log_default_dir().join(crate::util::strftime("hatoba-dump-%Y%m%d-%H%M%S.txt", false));
            let term = &app.s.term;
            let mut out = String::new();
            for i in 0..term.total_lines() {
                if let Some(l) = term.line(i) {
                    out.push_str(&format!("{i:6}: "));
                    for c in &l.cells {
                        out.push_str(&format!("U+{:04X}/{:02x}/{:x}/{:x} ", c.c as u32, c.attr, c.fg, c.bg));
                    }
                    out.push('\n');
                }
            }
            let _ = std::fs::create_dir_all(path.parent().unwrap_or(std::path::Path::new(".")));
            match std::fs::write(&path, out) {
                Ok(()) => app.notice_box(&format!("Screen buffer written to\n{}", path.display())),
                Err(e) => app.error_box(&format!("{}: {e}", path.display())),
            }
        }
        ui.label(w::dim("Messages of the program go to its standard error (run it from a terminal to see them).", p));
    }

    fn tek_font(&mut self, ui: &mut Ui, p: &Palette, app: &mut App) {
        // the font dialog stores the choice in the running settings
        let live = app.s.ts.str("TEKFont").to_owned();
        if live != self.ts.str("TEKFont") {
            self.ts.set("TEKFont", live);
        }
        let ts = &mut self.ts;
        w::row(ui, &t("DLG_TAB_FONT_TEKFONT", "TEK Font"), 100.0, |ui| {
            let cur = ts.font("TEKFont").map(|f| format!("{}, {} px", f.name, f.size)).unwrap_or_else(|| "(terminal font)".into());
            ui.label(cur);
        });
        ui.horizontal(|ui| {
            if w::button(ui, &tl("DLG_TAB_FONT_BTN_SELECT", "&Select...")).clicked() {
                super::setup::font_for(app, true);
            }
            if w::button(ui, &tl("DLG_TAB_FONT_BTN_DEFAULT", "D&efault")).clicked() {
                ts.set("TEKFont", "");
                app.s.ts.set("TEKFont", "");
            }
        });
        ui.label(w::dim("The font dialog has a switch to list proportional fonts as well.", p));
    }

    fn plugin(&mut self, ui: &mut Ui, p: &Palette) {
        ui.label("The plugins of the Windows distribution are part of the program:");
        w::list_frame(ui, p, "plugins", 300.0, |ui| {
            for (name, what) in [
                ("TTSSH", "SSH2 connections, port forwarding, SCP, key generator"),
                ("TTProxy", "HTTP, SOCKS and Telnet proxies (Setup > Proxy)"),
                ("TTXttyrec / TTXttyplay", "record and replay sessions (File menu)"),
                ("TTXKanjiMenu", "encoding menu"),
                ("TTXAlwaysOnTop", "Control > Always on top"),
                ("TTXResizeMenu", "[Resize Menu] entries in the INI file"),
                ("TTXChangeFontSize", "[Change Font Size] entries in the INI file"),
                ("TTXRecurringCommand", "Control > Recurring command"),
                ("TTXViewMode", "Control > View mode"),
                ("TTXAdditionalTitle", "[AdditionalTitle] in the INI file"),
                ("TTXCopyIniFile / TTXCommandLineOpt / TTXFixedWinSize", "covered by the command line options and the settings"),
            ] {
                w::list_item(ui, p, false, &format!("{name}  —  {what}"));
            }
        });
        ui.label(w::dim("TTX plugin DLLs are Windows binaries and cannot be loaded.", p));
    }
}

impl Dialog for AddDlg {
    crate::dialog_any!();

    fn id(&self) -> &'static str {
        "additional"
    }

    fn title(&self) -> String {
        t("DLG_TABSHEET_TITLE", "Hatoba: Additional settings")
    }

    fn size(&self) -> Vec2 {
        Vec2::new(680.0, 700.0)
    }

    fn ui(&mut self, ui: &mut Ui, app: &mut App) -> bool {
        let p = app.palette;
        // colours edited in the theme editor
        let rev = super::themedlg::REVISION.load(std::sync::atomic::Ordering::Relaxed);
        if rev != self.theme_rev {
            self.theme_rev = rev;
            for key in super::themedlg::COLOR_KEYS {
                let v = app.s.ts.str(key).to_owned();
                self.ts.set(key, v);
            }
            self.ansi = self.ts.ansi_colors();
        }
        let titles = vec![
            t("DLG_TABSHEET_TITLE_GENERAL", "General"),
            t("DLG_TABSHEET_TITLE_SEQUENCE", "Control Sequence"),
            t("DLG_TABSHEET_TITLE_COPYPASTE", "Copy and Paste"),
            t("DLG_TABSHEET_TITLE_VISUAL", "Visual"),
            t("DLG_TABSHEET_TITLE_LOG", "Log"),
            t("DLG_TABSHEET_TITLE_ENCODING", "Encoding"),
            t("DLG_TABSHEET_TITLE_FONT", "Font"),
            t("DLG_TABSHEET_TITLE_THEME", "Theme"),
            t("DLG_KEYB_TITLE", "Keyboard"),
            t("DLG_TABSHEET_TITLE_MOUSE", "Mouse"),
            t("DLG_TCPIP_TITLE", "TCP/IP"),
            t("DLG_SERIAL_TITLE", "Serial port"),
            t("DLG_TABSHEET_TITLE_UI", "UI"),
            t("DLG_TABSHEET_TITLE_FONT_TEK", "Font(TEK)"),
            "Local shell (Cygwin)".to_owned(),
            t("DLG_TABSHEET_TITLE_PLUGIN", "Plugin"),
            t("DLG_TABSHEET_TITLE_DEBUG", "Debug"),
        ];
        w::tabs(ui, &p, &mut self.tab, &titles);
        ui.add_space(4.0);
        let h = ui.available_height() - 48.0;
        egui::ScrollArea::vertical()
            .max_height(h)
            .min_scrolled_height(h)
            .auto_shrink([false, false])
            .show(ui, |ui| match self.tab {
                0 => self.general(ui, &p),
                1 => self.sequence(ui, &p),
                2 => self.copy_paste(ui, &p, app),
                3 => self.visual(ui, &p),
                4 => self.log(ui, &p, app),
                5 => self.encoding(ui, &p),
                6 => self.font(ui, &p, app),
                7 => self.theme(ui, &p, app),
                8 => super::embedded(self.pages[0].as_mut(), ui, app, false),
                9 => self.mouse(ui, &p),
                10 => super::embedded(self.pages[1].as_mut(), ui, app, false),
                11 => super::embedded(self.pages[2].as_mut(), ui, app, false),
                12 => super::embedded(self.pages[3].as_mut(), ui, app, false),
                13 => self.tek_font(ui, &p, app),
                14 => self.shell(ui, &p),
                15 => self.plugin(ui, &p),
                _ => self.debug(ui, &p, app),
            });
        let (ok, cancel) = ok_cancel(ui, &p, true, Some("menu/setup-additional.html"), app);
        if ok {
            self.ts.set_ansi_colors(&self.ansi);
            let _ = SECTION;
            app.s.ts = self.ts.clone();
            // the embedded Setup pages store their values on top
            for page in self.pages.iter_mut() {
                super::embedded(page.as_mut(), ui, app, true);
            }
            app.needs_refit = true;
            return false;
        }
        !cancel
    }
}
