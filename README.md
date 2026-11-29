<div align="center">

<img src="assets/hatoba.svg" width="112" alt="Hatoba logo">

# Hatoba

**The serial, Telnet and SSH terminal you know from Windows, native on Linux and macOS.**

A Rust port of Tera Term 5: same settings file, same macros, same key maps.<br>
Copy your setup over and keep working.

[![CI](https://github.com/Incept0s/hatoba/actions/workflows/ci.yml/badge.svg)](../../actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Incept0s/hatoba?include_prereleases&label=release&color=2a9d8f)](../../releases)
[![License: BSD-3-Clause](https://img.shields.io/badge/License-BSD%203--Clause-blue.svg)](LICENSE)
[![Linux](https://img.shields.io/badge/Linux-glibc%202.28%2B-f4a261.svg)](#download)
[![macOS](https://img.shields.io/badge/macOS-11%2B-555555.svg)](#download)
[![Packages](https://img.shields.io/badge/packages-RPM%20%7C%20DEB%20%7C%20Arch%20%7C%20AppImage%20%7C%20DMG-1d3557.svg)](../../releases)

[![Skills](https://skillicons.dev/icons?i=rust,linux,apple,redhat,debian,ubuntu,arch,bash,githubactions&theme=dark)](https://skillicons.dev)

[Download](#download) ·
[Tour](#a-quick-tour) ·
[From the terminal](#from-the-terminal) ·
[Coming from Windows](#coming-from-tera-term-on-windows) ·
[Building](#building)

<br>

<img src="docs/screenshots/terminal.png" width="780" alt="A Hatoba terminal window with a shell, the colour palette and the command line help">

</div>

## What this is

If you have ever flashed a router over a console cable, talked to a
microcontroller at 115200 baud or automated a switch login with a `.ttl`
macro, you probably did it in Tera Term. On Linux and macOS the usual answer
has been Wine, or giving up the macros and settings you already have.

Hatoba rebuilds Tera Term from the ground up in Rust, as a native program
for Linux and macOS. It reads and writes the same `TERATERM.INI`,
`KEYBOARD.CNF`, language files, colour themes, TTL macros and macro password
files as the Windows version, so a setup can be copied over as it is.

**One file, no runtime.** The terminal, the macro interpreter, the launcher
menu and the key code viewer are all one binary. No Wine, no Qt, no GTK, no
Python: just the system's OpenGL and keyboard libraries.

> *Hatoba* (波止場) is Japanese for a wharf: the place where connections
> come in. A nod to Tera Term's Japanese roots.

## What you get

| | |
|---|---|
| **Connections** | Serial ports, Telnet, SSH2, local shell on a pseudo terminal, Unix sockets and FIFOs, HTTP/SOCKS4/SOCKS5/Telnet proxies (with TLS) |
| **Emulation** | VT100 to VT525, xterm extensions, TEK4010 graphics window, UTF-8 and the Japanese, Korean, Chinese and single-byte code pages |
| **SSH2** | Password, public key, keyboard-interactive and agent auth; port, X11 and agent forwarding; SCP; key generator; known-hosts checking |
| **File transfer** | XMODEM, YMODEM, ZMODEM, Kermit, B-Plus, Quick-VAN, plain send and receive, drag and drop |
| **TTL macros** | The Tera Term Language interpreter, with `connect`, `wait`, `sendln`, regular expressions, encrypted password files and the rest |
| **Comfort** | Logging with rotation, replay of logs, broadcast to several windows, 11 colour themes and a theme editor, background images, 13 UI languages |
| **Extras** | Inline suggestions from your command history, built-in launcher menu in the tray, key code viewer for `KEYBOARD.CNF` |

The plugins of the Windows distribution are built in: TTSSH, TTProxy,
ttyrec/ttyplay, Kanji menu, always on top, resize menu, font size menu,
recurring command, view mode and additional title.

## Download

Every [release](../../releases) has these formats. They contain the same
program; pick whichever fits your system.

| Format | For | Install |
|--------|-----|---------|
| **RPM** | Fedora, RHEL 8+ and its rebuilds | `sudo dnf install ./hatoba-*.rpm` |
| **DEB** | Debian 10+, Ubuntu 20.04+ | `sudo apt install ./hatoba_*.deb` |
| **Arch** | Arch Linux, Manjaro, EndeavourOS | `sudo pacman -U hatoba-*.pkg.tar.zst` |
| **AppImage** | anything else | `chmod +x Hatoba-*.AppImage` then run it |
| **tar.gz** | portable, no install | unpack anywhere and run `bin/hatoba` |
| **macOS** | macOS 11+, Apple silicon and Intel | open the `.dmg`, drag **Hatoba** to Applications |

The Linux packages are built against glibc 2.28, so they run on every current
distribution. OpenGL, Wayland or X11 and xkbcommon are loaded at run time,
so the same binary runs in Wayland and X11 sessions.

**Serial ports** need access to the device: add yourself to the `dialout`
group (Fedora, Debian, Ubuntu) or `uucp` (Arch), then log out and back in.

```bash
sudo usermod -aG dialout "$USER"
```

## A quick tour

Open **Hatoba** from your app grid. The **New connection** dialog asks for a
host or a serial port, exactly like Tera Term's.

* **Setup** has the familiar dialogs: Terminal, Window, Font, Keyboard,
  Serial port, Proxy, SSH, TCP/IP, General and the Additional settings
  tabs. **Setup › Save setup** writes `TERATERM.INI`.
* **Setup › Theme** lists the colour and background themes; one click
  switches. <kbd>Alt</kbd>+<kbd>L</kbd> goes to the next one.
* **File › Transfer** sends and receives with every protocol listed above.
  Dropping a file on the window asks what to do with it.
* **Control › Macro** runs a `.ttl` file.
* **Window** lists the other Hatoba windows and sends a command to several
  of them at once (broadcast).
* **Suggestions:** while you type a command, the rest of the latest matching
  line you typed before appears greyed out. <kbd>→</kbd> or <kbd>End</kbd>
  takes it, <kbd>Ctrl</kbd>+<kbd>→</kbd> one word. Lines the host does not
  echo (passwords) are never stored.

### Two looks

Hatoba draws its own window frame, so title bar, menus and dialogs take the
terminal's colours and the whole window is one piece. **Setup › Original
look** switches to the classic look instead: the desktop's own window frame
and neutral grey menus and dialogs, for the full Tera Term feeling.

## From the terminal

```bash
hatoba                              # the New connection dialog
hatoba router.lan                   # Telnet
hatoba user@server /ssh             # SSH (also ssh://user@host:port)
hatoba /C=/dev/ttyUSB0 /BAUD=115200 # serial port (/C=1 is the first one found)
hatoba /SHELL                       # a local shell
hatoba /M=login.ttl                 # connect with a macro
hatoba --macro backup.ttl args      # a macro without a window until it connects
hatoba --menu                       # the launcher in the tray
hatoba --keycode                    # key codes for KEYBOARD.CNF
hatoba --help                       # every option; Tera Term's /options all work
```

Links named `ttpmacro` and `ttpmenu` start the macro interpreter and the
launcher too, so scripts written for Tera Term keep working:

```bash
ln -s /usr/bin/hatoba ~/.local/bin/ttpmacro
```

## Coming from Tera Term on Windows

Copy `TERATERM.INI` (and `KEYBOARD.CNF`, if you changed it) from your Tera
Term folder into `~/.config/hatoba/`. Macros run as they are; paths inside
them that point to `C:\...` need changing, of course.

| Windows | Hatoba |
|---------|--------|
| Cygwin connection | a local shell on a pseudo terminal |
| COM3 | `/dev/ttyUSB0`, `/dev/ttyACM0`, ... (`/C=3` still means the third port found) |
| Named pipes `\\.\pipe\name` | Unix domain sockets or FIFOs |
| Printing | CUPS (`lp`) |
| The `.chm` help | the Tera Term manual in your browser |
| TTX plugin DLLs | built in; DLLs cannot be loaded |

**Not available:** SSH protocol 1, and the SSH algorithms the Rust SSH
library does not provide (blowfish, arcfour, cast128, camellia, sntrup761,
hmac-md5 and hmac-ripemd). Susie image plugins: backgrounds load PNG, JPEG,
BMP and GIF directly. On Wayland a program cannot place or raise windows
itself, so **Window › Cascade / Stacked / Side by side** depend on the
compositor; they work on X11.

## Where everything lives

| What | Where |
|------|-------|
| Settings | `~/.config/hatoba/TERATERM.INI` (macOS: `~/Library/Application Support/Hatoba`), or `$HATOBA_HOME`, or next to the program for a portable setup |
| Key map, SSH known hosts | `KEYBOARD.CNF` and `ssh_known_hosts` beside the INI file |
| Logs | `~/.local/state/hatoba` unless configured (macOS: `~/Library/Logs/Hatoba`) |
| Your own themes and fonts | `~/.config/hatoba/theme`, `~/.config/hatoba/fonts` |
| Command history for suggestions | `~/.config/hatoba/suggest_history` |
| Shipped data | `/usr/share/hatoba`: languages, themes, sample macros, key maps, manual |

## Building

```bash
git clone https://github.com/Incept0s/hatoba.git
cd hatoba
cargo build --release          # -> target/release/hatoba
cargo test                     # with lrzsz installed, the X/Y/ZMODEM interop tests run too
```

Rust 1.89 or newer and a C compiler are needed. The SSH tests run against a
private OpenSSH server on `127.0.0.1:22422`:

```bash
tests/sshd.sh start /tmp/hatoba-sshd && TT_TEST_SSHD_DIR=/tmp/hatoba-sshd cargo test ssh
```

Packages:

```bash
packaging/build.sh [rpm] [deb] [arch] [appimage] [tar]   # -> dist/
packaging/check.sh                                      # install them in clean containers and start them
packaging/macos/bundle.sh [universal]                   # on a Mac -> dist/*.dmg
```

`build.sh` compiles inside an AlmaLinux 8 container (Podman or Docker) so the
packages run on any distribution with glibc 2.28 or newer; `COMPAT=0` builds
on the host instead.

<details>
<summary><b>Source layout</b></summary>

```
src/term/        VT emulation: parser, screen, scroll buffer
src/charset.rs   encodings: UTF-8, Japanese, Korean, Chinese, code pages
src/comm/        TCP + Telnet, proxies, serial, pty, pipes, SSH
src/xfer/        XMODEM, YMODEM, ZMODEM, Kermit, B-Plus, Quick-VAN, send/receive file
src/ttl/         the macro language and its password files
src/session.rs   terminal + connection + log + transfer, without GUI
src/gui/         window, menus, dialogs, TEK window, launcher (egui)
src/ipc.rs       window to window messages
upstream/        Tera Term's language files, themes, macros, key maps and manual
vendor/          egui-winit with raw key events (see its README.hatoba.md)
```
</details>

## Project status

| | |
|---|---|
| Version | 1.0.0, matching Tera Term 5.8 |
| Developed on | Fedora 44 (GNOME, Wayland) |
| Tested by CI | every push: the full test suite on Linux and macOS, packages for all formats |
| Package checks | `packaging/check.sh` installs and starts them in clean AlmaLinux 8, Fedora 44, Debian 12, Ubuntu 22.04/24.04 and Arch containers |
| Not planned | Windows (use Tera Term itself), SSH1, loading TTX DLLs |

## Contributing

Bug reports and patches are welcome. If something behaves differently from
Tera Term on Windows, that is a bug worth reporting: say what Tera Term does
and, if you can, attach the macro or the `TERATERM.INI` lines involved.

## License and credits

<p align="center"><img src="docs/screenshots/about.png" width="560" alt="The About dialog with Hatoba's and Tera Term's copyright notices"></p>

Hatoba is licensed under the **BSD 3-Clause License**; see [LICENSE](LICENSE).

It is a port of [Tera Term](https://teratermproject.github.io/) and would not
exist without it: Copyright (C) 1994-1998 T. Teranishi, (C) 2004-2026
TeraTerm Project, and the authors of TTSSH, TTProxy, TeraTerm Menu and the
Tera Term plugins. Their licences are in [LICENSE](LICENSE), and
[THIRD-PARTY.md](THIRD-PARTY.md) lists what comes from where, including the
Rust crates. Every package also carries `THIRD-PARTY-LICENSES.txt`.

Hatoba is an independent project, **not affiliated with or endorsed by the
TeraTerm Project**. If you use Windows, use [Tera Term](https://github.com/TeraTermProject/teraterm)
itself.
