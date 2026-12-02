//! Console / parse-tree rendering for q values.
//!
//! The formatting here mirrors the recovered `elle -q` artifact captured in
//! `elle/tests/elle_validation_full.out`.  In particular this build prints
//! 32-bit reals with an `f` suffix (not the modern `e` suffix) and 64-bit
//! floats without any suffix.

use crate::ast::Expr;
use crate::value::{Adverb, Attribute, FuncKind, Type, Value};

/// Render a value the way the q console does.
pub fn show(v: &Value) -> String {
    show_at(v, 0)
}

/// Render a `-5!` parse tree: operator first, arguments one per line.
pub fn show_tree(v: &Value) -> String {
    match v {
        Value::List(items) => items
            .iter()
            .enumerate()
            .map(|(i, item)| tree_inline(item, i == 0))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => show(v),
    }
}

/// q's floating point rendering (six decimals, seven for magnitudes < 1).
pub fn qfloat(v: f64) -> String {
    if v.is_nan() {
        return "0n".into();
    }
    if v.is_infinite() {
        return if v.is_sign_negative() { "-0w" } else { "0w" }.into();
    }
    let raw = if v.abs() < 1.0 {
        format!("{:.7}", v)
    } else {
        format!("{:.6}", v)
    };
    trim_zeros(&raw)
}

/// Real (32-bit) rendering.  This build uses `f`, matching the validation
/// corpus (`3f`, `1 2 2 2f`, ...), even though modern q uses `e`.
pub fn qreal(v: f32) -> String {
    format!("{}f", qfloat(v as f64))
}

// ---------------------------------------------------------------------------
// core renderer
// ---------------------------------------------------------------------------

fn show_at(v: &Value, depth: usize) -> String {
    match v {
        Value::Bool(b) => if *b { "1b".into() } else { "0b".into() },
        Value::Byte(b) => format!("0x{:02x}", b),
        Value::Short(x) => format!("{}h", x),
        Value::Int(x) => format!("{}i", x),
        Value::Long(x) => x.to_string(),
        Value::Real(x) => qreal(*x),
        Value::Float(x) => qfloat(*x),
        Value::Char(c) => format!("\"{}\"", c),
        Value::Sym(s) => sym_atom(s),
        Value::Date(d) => date_string(*d as i64),
        Value::Time(t) => time_string(*t, 3),
        Value::Timestamp(t) => {
            let days = (*t / 86_400_000_000_000) as i64;
            let rem = (*t % 86_400_000_000_000) as i64;
            format!("{}T{}", date_string(days), time_string(rem, 3))
        }
        Value::Null(t) => null_string(*t),

        Value::VecB(v) => {
            if v.is_empty() {
                "0b".into()
            } else {
                v.iter().map(|b| if *b { '1' } else { '0' }).collect::<String>() + "b"
            }
        }
        Value::VecG(v) => {
            let mut s = String::from("0x");
            for b in v { s.push_str(&format!("{:02x}", b)); }
            s
        }
        Value::VecH(v) => numeric_vector(v, "h", depth),
        Value::VecI(v) => numeric_vector(v, "i", depth),
        Value::VecJ(v) => plain_vector(v, depth),
        Value::VecE(v) => {
            let mut parts: Vec<String> = v.iter().map(|&x| qfloat(x as f64)).collect();
            if let Some(last) = parts.last_mut() { last.push('f'); }
            join_vector(&parts, depth)
        }
        Value::VecF(v) => {
            let parts: Vec<String> = v.iter().map(|&x| qfloat(x)).collect();
            join_vector(&parts, depth)
        }
        Value::VecC(v) => {
            // q escapes embedded double quotes and backslashes when printing
            // a char vector (e.g. `.j.j` returns a string containing quotes).
            let mut s = String::new();
            for c in v {
                match c {
                    '"' => s.push_str("\\\""),
                    '\\' => s.push_str("\\\\"),
                    '\n' => s.push_str("\\n"),
                    '\t' => s.push_str("\\t"),
                    other => s.push(*other),
                }
            }
            if v.is_empty() { "\"\"".into() }
            else if v.len() == 1 { format!(",\"{}\"", s) }
            else { format!("\"{}\"", s) }
        }
        Value::VecS(v) => {
            if v.is_empty() { "`".into() }
            else {
                let parts: Vec<String> = v.iter().map(|s| sym_atom(s)).collect();
                parts.join("")
            }
        }
        Value::VecD(v) => {
            let parts: Vec<String> = v.iter().map(|&d| date_string(d as i64)).collect();
            join_vector(&parts, depth)
        }
        Value::VecT(v) => {
            let parts: Vec<String> = v.iter().map(|&t| time_string(t, 3)).collect();
            join_vector(&parts, depth)
        }
        Value::VecP(v) => {
            let parts: Vec<String> = v.iter().map(|t| {
                let days = (*t / 86_400_000_000_000) as i64;
                let rem = (*t % 86_400_000_000_000) as i64;
                format!("{}T{}", date_string(days), time_string(rem, 3))
            }).collect();
            join_vector(&parts, depth)
        }

        Value::List(items) => show_list(items, depth),
        Value::Tree(items) => show_tree(&Value::List(items.clone())),
        Value::Attr(attr, inner) => {
            let s = show_at(inner, depth);
            if s.starts_with('`') {
                format!("{}{}", attr.prefix(), &s[1..])
            } else {
                format!("{}{}", attr.prefix(), s)
            }
        }
        Value::Dict(k, v) => show_dict(k, v, depth),
        Value::Table(d) => show_table(d, None),
        Value::KeyedTable(k, v) => show_keyed_table(k, v),
        Value::Function(f) => match &f.kind {
            FuncKind::Native(_) => f.name.clone(),
            FuncKind::Lambda { params, body } => {
                let b = expr_source(body);
                if params.is_empty() || (params.len() == 1 && params[0] == "x") {
                    format!("{{{}}}", b)
                } else {
                    format!("{{[{}] {}}}", params.join(";"), b)
                }
            }
            FuncKind::Projected { base, args } => {
                let inside = args.iter().map(|a| match a {
                    Some(x) => show_at(x, depth + 1),
                    None => String::new(),
                }).collect::<Vec<_>>().join(";");
                format!("{}[{}]", show_at(base, depth + 1), inside)
            }
            FuncKind::Adverb { base, kind, right } => {
                let suffix = match kind {
                    Adverb::Each => "'", Adverb::Over => "/", Adverb::Scan => "\\",
                    Adverb::Prior => "':", Adverb::EachLeft => "\\:", Adverb::EachRight => "/:",
                };
                match right {
                    Some(r) => format!("{}{} {}", show_at(base, depth + 1), suffix, show_at(r, depth + 1)),
                    None => format!("{}{}", show_at(base, depth + 1), suffix),
                }
            }
            FuncKind::Compose { first, second } => {
                format!("{}@{}", show_at(first, depth + 1), show_at(second, depth + 1))
            }
        },
        Value::Verb(s) => s.clone(),
        Value::Nil => "()".into(),
    }
}

fn sym_atom(s: &str) -> String {
    if s.is_empty() { "`".into() } else { format!("`{}", s) }
}

fn null_string(t: Type) -> String {
    match t {
        Type::Bool => "0b".into(),
        Type::Byte => "0x00".into(),
        Type::Short | Type::Int | Type::Long => "0N".into(),
        Type::Real | Type::Float => "0n".into(),
        Type::Char => "\"\"".into(),
        Type::Sym => "`".into(),
        Type::Date => "0Nd".into(),
        Type::Time => "0Nt".into(),
        Type::Timestamp => "0Np".into(),
        Type::List | Type::Null => "()".into(),
        _ => "0N".into(),
    }
}

fn plain_vector<T: std::fmt::Display>(v: &[T], depth: usize) -> String {
    let parts: Vec<String> = v.iter().map(|x| x.to_string()).collect();
    join_vector(&parts, depth)
}

/// q appends the type letter only to the last element of a typed vector.
fn numeric_vector<T: std::fmt::Display>(v: &[T], suffix: &str, depth: usize) -> String {
    let mut parts: Vec<String> = v.iter().map(|x| x.to_string()).collect();
    if let Some(last) = parts.last_mut() { last.push_str(suffix); }
    join_vector(&parts, depth)
}

/// Join rendered vector elements.  A single-element numeric/symbol vector is
/// shown with q's leading comma (`,5`), which distinguishes it from an atom.
fn join_vector(parts: &[String], depth: usize) -> String {
    let _ = depth;
    match parts.len() {
        0 => "()".into(),
        1 => format!(",{}", parts[0]),
        _ => parts.join(" "),
    }
}

fn show_list(items: &[Value], depth: usize) -> String {
    if items.is_empty() {
        return "()".into();
    }
    if items.len() == 1 {
        return format!(",{}", show_at(&items[0], depth + 1));
    }
    let multiline = items.iter().any(|x| is_vector(x) || is_multiline(x));
    let rendered: Vec<String> = items.iter().map(|x| show_at(x, depth + 1)).collect();
    if multiline { rendered.join("\n") } else { rendered.join(" ") }
}

fn is_vector(v: &Value) -> bool {
    matches!(v, Value::VecB(_) | Value::VecG(_) | Value::VecH(_) | Value::VecI(_)
        | Value::VecJ(_) | Value::VecE(_) | Value::VecF(_) | Value::VecC(_)
        | Value::VecS(_) | Value::VecD(_) | Value::VecT(_) | Value::VecP(_))
}

fn is_multiline(v: &Value) -> bool {
    match v {
        Value::List(items) => items.iter().any(|x| is_vector(x) || is_multiline(x)),
        Value::Dict(_, _) | Value::Table(_) | Value::KeyedTable(_, _) => true,
        _ => false,
    }
}

fn key_string(v: &Value) -> String {
    match v {
        Value::Sym(s) => s.clone(),
        Value::VecC(v) => v.iter().collect(),
        Value::Char(c) => c.to_string(),
        other => show_at(other, 0),
    }
}

fn show_dict(k: &Value, v: &Value, depth: usize) -> String {
    let keys = k.elements();
    let values = v.elements();
    if keys.is_empty() {
        return "()".into();
    }
    let keys: Vec<String> = keys.iter().map(key_string).collect();
    let width = keys.iter().map(|s| s.chars().count()).max().unwrap_or(0);
    let rendered: Vec<String> = values.iter().map(|x| show_at(x, depth + 1)).collect();
    let mut lines = Vec::with_capacity(keys.len());
    for i in 0..keys.len() {
        let pad = width - keys[i].chars().count();
        let val = rendered.get(i).cloned().unwrap_or_default();
        lines.push(format!("{}{}| {}", keys[i], " ".repeat(pad), val));
    }
    lines.join("\n")
}

/// Extract `(column names, columns)` from a table's backing dictionary.
fn columns_of(d: &Value) -> Option<(Vec<String>, Vec<Value>)> {
    if let Value::Dict(k, v) = d {
        let names: Vec<String> = k.elements().iter().map(key_string).collect();
        let cols: Vec<Value> = v.elements();
        if !names.is_empty() && names.len() == cols.len() {
            return Some((names, cols));
        }
    }
    None
}

fn cells(cols: &[Value], row: usize, n: usize) -> Vec<String> {
    cols.iter().map(|c| {
        let elems = c.elements();
        let v = if elems.len() == 1 && n == 1 { elems.first() } else { elems.get(row) };
        match v {
            // In a table, symbols are displayed without the leading backtick.
            Some(Value::Sym(s)) => s.clone(),
            Some(x) => show(x),
            None => String::new(),
        }
    }).collect()
}

fn show_table(d: &Value, _unused: Option<()>) -> String {
    let Some((names, cols)) = columns_of(d) else { return "()".into(); };
    if cols.is_empty() { return "()".into(); }
    let n = cols.iter().map(|c| c.count()).max().unwrap_or(0);
    let mut rows = Vec::with_capacity(n);
    for r in 0..n { rows.push(cells(&cols, r, n)); }
    let mut widths: Vec<usize> = names.iter().map(|s| s.chars().count()).collect();
    for row in &rows {
        for (i, cell) in row.iter().enumerate() {
            if let Some(w) = widths.get_mut(i) { *w = (*w).max(cell.chars().count()); }
        }
    }
    let header = names.iter().enumerate()
        .map(|(i, s)| format!("{}{}", s, " ".repeat(widths.get(i).copied().unwrap_or(0) - s.chars().count())))
        .collect::<Vec<_>>().join(" ");
    let sep = "-".repeat(header.chars().count());
    let mut lines = vec![header, sep];
    for row in rows {
        lines.push(row.iter().enumerate()
            .map(|(i, cell)| format!("{}{}", cell, " ".repeat(widths.get(i).copied().unwrap_or(0) - cell.chars().count())))
            .collect::<Vec<_>>().join(" "));
    }
    lines.join("\n")
}

fn show_keyed_table(k: &Value, v: &Value) -> String {
    let kd = if let Value::Table(d) = k { &**d } else { k };
    let vd = if let Value::Table(d) = v { &**d } else { v };
    let (kn, kc) = columns_of(kd).unwrap_or_default();
    let (vn, vc) = columns_of(vd).unwrap_or_default();
    if kn.is_empty() && vn.is_empty() { return "()".into(); }
    let n = kc.iter().chain(vc.iter()).map(|c| c.count()).max().unwrap_or(0);
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(n);
    for r in 0..n {
        let mut row = cells(&kc, r, n);
        row.extend(cells(&vc, r, n));
        rows.push(row);
    }
    let mut widths: Vec<usize> = kn.iter().chain(vn.iter()).map(|s| s.chars().count()).collect();
    for row in &rows {
        for (i, cell) in row.iter().enumerate() {
            if let Some(w) = widths.get_mut(i) { *w = (*w).max(cell.chars().count()); }
        }
    }
    let pad = |s: &str, w: usize| format!("{}{}", s, " ".repeat(w.saturating_sub(s.chars().count())));
    let mut header_parts: Vec<String> = kn.iter().enumerate()
        .map(|(i, s)| pad(s, widths.get(i).copied().unwrap_or(0))).collect();
    let header = if kn.is_empty() {
        vn.iter().enumerate().map(|(i, s)| pad(s, widths.get(i).copied().unwrap_or(0)))
            .collect::<Vec<_>>().join(" ")
    } else {
        let left = header_parts.join(" ");
        let right = vn.iter().enumerate()
            .map(|(i, s)| pad(s, widths.get(kn.len() + i).copied().unwrap_or(0)))
            .collect::<Vec<_>>().join(" ");
        format!("{}| {}", left, right)
    };
    header_parts.clear();
    let sep = if kn.is_empty() {
        "-".repeat(header.chars().count())
    } else {
        let lw = widths.iter().take(kn.len()).copied().sum::<usize>() + kn.len().saturating_sub(1);
        format!("{}| {}", "-".repeat(lw), "-".repeat(widths.iter().skip(kn.len()).copied().sum::<usize>() + vn.len().saturating_sub(1)))
    };
    let mut lines = vec![header, sep];
    for row in rows {
        let rendered: Vec<String> = row.iter().enumerate()
            .map(|(i, cell)| pad(cell, widths.get(i).copied().unwrap_or(0))).collect();
        let line = if kn.is_empty() {
            rendered.join(" ")
        } else {
            format!("{}| {}", rendered[..kn.len()].join(" "), rendered[kn.len()..].join(" "))
        };
        lines.push(line);
    }
    lines.join("\n")
}

// ---------------------------------------------------------------------------
// parse-tree helpers
// ---------------------------------------------------------------------------

fn tree_inline(v: &Value, first: bool) -> String {
    match v {
        Value::Sym(s) if first && !s.is_empty() => s.clone(),
        Value::List(items) => {
            if items.is_empty() { "()".into() }
            else if items.len() == 1 {
                format!(",{}", tree_inline(&items[0], false))
            } else {
                let parts: Vec<String> = items.iter().enumerate()
                    .map(|(i, x)| tree_inline(x, i == 0)).collect();
                format!("({})", parts.join(";"))
            }
        }
        other => show(other),
    }
}

// ---------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------

fn trim_zeros(s: &str) -> String {
    if !s.contains('.') { return s.to_string(); }
    let mut t = s.trim_end_matches('0').trim_end_matches('.').to_string();
    if t.is_empty() || t == "-" { t = "0".into(); }
    t
}

/// Days since 2000-01-01 -> `YYYY.MM.DD` (proleptic Gregorian).
fn date_string(days: i64) -> String {
    // q `date` is days since 2000-01-01; the civil algorithm below is based
    // on 1970-01-01 (719_468), so add the 10_957 intervening days.
    let z = days + 730_425;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{:04}.{:02}.{:02}", year, m, d)
}

/// Milliseconds since midnight -> `HH:MM:SS.mmm`.
fn time_string(ms: i64, precision: usize) -> String {
    let day = 86_400_000i64;
    let ms = ms.rem_euclid(day);
    let h = ms / 3_600_000;
    let m = (ms % 3_600_000) / 60_000;
    let s = (ms % 60_000) / 1_000;
    let frac = ms % 1_000;
    if precision > 0 {
        format!("{:02}:{:02}:{:02}.{:03}", h, m, s, frac)
    } else {
        format!("{:02}:{:02}:{:02}", h, m, s)
    }
}

/// Render an AST node as concise q source, for lambda display only.
fn expr_source(e: &Expr) -> String {
    match e {
        Expr::Lit(v) => show(v),
        Expr::Var(s) | Expr::Verb(s) => s.clone(),
        Expr::List(xs) => format!("({})", xs.iter().map(expr_source).collect::<Vec<_>>().join(";")),
        Expr::Vector(xs) => xs.iter().map(expr_source).collect::<Vec<_>>().join(" "),
        Expr::Call(f, args) => format!("{}[{}]", expr_source(f),
            args.iter().map(expr_source).collect::<Vec<_>>().join(";")),
        Expr::Lambda { params, body } => {
            let b = expr_source(body);
            if params.is_empty() || (params.len() == 1 && params[0] == "x") { format!("{{{}}}", b) }
            else { format!("{{[{}] {}}}", params.join(";"), b) }
        }
        Expr::Assign { name, value, .. } => format!("{}:{}", name, expr_source(value)),
        Expr::Cond { branches, otherwise } => {
            let mut parts = Vec::new();
            for (c, t) in branches { parts.push(expr_source(c)); parts.push(expr_source(t)); }
            parts.push(expr_source(otherwise));
            format!("$[{}]", parts.join(";"))
        }
        Expr::Sequence(xs) => xs.iter().map(expr_source).collect::<Vec<_>>().join(";"),
        Expr::Placeholder => String::new(),
        other => format!("{:?}", other),
    }
}
