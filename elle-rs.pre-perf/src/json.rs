//! Strict JSON <-> q conversion (`.j.j` / `.j.k`).
//!
//! No external crates: a small recursive-descent parser validates the whole
//! input and any malformed document becomes `QError::new("type")`.

use crate::error::{QError, Result};
use crate::value::{Type, Value};

fn type_err<T>() -> Result<T> {
    Err(QError::new("type"))
}

/// Encode a q value as strict JSON.
pub fn encode(v: &Value) -> Result<String> {
    match v {
        Value::Bool(b) => Ok(if *b { "true" } else { "false" }.into()),
        Value::Byte(x) => Ok(x.to_string()),
        Value::Short(x) => Ok(x.to_string()),
        Value::Int(x) => Ok(x.to_string()),
        Value::Long(x) => Ok(x.to_string()),
        Value::Date(x) => Ok(x.to_string()),
        Value::Time(x) => Ok(x.to_string()),
        Value::Timestamp(x) => Ok(x.to_string()),
        Value::Real(x) => json_number(*x as f64),
        Value::Float(x) => json_number(*x),
        Value::Char(c) => Ok(escape_json(&c.to_string())),
        Value::Tree(xs) => encode(&Value::List(xs.clone())),
        Value::Attr(_, inner) => encode(inner),
        Value::Sym(s) => Ok(escape_json(s)),
        Value::Null(_) => Ok("null".into()),
        Value::VecB(v) => {
            let parts: Vec<String> = v.iter().map(|b| if *b { "true" } else { "false" }.into()).collect();
            Ok(format!("[{}]", parts.join(",")))
        }
        Value::VecG(v) => Ok(format!("[{}]", v.iter().map(u8::to_string).collect::<Vec<_>>().join(","))),
        Value::VecH(v) => Ok(format!("[{}]", v.iter().map(i16::to_string).collect::<Vec<_>>().join(","))),
        Value::VecI(v) => Ok(format!("[{}]", v.iter().map(i32::to_string).collect::<Vec<_>>().join(","))),
        Value::VecJ(v) => Ok(format!("[{}]", v.iter().map(i64::to_string).collect::<Vec<_>>().join(","))),
        Value::VecD(v) => Ok(format!("[{}]", v.iter().map(i32::to_string).collect::<Vec<_>>().join(","))),
        Value::VecT(v) => Ok(format!("[{}]", v.iter().map(i64::to_string).collect::<Vec<_>>().join(","))),
        Value::VecP(v) => Ok(format!("[{}]", v.iter().map(i128::to_string).collect::<Vec<_>>().join(","))),
        Value::VecE(v) => {
            let mut parts = Vec::with_capacity(v.len());
            for &x in v { parts.push(json_number(x as f64)?); }
            Ok(format!("[{}]", parts.join(",")))
        }
        Value::VecF(v) => {
            let mut parts = Vec::with_capacity(v.len());
            for &x in v { parts.push(json_number(x)?); }
            Ok(format!("[{}]", parts.join(",")))
        }
        Value::VecC(v) => Ok(escape_json(&v.iter().collect::<String>())),
        Value::VecS(v) => Ok(format!("[{}]", v.iter().map(|s| escape_json(s)).collect::<Vec<_>>().join(","))),
        Value::List(v) => {
            let mut parts = Vec::with_capacity(v.len());
            for x in v { parts.push(encode(x)?); }
            Ok(format!("[{}]", parts.join(",")))
        }
        Value::Nil => Ok("[]".into()),
        Value::Dict(k, v) => encode_object(&k.elements(), &v.elements()),
        Value::Table(d) => encode_table(d, None),
        Value::KeyedTable(k, v) => encode_table(k, Some(v)),
        Value::Function(_) | Value::Verb(_) => type_err(),
    }
}

fn json_number(x: f64) -> Result<String> {
    if !x.is_finite() { return type_err(); }
    if x == 0.0 { return Ok("0".into()); }
    Ok(format!("{}", x))
}

fn json_key(v: &Value) -> String {
    match v {
        Value::Sym(s) => s.clone(),
        Value::VecC(v) => v.iter().collect(),
        Value::Char(c) => c.to_string(),
        other => crate::format::show(other),
    }
}

fn encode_object(keys: &[Value], values: &[Value]) -> Result<String> {
    let mut parts = Vec::with_capacity(keys.len());
    for (i, k) in keys.iter().enumerate() {
        let val = values.get(i).unwrap_or(&Value::Null(Type::List));
        parts.push(format!("{}:{}", escape_json(&json_key(k)), encode(val)?));
    }
    Ok(format!("{{{}}}", parts.join(",")))
}

fn encode_table(d: &Value, extra: Option<&Value>) -> Result<String> {
    fn columns_of(d: &Value) -> Result<(Vec<String>, Vec<Value>)> {
        if let Value::Dict(k, v) = d {
            let names = k.elements().iter().map(json_key).collect::<Vec<_>>();
            let cols = v.elements();
            if names.len() == cols.len() && !names.is_empty() { return Ok((names, cols)); }
        }
        type_err()
    }
    let (mut names, mut cols) = columns_of(d)?;
    if let Some(e) = extra {
        let (n, c) = columns_of(e)?;
        names.extend(n);
        cols.extend(c);
    }
    let n = cols.iter().map(|c| c.count()).max().unwrap_or(0);
    let mut rows = Vec::with_capacity(n);
    for r in 0..n {
        let mut fields = Vec::with_capacity(names.len());
        for (i, name) in names.iter().enumerate() {
            let elems = cols[i].elements();
            let cell = if elems.len() == 1 && n == 1 { &elems[0] }
                       else { elems.get(r).unwrap_or(&Value::Null(Type::List)) };
            fields.push(format!("{}:{}", escape_json(name), encode(cell)?));
        }
        rows.push(format!("{{{}}}", fields.join(",")));
    }
    Ok(format!("[{}]", rows.join(",")))
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Decode strict JSON into q values.  Malformed input yields `'type`.
pub fn decode(s: &str) -> Result<Value> {
    let mut p = Parser { bytes: s.as_bytes(), pos: 0 };
    p.skip_ws();
    let v = p.value()?;
    p.skip_ws();
    if p.pos != p.bytes.len() { return type_err(); }
    Ok(v)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn byte(&mut self) -> Result<u8> {
        let b = *self.bytes.get(self.pos).ok_or_else(|| QError::new("type"))?;
        self.pos += 1;
        Ok(b)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) { self.pos += 1; }
    }

    fn value(&mut self) -> Result<Value> {
        self.skip_ws();
        match self.peek() {
            Some(b'"') => Ok(Value::Sym(self.string()?)),
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b't') => { self.literal(b"true")?; Ok(Value::Bool(true)) }
            Some(b'f') => { self.literal(b"false")?; Ok(Value::Bool(false)) }
            Some(b'n') => { self.literal(b"null")?; Ok(Value::Null(Type::List)) }
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => type_err(),
        }
    }

    fn literal(&mut self, word: &[u8]) -> Result<()> {
        if self.bytes.get(self.pos..self.pos + word.len()) == Some(word) {
            self.pos += word.len();
            Ok(())
        } else {
            type_err()
        }
    }

    fn string(&mut self) -> Result<String> {
        if self.byte()? != b'"' { return type_err(); }
        let mut out: Vec<u8> = Vec::new();
        loop {
            let b = self.byte()?;
            match b {
                b'"' => break,
                b'\\' => {
                    let e = self.byte()?;
                    match e {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let cp = self.hex4()?;
                            let cp = if (0xd800..=0xdbff).contains(&cp) {
                                if self.byte()? != b'\\' || self.byte()? != b'u' { return type_err(); }
                                let lo = self.hex4()?;
                                if !(0xdc00..=0xdfff).contains(&lo) { return type_err(); }
                                0x10000 + ((cp - 0xd800) << 10) + (lo - 0xdc00)
                            } else if (0xdc00..=0xdfff).contains(&cp) {
                                return type_err();
                            } else { cp };
                            let ch = char::from_u32(cp).ok_or_else(|| QError::new("type"))?;
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return type_err(),
                    }
                }
                0x00..=0x1f => return type_err(),
                _ => out.push(b),
            }
        }
        String::from_utf8(out).map_err(|_| QError::new("type"))
    }

    fn hex4(&mut self) -> Result<u32> {
        let mut v = 0u32;
        for _ in 0..4 {
            let b = self.byte()?;
            let d = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return type_err(),
            };
            v = v * 16 + d as u32;
        }
        Ok(v)
    }

    fn number(&mut self) -> Result<Value> {
        let start = self.pos;
        if self.peek() == Some(b'-') { self.pos += 1; }
        match self.peek() {
            Some(b'0') => { self.pos += 1; }
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) { self.pos += 1; }
            }
            _ => return type_err(),
        }
        let mut float = false;
        if self.peek() == Some(b'.') {
            float = true;
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) { return type_err(); }
            while matches!(self.peek(), Some(b'0'..=b'9')) { self.pos += 1; }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) { self.pos += 1; }
            if !matches!(self.peek(), Some(b'0'..=b'9')) { return type_err(); }
            while matches!(self.peek(), Some(b'0'..=b'9')) { self.pos += 1; }
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| QError::new("type"))?;
        if !float {
            if let Ok(i) = text.parse::<i64>() { return Ok(Value::Long(i)); }
        }
        let f: f64 = text.parse().map_err(|_| QError::new("type"))?;
        if !f.is_finite() { return type_err(); }
        Ok(Value::Float(f))
    }

    fn array(&mut self) -> Result<Value> {
        if self.byte()? != b'[' { return type_err(); }
        self.skip_ws();
        if self.peek() == Some(b']') { self.pos += 1; return Ok(Value::Nil); }
        let mut items = Vec::new();
        loop {
            items.push(self.value()?);
            self.skip_ws();
            match self.byte()? {
                b']' => break,
                b',' => { self.skip_ws(); if self.peek() == Some(b']') { return type_err(); } }
                _ => return type_err(),
            }
        }
        Ok(Value::from_elements(items))
    }

    fn object(&mut self) -> Result<Value> {
        if self.byte()? != b'{' { return type_err(); }
        self.skip_ws();
        let mut keys = Vec::new();
        let mut values = Vec::new();
        if self.peek() == Some(b'}') { self.pos += 1; return Ok(empty_dict()); }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') { return type_err(); }
            keys.push(Value::Sym(self.string()?));
            self.skip_ws();
            if self.byte()? != b':' { return type_err(); }
            values.push(self.value()?);
            self.skip_ws();
            match self.byte()? {
                b'}' => break,
                b',' => { self.skip_ws(); if self.peek() == Some(b'}') { return type_err(); } }
                _ => return type_err(),
            }
        }
        Ok(Value::Dict(Box::new(Value::from_elements(keys)), Box::new(Value::List(values))))
    }
}

fn empty_dict() -> Value {
    Value::Dict(Box::new(Value::Nil), Box::new(Value::Nil))
}
