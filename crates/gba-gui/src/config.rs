//! gba-emu.json -- the GUI's persisted settings.
//!
//! The GUI opens WITHOUT arguments by reading this file (last ROM, BIOS
//! path + toggle, window scale, fullscreen, fast-forward, audio) and
//! writes it back on every persistent change (ROM load, BIOS toggle,
//! scale, fullscreen, speed) plus at clean exit. Headless `--frames`
//! verification runs read the config but NEVER write it (they must not
//! touch user state).
//!
//! Flat JSON object, hand-rolled: the crate has no dependencies and the
//! config is tiny and fixed-shape. Unknown keys are ignored; a missing,
//! unreadable or corrupt file silently yields defaults -- the GUI must
//! always open.

use std::io::Write;

/// File name (and default base) of the config.
pub const CONFIG_NAME: &str = "gba-emu.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Last loaded ROM (absolute path preferred).
    pub rom: String,
    /// ROM-browser directory.
    pub rom_dir: String,
    /// BIOS file (emibios), empty = none.
    pub bios: String,
    /// BIOS toggle state (applied on next ROM load/reload).
    pub bios_on: bool,
    /// Integer window scale 1..=5.
    pub scale: i32,
    pub fullscreen: bool,
    pub fast: bool,
    /// Audio device preference (interactive mode).
    pub audio: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            rom: String::new(),
            rom_dir: String::new(),
            bios: String::new(),
            bios_on: false,
            scale: 3,
            fullscreen: false,
            fast: false,
            audio: true,
        }
    }
}

impl Config {
    /// Where the GUI looks for the config when --config is not given:
    /// gba-emu.json next to the executable, else the working directory.
    pub fn default_path() -> String {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let p = dir.join(CONFIG_NAME);
                if p.is_absolute() {
                    return p.to_string_lossy().into_owned();
                }
            }
        }
        CONFIG_NAME.to_string()
    }

    /// Load the config; a missing/unreadable/corrupt file yields defaults.
    /// Returns (config, file_was_present).
    pub fn load(path: &str) -> (Config, bool) {
        match std::fs::read_to_string(path) {
            Ok(text) => (Config::from_json(&text), true),
            Err(_) => (Config::default(), false),
        }
    }

    /// Write the config (pretty, one key per line, stable key order so
    /// diffs stay readable).
    pub fn save(&self, path: &str) -> std::io::Result<()> {
        let mut f = std::fs::File::create(path)?;
        f.write_all(self.to_json().as_bytes())?;
        f.flush()
    }

    pub fn to_json(&self) -> String {
        let mut s = String::with_capacity(320);
        s.push_str("{\n");
        s.push_str(&format!("  \"rom\": {},\n", json_string(&self.rom)));
        s.push_str(&format!("  \"rom_dir\": {},\n", json_string(&self.rom_dir)));
        s.push_str(&format!("  \"bios\": {},\n", json_string(&self.bios)));
        s.push_str(&format!("  \"bios_on\": {},\n", self.bios_on));
        s.push_str(&format!("  \"scale\": {},\n", self.scale.clamp(1, 5)));
        s.push_str(&format!("  \"fullscreen\": {},\n", self.fullscreen));
        s.push_str(&format!("  \"fast\": {},\n", self.fast));
        s.push_str(&format!("  \"audio\": {}\n", self.audio));
        s.push_str("}\n");
        s
    }

    /// Minimal flat-object parser: scans `"key": value` pairs (string /
    /// true / false / integer). Unknown keys ignored, garbage tolerated
    /// (whatever parses applies, the rest stays default).
    pub fn from_json(text: &str) -> Config {
        let mut c = Config::default();
        let b = text.as_bytes();
        let mut i = 0usize;
        while i < b.len() {
            let Some(kstart) = find_byte(b, i, b'"') else { break };
            let Some((key, after_key)) = read_string(b, kstart) else { break };
            i = after_key;
            // skip to the ':' that terminates the key
            while i < b.len() && b[i] != b':' {
                i += 1;
            }
            if i >= b.len() {
                break;
            }
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= b.len() {
                break;
            }
            let (val, after_val) = match b[i] {
                b'"' => match read_string(b, i) {
                    Some(x) => x,
                    None => break,
                },
                b't' | b'f' => {
                    let start = i;
                    let end = skip_word(b, i);
                    (String::from_utf8_lossy(&b[start..end]).into_owned(), end)
                }
                _ => {
                    let start = i;
                    while i < b.len()
                        && (b[i].is_ascii_digit() || b[i] == b'-' || b[i] == b'+' || b[i] == b'.')
                    {
                        i += 1;
                    }
                    (String::from_utf8_lossy(&b[start..i]).into_owned(), i)
                }
            };
            apply_pair(&mut c, &key, &val);
            i = after_val;
        }
        c
    }
}

fn apply_pair(c: &mut Config, key: &str, val: &str) {
    match key {
        "rom" => c.rom = val.to_string(),
        "rom_dir" => c.rom_dir = val.to_string(),
        "bios" => c.bios = val.to_string(),
        "bios_on" => c.bios_on = val == "true",
        "scale" => c.scale = val.parse::<i32>().unwrap_or(3).clamp(1, 5),
        "fullscreen" => c.fullscreen = val == "true",
        "fast" => c.fast = val == "true",
        "audio" => c.audio = val == "true",
        _ => {}
    }
}

fn find_byte(b: &[u8], from: usize, what: u8) -> Option<usize> {
    b[from..].iter().position(|&x| x == what).map(|p| from + p)
}

fn skip_word(b: &[u8], start: usize) -> usize {
    let mut i = start;
    while i < b.len() && b[i].is_ascii_alphanumeric() {
        i += 1;
    }
    i
}

/// Read a JSON string starting at b[start] == '"'. Returns (content,
/// index after the closing quote). Escapes: \" \\ \/ \n \r \t \uXXXX.
fn read_string(b: &[u8], start: usize) -> Option<(String, usize)> {
    if b.get(start) != Some(&b'"') {
        return None;
    }
    let mut out = String::new();
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            b'"' => return Some((out, i + 1)),
            b'\\' if i + 1 < b.len() => {
                match b[i + 1] {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        if i + 5 >= b.len() {
                            return None;
                        }
                        let hex = std::str::from_utf8(&b[i + 2..i + 6]).ok()?;
                        let cp = u32::from_str_radix(hex, 16).ok()?;
                        out.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
                        i += 4;
                    }
                    _ => return None,
                }
                i += 2;
            }
            _ => {
                // copy one (possibly multi-byte) UTF-8 char verbatim
                let s = std::str::from_utf8(&b[i..]).ok()?;
                let ch = s.chars().next()?;
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    None
}

/// JSON-encode a string value (escaping ", \ and control chars).
fn json_string(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 2);
    out.push('"');
    for ch in v.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_preserves_every_field() {
        let c = Config {
            rom: "/roms/it's \"a\" test.gba".into(),
            rom_dir: "/roms\\dir".into(),
            bios: "/bios/emibios.bin".into(),
            bios_on: true,
            scale: 5,
            fullscreen: true,
            fast: true,
            audio: false,
        };
        let back = Config::from_json(&c.to_json());
        assert_eq!(c, back);
    }

    #[test]
    fn missing_or_garbage_yields_defaults() {
        assert_eq!(Config::from_json(""), Config::default());
        assert_eq!(Config::from_json("not json at all"), Config::default());
        assert_eq!(Config::from_json("{\"rom\": 42}").rom, "42"); // lenient
        assert_eq!(Config::from_json("{\"scale\": 99}").scale, 5); // clamped
        assert_eq!(Config::from_json("{\"scale\": \"x\"}").scale, 3); // fallback
        assert_eq!(Config::from_json("{\"unknown_key\": true}"), Config::default());
    }

    #[test]
    fn load_missing_file_is_defaults() {
        let (c, existed) = Config::load("/definitely/not/here/gba-emu.json");
        assert!(!existed);
        assert_eq!(c, Config::default());
    }

    #[test]
    fn save_then_load_roundtrip() {
        let path = std::env::temp_dir().join("gba-emu-test-roundtrip.json");
        let p = path.to_string_lossy().into_owned();
        let mut c = Config::default();
        c.rom = "zelda.gba".into();
        c.scale = 4;
        c.bios_on = true;
        c.save(&p).unwrap();
        let (back, existed) = Config::load(&p);
        assert!(existed);
        assert_eq!(back, c);
        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn json_string_escapes_and_parses_back() {
        let s = "a\"b\\c\nd\té";
        let obj = format!("{{\"rom\": {}}}", json_string(s));
        assert_eq!(Config::from_json(&obj).rom, s);
    }

    #[test]
    fn default_path_ends_with_config_name() {
        assert!(Config::default_path().ends_with(CONFIG_NAME));
    }
}
