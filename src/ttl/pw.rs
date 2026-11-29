//! Password files of the macro language, compatible with the files the
//! Windows version writes: the classic obfuscation of `getpassword`
//! (ttmenc.c) and the AES-256-CTR profiles of `getpassword2` (ttmenc2.c).

use crate::ini::Ini;
use crate::term::{b64decode, b64encode};
use std::path::Path;

// ------------------------------------------------------------------ classic

fn next_base(b: u8) -> u8 {
    match b {
        0..=0x2f => 0x30,
        0x30..=0x3f => 0x40,
        0x40..=0x4f => 0x50,
        0x50..=0x5f => 0x60,
        0x60..=0x6f => 0x70,
        _ => 0x21,
    }
}

pub fn encrypt(input: &str, mut rnd: impl FnMut() -> u8) -> String {
    let src = input.as_bytes();
    if src.is_empty() {
        return String::new();
    }
    let at = |i: usize| src.get(i).copied().unwrap_or(0) as u32;
    let r = rnd() & 0x3f;
    let mut out = vec![r];
    let mut bit = 0usize;
    while bit / 8 < src.len() {
        let d = (at(bit / 8) << 8) | at(bit / 8 + 1);
        let b = ((d >> (10 - bit % 8)) & 0x3f) as u8;
        bit += 6;
        let r = rnd() & 0x3f;
        out.push((b + r) & 0x3f);
        out.push(r);
    }
    out.push(!r & 0x3f);
    let mut base = 0x21u8;
    for c in out.iter_mut() {
        let mut d = c.wrapping_add(base);
        if d > 0x7e {
            d -= 0x5e;
        }
        base = next_base(base);
        *c = d;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn decrypt(input: &str) -> String {
    let src = input.as_bytes();
    let j = src.len();
    if j == 0 {
        return String::new();
    }
    let mut base = 0x21u8;
    let mut tmp: Vec<u8> = src
        .iter()
        .map(|&c| {
            let d = if c < base { 0x5eu8.wrapping_add(c).wrapping_sub(base) } else { c - base };
            base = next_base(base);
            d & 0x3f
        })
        .collect();
    if (tmp[0] ^ tmp[j - 1]) != 0x3f {
        return String::new();
    }
    let mut out = vec![0u8; j + 2];
    let mut k = 0usize;
    let mut i = 1;
    while i + 2 < j {
        tmp[i] = tmp[i].wrapping_sub(tmp[i + 1]) & 0x3f;
        let (c, b) = (k / 8, k % 8);
        if b == 0 {
            out[c] = 0;
        }
        let d = ((out[c] as u32) << 8) | ((tmp[i] as u32) << (10 - b));
        out[c] = (d >> 8) as u8;
        out[c + 1] = (d & 0xff) as u8;
        k += 6;
        i += 2;
    }
    let end = out.iter().position(|b| *b == 0).unwrap_or(out.len());
    out.truncate(end);
    super::bytes_to_string(out)
}

fn rnd_byte() -> u8 {
    use rand::Rng;
    let mut b = [0u8; 1];
    rand::rng().fill_bytes(&mut b);
    b[0]
}

pub fn get(file: &Path, name: &str) -> Option<String> {
    let ini = Ini::load(file).ok()?;
    let v = ini.get("Password", name)?;
    let p = decrypt(v);
    (!p.is_empty()).then_some(p)
}

pub fn set(file: &Path, name: &str, pass: &str) -> bool {
    let mut ini = Ini::load(file).unwrap_or_default();
    ini.set("Password", name, &encrypt(pass, rnd_byte));
    ini.save(file).is_ok()
}

pub fn del(file: &Path, name: &str) -> bool {
    let Ok(mut ini) = Ini::load(file) else { return false };
    if name.is_empty() {
        ini.remove_section("Password");
    } else {
        if ini.get("Password", name).is_none() {
            return false;
        }
        ini.remove("Password", name);
    }
    ini.save(file).is_ok()
}

// ---------------------------------------------------------------- version 2

const SALT: usize = 16;
const HASH: usize = 64;
const PWD_MAX: usize = 203;
const PROFILE: usize = 2 + SALT + HASH + SALT + PWD_MAX + SALT + HASH; // 381
const ITER1: u32 = 1001;
const ITER2: u32 = 210_001;
const TAG: [u8; 2] = [0, 2];
// offsets
const KEY_SALT: usize = 2;
const KEY_HASH: usize = KEY_SALT + SALT;
const PASS_SALT: usize = KEY_HASH + HASH;
const PASS_STR: usize = PASS_SALT + SALT;
const ENC_SALT: usize = PASS_STR + PWD_MAX;
const ENC_HASH: usize = ENC_SALT + SALT;

fn pbkdf2(pass: &[u8], salt: &[u8], iter: u32, out: &mut [u8]) {
    pbkdf2::pbkdf2_hmac::<sha2::Sha512>(pass, salt, iter, out);
}

fn hmac512(key: &[u8], data: &[u8]) -> Vec<u8> {
    use hmac::{KeyInit, Mac};
    let mut m = <hmac::Hmac<sha2::Sha512> as KeyInit>::new_from_slice(key).expect("any key length");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

fn ctr(key_iv: &[u8], data: &mut [u8]) {
    use ctr::cipher::{KeyIvInit, StreamCipher};
    let mut c = ctr::Ctr128BE::<aes::Aes256>::new_from_slices(&key_iv[..32], &key_iv[32..48]).expect("key sizes");
    c.apply_keystream(data);
}

fn random(buf: &mut [u8]) {
    use rand::Rng;
    rand::rng().fill_bytes(buf);
}

fn profiles(file: &Path) -> Vec<String> {
    std::fs::read(file)
        .map(|d| String::from_utf8_lossy(&d).lines().map(|l| l.trim_end().to_owned()).collect())
        .unwrap_or_default()
}

fn decode(line: &str) -> Option<Vec<u8>> {
    if line.len() != PROFILE / 3 * 4 {
        return None;
    }
    let p = b64decode(line)?;
    (p.len() == PROFILE && p[..2] == TAG).then_some(p)
}

/// Index of the line holding `name` and its decoded profile.
fn search(lines: &[String], name: &str) -> Option<(usize, Vec<u8>)> {
    let mut found = None;
    for (i, l) in lines.iter().enumerate() {
        let Some(p) = decode(l) else { continue };
        let mut h = [0u8; HASH];
        pbkdf2(name.as_bytes(), &p[KEY_SALT..KEY_HASH], ITER1, &mut h);
        // no early exit: every line costs the same
        if h[..] == p[KEY_HASH..PASS_SALT] {
            found = Some((i, p));
        }
    }
    found
}

fn open_profile(p: &[u8], key: &str) -> Option<String> {
    let mut key_iv = [0u8; 48];
    pbkdf2(key.as_bytes(), &p[PASS_SALT..PASS_STR], ITER2, &mut key_iv);
    let mut body = p[PASS_STR..].to_vec();
    ctr(&key_iv, &mut body);
    let mut hkey = [0u8; HASH];
    pbkdf2(key.as_bytes(), &p[ENC_SALT..ENC_HASH], ITER1, &mut hkey);
    let mac = hmac512(&hkey, &p[..ENC_HASH]);
    if mac[..] != body[PWD_MAX + SALT..] {
        return None;
    }
    let pass = &body[..PWD_MAX];
    let end = pass.iter().position(|b| *b == 0).unwrap_or(PWD_MAX);
    Some(super::bytes_to_string(pass[..end].to_vec()))
}

fn make_profile(name: &str, pass: &str, key: &str) -> Option<Vec<u8>> {
    let pw = pass.as_bytes();
    if pw.len() > PWD_MAX {
        return None;
    }
    let mut p = vec![0u8; PROFILE];
    p[..2].copy_from_slice(&TAG);
    random(&mut p[KEY_SALT..KEY_HASH]);
    let (salt, hash) = p[KEY_SALT..PASS_SALT].split_at_mut(SALT);
    pbkdf2(name.as_bytes(), salt, ITER1, hash);
    random(&mut p[PASS_SALT..PASS_STR]);
    let mut key_iv = [0u8; 48];
    pbkdf2(key.as_bytes(), &p[PASS_SALT..PASS_STR], ITER2, &mut key_iv);
    // one key stream runs over password, salt and MAC
    let mut body = vec![0u8; PWD_MAX + SALT + HASH];
    body[..pw.len()].copy_from_slice(pw);
    random(&mut body[PWD_MAX..PWD_MAX + SALT]);
    {
        use ctr::cipher::{KeyIvInit, StreamCipher};
        let mut c = ctr::Ctr128BE::<aes::Aes256>::new_from_slices(&key_iv[..32], &key_iv[32..48]).ok()?;
        c.apply_keystream(&mut body[..PWD_MAX + SALT]);
        p[PASS_STR..ENC_HASH].copy_from_slice(&body[..PWD_MAX + SALT]);
        let mut hkey = [0u8; HASH];
        pbkdf2(key.as_bytes(), &p[ENC_SALT..ENC_HASH], ITER1, &mut hkey);
        let mac = hmac512(&hkey, &p[..ENC_HASH]);
        body[PWD_MAX + SALT..].copy_from_slice(&mac);
        c.apply_keystream(&mut body[PWD_MAX + SALT..]);
    }
    p[ENC_HASH..].copy_from_slice(&body[PWD_MAX + SALT..]);
    Some(p)
}

fn write_lines(file: &Path, lines: &[String]) -> bool {
    let mut out = String::new();
    for l in lines {
        out.push_str(l);
        out.push_str("\r\n");
    }
    std::fs::write(file, out).is_ok()
}

pub fn get2(file: &Path, name: &str, key: &str) -> Option<String> {
    let (_, p) = search(&profiles(file), name)?;
    open_profile(&p, key).filter(|p| !p.is_empty())
}

pub fn is2(file: &Path, name: &str) -> bool {
    search(&profiles(file), name).is_some()
}

pub fn set2(file: &Path, name: &str, pass: &str, key: &str) -> bool {
    let mut lines = profiles(file);
    let Some(p) = make_profile(name, pass, key) else { return false };
    let line = b64encode(&p);
    match search(&lines, name) {
        Some((i, _)) => lines[i] = line,
        None => lines.push(line),
    }
    write_lines(file, &lines)
}

pub fn del2(file: &Path, name: &str) -> bool {
    let mut lines = profiles(file);
    if name.is_empty() {
        return write_lines(file, &[]);
    }
    match search(&lines, name) {
        Some((i, _)) => {
            lines.remove(i);
            write_lines(file, &lines)
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_round_trip() {
        let mut seed = 7u8;
        for pw in ["a", "secret", "p@ss w0rd!~", "0123456789abcdefghijklmnopqrstuvwxyz"] {
            let enc = encrypt(pw, || {
                seed = seed.wrapping_mul(37).wrapping_add(11);
                seed
            });
            assert!(enc.bytes().all(|b| (0x21..=0x7e).contains(&b)), "{enc:?}");
            assert_eq!(decrypt(&enc), pw);
        }
        assert_eq!(decrypt("garbage!"), "");
    }

    #[test]
    fn classic_file() {
        let dir = crate::xfer::testing::temp_dir("pw1");
        let f = dir.join("pw.dat");
        assert!(set(&f, "host1", "hunter2"));
        assert!(set(&f, "host2", "other"));
        assert_eq!(get(&f, "host1").as_deref(), Some("hunter2"));
        assert_eq!(get(&f, "host2").as_deref(), Some("other"));
        assert!(del(&f, "host1"));
        assert_eq!(get(&f, "host1"), None);
        assert!(std::fs::read_to_string(&f).unwrap().contains("[Password]"));
    }

    #[test]
    fn v2_file() {
        let dir = crate::xfer::testing::temp_dir("pw2");
        let f = dir.join("pw2.dat");
        assert!(set2(&f, "host1", "hunter2", "master"));
        assert!(set2(&f, "host2", "pässword", "master"));
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.lines().all(|l| l.len() == 508), "profile lines are 508 base64 characters");
        assert!(is2(&f, "host1") && !is2(&f, "nobody"));
        assert_eq!(get2(&f, "host1", "master").as_deref(), Some("hunter2"));
        assert_eq!(get2(&f, "host2", "master").as_deref(), Some("pässword"));
        assert_eq!(get2(&f, "host1", "wrong"), None);
        assert!(set2(&f, "host1", "changed", "master"));
        assert_eq!(std::fs::read_to_string(&f).unwrap().lines().count(), 2);
        assert_eq!(get2(&f, "host1", "master").as_deref(), Some("changed"));
        assert!(del2(&f, "host1"));
        assert!(!is2(&f, "host1"));
    }
    /// A profile produced by an independent implementation of ttmenc2.c
    /// (Python: hashlib PBKDF2, HMAC and AES-256-CTR from `cryptography`).
    #[test]
    fn v2_reference_vector() {
        let dir = crate::xfer::testing::temp_dir("pw2ref");
        let f = dir.join("ref.dat");
        std::fs::write(&f, concat!("AAIAAQIDBAUGBwgJCgsMDQ4PSF4t44Fkvr6KgODKM1TsgQARe4vrxxGjxGqRIr8EQCXA6msVEiz914EDrechc4xa+/Myb+QuL3hHsfVeNWYgJxAREhMUFRYXGBkaGxwdHh910rV0x0HtRBJyczQkgaKTMbrq6I1JM14cVv/ofnxGwmSvjNaEHDnOwtD7s2iLC6Z2FZg8OoCVbD//ET8BhZEVyOricSHSzjUgfLychY8cZukP28BExQPTicd9QpG5efFUzY8/gyjb++9oMLGr1EftXPlYg7QqyDIU0A2dlb3cH/01dvsXJUblmRy1bg7ve1YeFYr6cJBE0Dskoano8/MNmvhEz3jNmV+XdFAcIAeMTYMj3cTxdleAcVDEIKmzCDpV5BuQddgwi/0yDDBcjp1qKl4MomPogPzGuyOKLJyU3JyF/YXy4J4M6+3yOydgsVfUtAg41krK89KBkR54NkR4JfhSE2R5TicxvmijWRLR/wNUcAHcUjNnIdh4", "\r\n")).unwrap();
        assert!(is2(&f, "router1"));
        assert_eq!(get2(&f, "router1", "master key").as_deref(), Some("Pa55-w\u{f6}rd"));
        assert_eq!(get2(&f, "router1", "wrong key"), None);
    }
}
