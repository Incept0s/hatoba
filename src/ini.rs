//! INI file reader/writer that keeps comments, order and unknown keys, so a
//! TERATERM.INI written here stays readable by the Windows version and
//! the other way round.

use std::io;
use std::path::Path;

#[derive(Clone, Debug)]
enum Line {
    /// Comment, blank line or anything that is not `key=value`.
    Other(String),
    Entry { key: String, value: String },
}

#[derive(Clone, Debug)]
struct Section {
    name: String,
    lines: Vec<Line>,
}

#[derive(Clone, Debug, Default)]
pub struct Ini {
    /// Lines before the first section header.
    preamble: Vec<String>,
    sections: Vec<Section>,
    utf16: bool,
}

/// Decode a file the way Windows profile functions do: UTF-16LE with BOM,
/// UTF-8 with or without BOM, and CP932/Latin-1 as the last resort.
pub fn decode_text(bytes: &[u8]) -> (String, bool) {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return (String::from_utf16_lossy(&units), true);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return (String::from_utf16_lossy(&units), true);
    }
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(body) {
        Ok(s) => (s.to_owned(), false),
        Err(_) => {
            let (s, _, bad) = encoding_rs::SHIFT_JIS.decode(body);
            if bad {
                (encoding_rs::WINDOWS_1252.decode(body).0.into_owned(), false)
            } else {
                (s.into_owned(), false)
            }
        }
    }
}

impl Ini {
    pub fn parse(text: &str) -> Self {
        let mut ini = Ini::default();
        for raw in text.lines() {
            let line = raw.trim_end_matches('\r');
            let t = line.trim();
            if t.starts_with('[') {
                if let Some(end) = t.find(']') {
                    ini.sections.push(Section {
                        name: t[1..end].to_owned(),
                        lines: Vec::new(),
                    });
                    continue;
                }
            }
            let parsed = if t.is_empty() || t.starts_with(';') || t.starts_with('#') {
                None
            } else {
                t.split_once('=')
                    .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
            };
            match (ini.sections.last_mut(), parsed) {
                (Some(sec), Some((key, value))) => sec.lines.push(Line::Entry { key, value }),
                (Some(sec), None) => sec.lines.push(Line::Other(line.to_owned())),
                (None, _) => ini.preamble.push(line.to_owned()),
            }
        }
        ini
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let bytes = std::fs::read(path)?;
        let (text, utf16) = decode_text(&bytes);
        let mut ini = Self::parse(&text);
        ini.utf16 = utf16;
        Ok(ini)
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for l in &self.preamble {
            out.push_str(l);
            out.push_str("\r\n");
        }
        for sec in &self.sections {
            out.push('[');
            out.push_str(&sec.name);
            out.push_str("]\r\n");
            for line in &sec.lines {
                match line {
                    Line::Other(s) => out.push_str(s),
                    Line::Entry { key, value } => {
                        out.push_str(key);
                        out.push('=');
                        out.push_str(value);
                    }
                }
                out.push_str("\r\n");
            }
        }
        out
    }

    /// Written atomically; the encoding the file was read in is kept.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = self.to_text();
        let bytes: Vec<u8> = if self.utf16 {
            let mut b = vec![0xFF, 0xFE];
            for u in text.encode_utf16() {
                b.extend_from_slice(&u.to_le_bytes());
            }
            b
        } else {
            text.into_bytes()
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp~");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, path)
    }

    fn section(&self, name: &str) -> Option<&Section> {
        self.sections
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    fn section_mut(&mut self, name: &str) -> &mut Section {
        if let Some(i) = self
            .sections
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(name))
        {
            return &mut self.sections[i];
        }
        self.sections.push(Section {
            name: name.to_owned(),
            lines: Vec::new(),
        });
        self.sections.last_mut().unwrap()
    }

    pub fn has_section(&self, name: &str) -> bool {
        self.section(name).is_some()
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.section(section)?.lines.iter().find_map(|l| match l {
            Line::Entry { key: k, value } if k.eq_ignore_ascii_case(key) => Some(value.as_str()),
            _ => None,
        })
    }

    pub fn set(&mut self, section: &str, key: &str, value: &str) {
        let sec = self.section_mut(section);
        for l in sec.lines.iter_mut() {
            if let Line::Entry { key: k, value: v } = l {
                if k.eq_ignore_ascii_case(key) {
                    if v != value {
                        *v = value.to_owned();
                    }
                    return;
                }
            }
        }
        sec.lines.push(Line::Entry {
            key: key.to_owned(),
            value: value.to_owned(),
        });
    }

    pub fn remove(&mut self, section: &str, key: &str) {
        if let Some(i) = self
            .sections
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(section))
        {
            self.sections[i].lines.retain(
                |l| !matches!(l, Line::Entry { key: k, .. } if k.eq_ignore_ascii_case(key)),
            );
        }
    }

    pub fn remove_section(&mut self, section: &str) {
        self.sections
            .retain(|s| !s.name.eq_ignore_ascii_case(section));
    }

    /// Drop every entry of a section but keep its comments.
    pub fn clear_entries(&mut self, section: &str) {
        self.section_mut(section)
            .lines
            .retain(|l| matches!(l, Line::Other(_)));
    }

    pub fn entries(&self, section: &str) -> Vec<(String, String)> {
        self.section(section)
            .map(|s| {
                s.lines
                    .iter()
                    .filter_map(|l| match l {
                        Line::Entry { key, value } => Some((key.clone(), value.clone())),
                        Line::Other(_) => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn section_names(&self) -> Vec<String> {
        self.sections.iter().map(|s| s.name.clone()).collect()
    }

    /// `Prefix1=..`, `Prefix2=..` lists as used for hosts and histories.
    pub fn list(&self, section: &str, prefix: &str) -> Vec<String> {
        let mut out = Vec::new();
        for i in 1.. {
            match self.get(section, &format!("{prefix}{i}")) {
                Some(v) if !v.is_empty() => out.push(v.to_owned()),
                _ => break,
            }
        }
        out
    }

    pub fn set_list(&mut self, section: &str, prefix: &str, items: &[String]) {
        let old: Vec<String> = self
            .entries(section)
            .into_iter()
            .map(|(k, _)| k)
            .filter(|k| {
                k.len() > prefix.len()
                    && k[..prefix.len()].eq_ignore_ascii_case(prefix)
                    && k[prefix.len()..].bytes().all(|b| b.is_ascii_digit())
            })
            .collect();
        for k in old {
            self.remove(section, &k);
        }
        for (i, item) in items.iter().enumerate() {
            self.set(section, &format!("{prefix}{}", i + 1), item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_keeps_comments_and_order() {
        let src = "; top\r\n[A]\r\n; c\r\nKey=1\r\nOther = x y \r\n[B]\r\nK=\r\n";
        let mut ini = Ini::parse(src);
        assert_eq!(ini.get("a", "key"), Some("1"));
        assert_eq!(ini.get("A", "Other"), Some("x y"));
        ini.set("A", "Key", "2");
        ini.set("B", "New", "v");
        let out = ini.to_text();
        assert_eq!(
            out,
            "; top\r\n[A]\r\n; c\r\nKey=2\r\nOther=x y\r\n[B]\r\nK=\r\nNew=v\r\n"
        );
    }

    #[test]
    fn lists() {
        let mut ini = Ini::default();
        ini.set_list("Hosts", "Host", &["a".into(), "b".into()]);
        assert_eq!(ini.list("Hosts", "Host"), vec!["a", "b"]);
        ini.set_list("Hosts", "Host", &["c".into()]);
        assert_eq!(ini.list("Hosts", "Host"), vec!["c"]);
    }

    #[test]
    fn utf16_detected() {
        let mut b = vec![0xFF, 0xFE];
        for u in "[S]\r\nk=é\r\n".encode_utf16() {
            b.extend_from_slice(&u.to_le_bytes());
        }
        let (t, u16) = decode_text(&b);
        assert!(u16);
        assert_eq!(Ini::parse(&t).get("S", "k"), Some("é"));
    }
}
