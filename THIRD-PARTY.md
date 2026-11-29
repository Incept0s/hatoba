# Third-party software and notices

Hatoba is licensed under the BSD 3-Clause License ([LICENSE](LICENSE)).
It is built on other people's work, listed here.

## Tera Term

Hatoba is a port of [Tera Term](https://teratermproject.github.io/)
([source](https://github.com/TeraTermProject/teraterm)) to Linux and macOS,
written in Rust. Its behaviour, settings, file formats, macro language and
dialogs follow Tera Term 5, and its program code is derived from these Tera
Term components, all under the BSD 3-Clause License (TTXChangeFontSize: BSD
2-Clause):

| Component | Copyright |
|-----------|-----------|
| Tera Term | (C) 1994-1998 T. Teranishi, (C) 2004-2026 TeraTerm Project |
| TTSSH | (C) 1998-2001 Robert O'Callahan, (C) 2004-2026 TeraTerm Project |
| TTProxy | (C) 2003-2006 YebisuyaHompo, (C) 2004-2026 TeraTerm Project |
| TeraTerm Menu | (C) 1997-2003 S. Hayakawa, (C) 2004-2026 TeraTerm Project |
| TTX KanjiMenu | (C) 2007 Sunao HARA, (C) 2004-2026 TeraTerm Project |
| TTXChangeFontSize | (C) 2022 IWAMOTO Kouichi, (C) 2025- TeraTerm Project |

The full licence texts are in [LICENSE](LICENSE). Tera Term's own copyright
page names further contributors to these components.

`upstream/` holds files of Tera Term 5 that Hatoba uses unchanged:

| Path | What |
|------|------|
| `upstream/installer/release/lang_utf8/` | user interface translations (`.lng`) |
| `upstream/installer/release/theme/` | colour and background themes |
| `upstream/installer/release/*.ttl` | sample macros |
| `upstream/installer/release/*.CNF`, `TERATERM.INI` | default key map and settings |
| `upstream/installer/release/TSPECIAL1.TTF` | the "Tera Special" font for DEC line drawing |
| `upstream/installer/release/license.txt` | Tera Term's licence file, verbatim |
| `upstream/doc/{en,ja}/html/` | the Tera Term manual, opened by Help |

Hatoba shows its own name where the language files say "Tera Term"; the
files themselves are not modified.

Not included: CygTerm+ (GPL), OpenSSH, LibreSSL, PuTTY, Argon2, SFMT,
Oniguruma's Windows build and the other libraries the Windows version links.
Hatoba uses Rust crates instead (`russh` for SSH, `rustls` for TLS).

## Rust crates

The `hatoba` binary is built from several hundred Rust crates, under MIT,
Apache-2.0, BSD, ISC, Zlib, Unicode, MPL-2.0 (`serialport`, unmodified) and
CDLA-Permissive-2.0 (`webpki-roots`) licences. Every package carries
`THIRD-PARTY-LICENSES.txt` with all their notices; generate it with

    packaging/third-party-licenses.py THIRD-PARTY-LICENSES.txt

`vendor/egui-winit` is a copy of egui-winit 0.36.2 (MIT OR Apache-2.0, used
under MIT) with one small addition, described in its `README.hatoba.md`.

`onig` builds Oniguruma (BSD 2-Clause, (C) K. Kosako) into the binary for
the macro language's regular expressions.

## Trademarks

Tera Term is the name of the TeraTerm Project's software. Hatoba is an
independent project, not affiliated with or endorsed by the TeraTerm Project
or the authors listed above. Their names appear only to credit their work.
