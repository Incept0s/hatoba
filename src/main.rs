mod bgtheme;
mod charset;
mod cmd;
mod cmdline;
mod comm;
mod filelog;
mod gui;
mod help;
mod i18n;
mod ini;
mod ipc;
mod keyboard;
mod plugins;
mod print;
mod sbcs;
mod session;
mod settings;
mod sound;
mod suggest;
mod term;
mod ttl;
mod unitbl;
mod util;
mod xfer;

fn main() {
    let mut args: Vec<String> = std::env::args().collect();
    let exe = args.remove(0);
    // the helper programs are modes of this binary; a symlink named after
    // the Windows program selects one as well
    let stem = std::path::Path::new(&exe).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mode = match (args.first().map(String::as_str), stem.as_str()) {
        (Some("--macro"), _) => {
            args.remove(0);
            "macro"
        }
        (Some("--menu"), _) => {
            args.remove(0);
            "menu"
        }
        (Some("--keycode"), _) => {
            args.remove(0);
            "keycode"
        }
        (_, "ttpmacro" | "hatoba-macro") => "macro",
        (_, "ttpmenu" | "hatoba-menu") => "menu",
        (_, "keycode" | "hatoba-keycode") => "keycode",
        _ => "",
    };
    let mut ts = settings::Settings::load(None);
    match mode {
        "menu" => std::process::exit(gui::tools::run_menu(ts)),
        "keycode" => std::process::exit(gui::tools::run_keycode(ts)),
        "macro" => {
            // ttpmacro [/V] [/I] file.ttl [parameters]
            let mut rest: Vec<String> = Vec::new();
            let mut minimize = false;
            for a in args {
                match a.to_ascii_uppercase().as_str() {
                    "/V" if rest.is_empty() => {}
                    "/I" if rest.is_empty() => minimize = true,
                    _ => rest.push(util::quote_param(&a)),
                }
            }
            let mut launch = cmdline::parse(&[], &mut ts);
            launch.macro_file = Some(rest.join(" "));
            launch.macro_only = true;
            launch.hide_window = true;
            launch.minimize = minimize;
            std::process::exit(gui::run(ts, launch));
        }
        _ => {}
    }
    let launch = cmdline::parse(&args, &mut ts);
    if launch.show_help {
        print!("{}", cmdline::USAGE);
        return;
    }
    if launch.show_version {
        println!("Hatoba {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    std::process::exit(gui::run(ts, launch));
}
