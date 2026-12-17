//! Hand-rolled JSON encoder (gba-core has no serde; keep it dependency-free).
//!
//! Only what the debugger API needs: objects, arrays, strings, numbers
//! (u32/u64/i64/bool), plus a tiny lenient parser for request bodies and
//! query strings.

/// JSON value used both for building responses and parsing requests.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn obj() -> Json {
        Json::Obj(Vec::new())
    }

    /// Insert a key into an object (in place).
    pub fn set(&mut self, k: &str, mut v: Json) {
        if let Json::Obj(kv) = self {
            // replace existing key if present
            for (ek, ev) in kv.iter_mut() {
                if ek == k {
                    std::mem::swap(ev, &mut v);
                    return;
                }
            }
            kv.push((k.to_string(), v));
        }
    }

    /// Render to a compact JSON string.
    pub fn render(&self) -> String {
        let mut s = String::new();
        self.write(&mut s);
        s
    }

    fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Num(n) => {
                // integers stay integral (nicer for cycles/addresses)
                if n.fract() == 0.0 && n.abs() < 9.22e18 {
                    out.push_str(&format!("{}", *n as i64));
                } else {
                    out.push_str(&format!("{}", n));
                }
            }
            Json::Str(s) => write_str(s, out),
            Json::Arr(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.write(out);
                }
                out.push(']');
            }
            Json::Obj(kv) => {
                out.push('{');
                for (i, (k, v)) in kv.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_str(k, out);
                    out.push(':');
                    v.write(out);
                }
                out.push('}');
            }
        }
    }

    // ---- parsing (lenient) ----

    /// Parse a JSON document. Returns the value or an error string.
    pub fn parse(src: &str) -> Result<Json, String> {
        let bytes: Vec<char> = src.chars().collect();
        let mut p = Parser { s: &bytes, i: 0 };
        p.ws();
        let v = p.value()?;
        Ok(v)
    }

    pub fn get<'a>(&'a self, k: &str) -> Option<&'a Json> {
        if let Json::Obj(kv) = self {
            for (ek, ev) in kv.iter() {
                if ek == k {
                    return Some(ev);
                }
            }
        }
        None
    }

    pub fn as_str(&self) -> Option<&str> {
        if let Json::Str(s) = self {
            Some(s)
        } else {
            None
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Json::Num(n) if *n >= 0.0 => Some(*n as u64),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Num(n) => Some(*n as i64),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        if let Json::Bool(b) = self {
            Some(*b)
        } else {
            None
        }
    }
}

fn write_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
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
}

struct Parser<'a> {
    s: &'a [char],
    i: usize,
}

impl<'a> Parser<'a> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_whitespace() {
            self.i += 1;
        }
    }

    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn expect(&mut self, c: char) -> Result<(), String> {
        self.ws();
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            Err(format!("expected '{c}' at {}", self.i))
        }
    }

    fn value(&mut self) -> Result<Json, String> {
        self.ws();
        match self.peek() {
            None => Err("unexpected end".into()),
            Some('{') => self.obj(),
            Some('[') => self.arr(),
            Some('"') => Ok(Json::Str(self.str()?)),
            Some('t') => {
                self.lit("true")?;
                Ok(Json::Bool(true))
            }
            Some('f') => {
                self.lit("false")?;
                Ok(Json::Bool(false))
            }
            Some('n') => {
                self.lit("null")?;
                Ok(Json::Null)
            }
            Some(c) if c == '-' || c.is_ascii_digit() => self.num(),
            Some(c) => Err(format!("unexpected char '{c}' at {}", self.i)),
        }
    }

    fn lit(&mut self, w: &str) -> Result<(), String> {
        for ch in w.chars() {
            if self.peek() == Some(ch) {
                self.i += 1;
            } else {
                return Err(format!("expected literal {w} at {}", self.i));
            }
        }
        Ok(())
    }

    fn obj(&mut self) -> Result<Json, String> {
        self.expect('{')?;
        let mut kv = Vec::new();
        self.ws();
        if self.peek() == Some('}') {
            self.i += 1;
            return Ok(Json::Obj(kv));
        }
        loop {
            self.ws();
            let k = self.str()?;
            self.expect(':')?;
            let v = self.value()?;
            kv.push((k, v));
            self.ws();
            match self.peek() {
                Some(',') => {
                    self.i += 1;
                }
                Some('}') => {
                    self.i += 1;
                    break;
                }
                _ => return Err(format!("expected , or }} at {}", self.i)),
            }
        }
        Ok(Json::Obj(kv))
    }

    fn arr(&mut self) -> Result<Json, String> {
        self.expect('[')?;
        let mut a = Vec::new();
        self.ws();
        if self.peek() == Some(']') {
            self.i += 1;
            return Ok(Json::Arr(a));
        }
        loop {
            let v = self.value()?;
            a.push(v);
            self.ws();
            match self.peek() {
                Some(',') => {
                    self.i += 1;
                }
                Some(']') => {
                    self.i += 1;
                    break;
                }
                _ => return Err(format!("expected , or ] at {}", self.i)),
            }
        }
        Ok(Json::Arr(a))
    }

    fn str(&mut self) -> Result<String, String> {
        self.expect('"')?;
        let mut s = String::new();
        loop {
            match self.peek() {
                None => return Err("unterminated string".into()),
                Some('"') => {
                    self.i += 1;
                    break;
                }
                Some('\\') => {
                    self.i += 1;
                    let c = self.peek().ok_or("bad escape")?;
                    self.i += 1;
                    match c {
                        'n' => s.push('\n'),
                        'r' => s.push('\r'),
                        't' => s.push('\t'),
                        '"' => s.push('"'),
                        '\\' => s.push('\\'),
                        'u' => {
                            let mut code = 0u32;
                            for _ in 0..4 {
                                let d = self.peek().ok_or("bad \\u")?;
                                code = code * 16 + d as u32;
                                self.i += 1;
                            }
                            s.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        }
                        o => s.push(o),
                    }
                }
                Some(c) => {
                    s.push(c);
                    self.i += 1;
                }
            }
        }
        Ok(s)
    }

    fn num(&mut self) -> Result<Json, String> {
        let start = self.i;
        if self.peek() == Some('-') {
            self.i += 1;
        }
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() || c == '.' || c == 'e' || c == 'E' || c == '+' || c == '-' {
                self.i += 1;
            } else {
                break;
            }
        }
        let s: String = self.s[start..self.i].iter().collect();
        s.parse::<f64>().map(Json::Num).map_err(|_| format!("bad number '{s}'"))
    }
}

/// Parse a URL query string (`a=1&b=2`) into a map. Keys are percent-decoded
/// minimally (only '+'->space and %XX for ASCII range is enough here).
pub fn parse_query(q: &str) -> std::collections::HashMap<String, String> {
    let mut m = std::collections::HashMap::new();
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let mut it = pair.splitn(2, '=');
        let k = it.next().unwrap_or("");
        let v = it.next().unwrap_or("");
        m.insert(decode(k), decode(v));
    }
    m
}

fn decode(s: &str) -> String {
    let mut out = String::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let h = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("00");
                if let Ok(v) = u8::from_str_radix(h, 16) {
                    out.push(v as char);
                    i += 3;
                } else {
                    out.push(b[i] as char);
                    i += 1;
                }
            }
            b'+' => {
                out.push(' ');
                i += 1;
            }
            c => {
                out.push(c as char);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_roundtrip() {
        let mut o = Json::obj();
        o.set("a", Json::Num(1.0));
        o.set("b", Json::Str("hi".into()));
        o.set("c", Json::Arr(vec![Json::Num(2.0), Json::Bool(true)]));
        let s = o.render();
        assert_eq!(s, r#"{"a":1,"b":"hi","c":[2,true]}"#);
        let p = Json::parse(&s).unwrap();
        assert_eq!(p.get("a").and_then(|v| v.as_u64()), Some(1));
        assert_eq!(p.get("b").and_then(|v| v.as_str()), Some("hi"));
    }

    #[test]
    fn query_parse() {
        let m = parse_query("addr=0x03000000&len=16");
        assert_eq!(m.get("addr").map(|s| s.as_str()), Some("0x03000000"));
        assert_eq!(m.get("len").map(|s| s.as_str()), Some("16"));
    }

    #[test]
    fn parse_nested() {
        let j = Json::parse(r#"{"k":[1,2,3],"s":"x"}"#).unwrap();
        assert_eq!(j.get("k").unwrap().as_u64(), None);
        let arr = j.get("k").unwrap();
        if let Json::Arr(a) = arr {
            assert_eq!(a.len(), 3);
        } else {
            panic!();
        }
    }
}
