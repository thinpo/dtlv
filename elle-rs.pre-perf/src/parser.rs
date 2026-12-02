//! Recursive-descent parser for the q dialect.
//!
//! q has no operator precedence: every infix operator has the same binding
//! power and associates to the right.  Application by juxtaposition (`f x`)
//! and vector formation from adjacent atoms (`1 2 3`) are handled in the same
//! loop, so `2+3*4` becomes `2+(3*4)` and `f 1 2` becomes `f[1 2]`.

use crate::ast::{
    ControlKind, Expr, Sql, SqlColumn, SqlKind,
};
use crate::error::{QError, Result};
use crate::lexer::{tokenize, Token};
use crate::value::{Adverb, Type, Value};

fn syntax() -> QError {
    QError::new("syntax")
}

/// Parse a whole source fragment into top-level expressions.  Newlines and
/// top-level semicolons separate expressions.
pub fn parse(src: &str) -> Result<Vec<Expr>> {
    let mut p = Parser { toks: tokenize(src), pos: 0, stops: Vec::new(), stop_tokens: Vec::new() };
    let mut out = Vec::new();
    loop {
        p.skip_separators();
        if p.eof() { break; }
        let e = p.parse_expr()?;
        out.push(e);
        if p.eof() { break; }
        match p.peek() {
            Some(Token::Newline) | Some(Token::Semicolon) => {}
            _ => return Err(syntax()),
        }
    }
    Ok(out)
}

/// Parse exactly one expression.
pub fn parse_one(src: &str) -> Result<Expr> {
    let mut xs = parse(src)?;
    if xs.len() == 1 { Ok(xs.remove(0)) } else { Err(syntax()) }
}

struct Parser {
    toks: Vec<Token>,
    pos: usize,
    /// Identifier names that terminate an expression (q-SQL keywords).
    stops: Vec<String>,
    /// Additional tokens that terminate an expression (e.g. `,` in SQL column lists).
    stop_tokens: Vec<Token>,
}

impl Parser {
    fn eof(&self) -> bool { self.pos >= self.toks.len() }
    fn peek(&self) -> Option<&Token> { self.toks.get(self.pos) }
    fn peek2(&self) -> Option<&Token> { self.toks.get(self.pos + 1) }
    fn bump(&mut self) -> Option<Token> {
        let t = self.toks.get(self.pos).cloned();
        if t.is_some() { self.pos += 1; }
        t
    }
    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Some(Token::Newline)) { self.pos += 1; }
    }
    fn skip_separators(&mut self) {
        while matches!(self.peek(), Some(Token::Newline) | Some(Token::Semicolon)) {
            self.pos += 1;
        }
    }
    fn is_delim(t: &Token) -> bool {
        matches!(t, Token::Semicolon | Token::Newline
            | Token::RParen | Token::RBrack | Token::RBrace)
    }
    fn peek_is_stop(&self) -> bool {
        match self.peek() {
            Some(Token::Ident(s)) => self.stops.iter().any(|w| w == s),
            _ => false,
        }
    }

    /// Check if the next token is in the stop_tokens list (e.g. `,` in SQL column lists).
    fn peek_is_stop_token(&self) -> bool {
        match self.peek() {
            Some(t) => self.stop_tokens.iter().any(|s| s == t),
            _ => false,
        }
    }

    fn push_stop_token(&mut self, t: Token) { self.stop_tokens.push(t); }
    fn pop_stop_token(&mut self) { self.stop_tokens.pop(); }
    fn eat_ident(&mut self, word: &str) -> bool {
        if matches!(self.peek(), Some(Token::Ident(s)) if s == word) {
            self.pos += 1;
            true
        } else { false }
    }
    fn expect_close(&mut self, t: Token) -> Result<()> {
        if self.peek() == Some(&t) { self.pos += 1; Ok(()) } else { Err(syntax()) }
    }

    /// Tokens that can begin an expression.
    fn starts_expr(t: &Token) -> bool {
        matches!(t, Token::Number(_) | Token::Str(_) | Token::Symbol(_)
            | Token::Ident(_) | Token::Verb(_) | Token::Adverb(_)
            | Token::LParen | Token::LBrack | Token::LBrace | Token::System(_)
            | Token::Colon)
    }

    /// Values that can be applied by juxtaposition.
    fn callable(e: &Expr) -> bool {
        matches!(e, Expr::Var(_) | Expr::Verb(_) | Expr::Lambda { .. }
            | Expr::Call(_, _) | Expr::Adverb { .. })
    }

    fn word_adverb(s: &str) -> Option<Adverb> {
        match s {
            "each" => Some(Adverb::Each),
            "over" => Some(Adverb::Over),
            "scan" => Some(Adverb::Scan),
            "prior" => Some(Adverb::Prior),
            _ => None,
        }
    }
    fn word_verb(s: &str) -> bool {
        matches!(s, "in" | "within" | "div" | "mod" | "bin" | "like" | "and" | "or")
    }
    fn infix_verb(op: &str) -> bool {
        if op.ends_with(':') { return false; } // monadic-only derived verb
        matches!(op, "+" | "-" | "*" | "%" | "&" | "|" | "^" | "<" | ">"
            | "=" | "~" | "@" | "?" | "#" | "$" | "!" | "," | "_" | "."
            | "<=" | ">=" | "<>")
    }

    // ---- expression ----------------------------------------------------
    fn parse_expr(&mut self) -> Result<Expr> {
        let mut lhs = self.parse_prefix()?;
        loop {
            if self.eof() || self.peek_is_stop() || self.peek_is_stop_token() { break; }
            let t = match self.peek() { Some(t) => t.clone(), None => break };
            if Self::is_delim(&t) { break; }
            match t {
                Token::Colon => {
                    if let Expr::Var(name) = &lhs {
                        let nm = name.clone();
                        self.pos += 1;
                        let value = self.parse_expr()?;
                        lhs = Expr::Assign { name: nm, value: Box::new(value), global: false };
                    } else { return Err(syntax()); }
                }
                Token::DoubleColon => {
                    if let Expr::Var(name) = &lhs {
                        let nm = name.clone();
                        self.pos += 1;
                        let value = self.parse_expr()?;
                        lhs = Expr::Assign { name: nm, value: Box::new(value), global: true };
                    } else { return Err(syntax()); }
                }
                Token::Adverb(kind) => {
                    self.pos += 1;
                    let right = self.adverb_right()?;
                    lhs = Expr::Adverb { op: Box::new(lhs), kind, right };
                }
                Token::Ident(ref s) if Self::word_adverb(s).is_some() => {
                    let kind = Self::word_adverb(s).unwrap();
                    self.pos += 1;
                    let right = if self.eof() || Self::is_delim(self.peek().unwrap())
                        || self.peek_is_stop()
                    {
                        None
                    } else {
                        Some(Box::new(self.parse_expr()?))
                    };
                    lhs = Expr::Adverb { op: Box::new(lhs), kind, right };
                }
                Token::Ident(ref s) if Self::word_verb(s) => {
                    let op = s.clone();
                    self.pos += 1;
                    let rhs = self.parse_expr()?;
                    lhs = Expr::Call(Box::new(Expr::Verb(op)), vec![lhs, rhs]);
                }
                Token::Verb(ref op) if Self::infix_verb(op) => {
                    let op = op.clone();
                    self.pos += 1;
                    let rhs = self.parse_expr()?;
                    lhs = Expr::Call(Box::new(Expr::Verb(op)), vec![lhs, rhs]);
                }
                Token::LBrack => {
                    let args = self.parse_brackets()?;
                    lhs = Expr::Call(Box::new(lhs), args);
                }
                _ if Self::starts_expr(&t) && Self::callable(&lhs) => {
                    let arg = self.parse_expr()?;
                    lhs = Expr::Call(Box::new(lhs), vec![arg]);
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    /// Argument following a postfix adverb.  `f'[args]` uses the bracket
    /// contents; `f each x` / `+/x` use the following expression.
    fn adverb_right(&mut self) -> Result<Option<Box<Expr>>> {
        if self.eof() || self.peek_is_stop() { return Ok(None); }
        if matches!(self.peek(), Some(Token::LBrack)) {
            let args = self.parse_brackets()?;
            if args.is_empty() { return Ok(None); }
            let e = if args.len() == 1 {
                args.into_iter().next().unwrap()
            } else {
                Expr::List(args)
            };
            return Ok(Some(Box::new(e)));
        }
        if Self::is_delim(self.peek().unwrap()) { return Ok(None); }
        if !Self::starts_expr(self.peek().unwrap()) { return Ok(None); }
        Ok(Some(Box::new(self.parse_expr()?)))
    }

    // ---- prefix / primary ----------------------------------------------
    fn parse_prefix(&mut self) -> Result<Expr> {
        let t = match self.peek() { Some(t) => t.clone(), None => return Err(syntax()) };
        match t {
            Token::Number(_) | Token::Str(_) | Token::Symbol(_) => {
                let first = Expr::Lit(self.parse_literal()?);
                let mut items = vec![first];
                loop {
                    match self.peek() {
                        Some(Token::Number(_)) | Some(Token::Str(_)) | Some(Token::Symbol(_)) => {
                            items.push(Expr::Lit(self.parse_literal()?));
                        }
                        _ => break,
                    }
                }
                if items.len() == 1 { Ok(items.remove(0)) } else { Ok(Expr::Vector(items)) }
            }
            Token::Ident(s) => {
                match s.as_str() {
                    "select" => { self.pos += 1; self.parse_sql(SqlKind::Select) }
                    "update" => { self.pos += 1; self.parse_sql(SqlKind::Update) }
                    "delete" => { self.pos += 1; self.parse_sql(SqlKind::Delete) }
                    "exec" => { self.pos += 1; self.parse_sql(SqlKind::Exec) }
                    "if" | "do" | "while" if matches!(self.peek2(), Some(Token::LBrack)) => {
                        self.parse_control()
                    }
                    _ => { self.pos += 1; Ok(Expr::Var(s)) }
                }
            }
            Token::Verb(op) => {
                match op.as_str() {
                    "$" if matches!(self.peek2(), Some(Token::LBrack)) => self.parse_cond(),
                    "@" if matches!(self.peek2(), Some(Token::LBrack)) => self.parse_trap(false),
                    "." if matches!(self.peek2(), Some(Token::LBrack)) => self.parse_trap(true),
                    _ => {
                        self.pos += 1;
                        let take_arg = match self.peek() {
                            Some(t) => Self::starts_expr(t)
                                && !matches!(t, Token::Adverb(_))
                                && !self.peek_is_stop(),
                            None => false,
                        };
                        if take_arg {
                            let arg = self.parse_expr()?;
                            Ok(Expr::Call(Box::new(Expr::Verb(op)), vec![arg]))
                        } else {
                            Ok(Expr::Verb(op))
                        }
                    }
                }
            }
            Token::LParen => self.parse_parens(),
            Token::LBrace => self.parse_lambda(),
            Token::LBrack => {
                let args = self.parse_brackets()?;
                Ok(Expr::List(args))
            }
            Token::System(cmd) => {
                self.pos += 1;
                Ok(Expr::Call(
                    Box::new(Expr::Var("system".into())),
                    vec![Expr::Lit(Value::VecC(cmd.chars().collect()))],
                ))
            }
            Token::Adverb(kind) => {
                self.pos += 1;
                Ok(Expr::Verb(adverb_symbol(kind).to_string()))
            }
            Token::Colon => {
                self.pos += 1;
                Ok(Expr::Verb(":".into()))
            }
            _ => Err(syntax()),
        }
    }

    fn parse_literal(&mut self) -> Result<Value> {
        match self.bump() {
            Some(Token::Number(s)) => Ok(number_value(&s)),
            Some(Token::Str(chars)) => {
                if chars.len() == 1 {
                    Ok(Value::Char(chars[0]))
                } else {
                    Ok(Value::VecC(chars))
                }
            }
            Some(Token::Symbol(s)) => Ok(Value::Sym(s)),
            _ => Err(syntax()),
        }
    }

    // ---- brackets, parens, lambdas ------------------------------------
    fn parse_brackets(&mut self) -> Result<Vec<Expr>> {
        self.expect_close(Token::LBrack)?;
        let mut args = Vec::new();
        let mut after_semi = false;
        loop {
            self.skip_newlines();
            match self.peek().cloned() {
                Some(Token::RBrack) => {
                    if after_semi { args.push(Expr::Placeholder); }
                    break;
                }
                Some(Token::Semicolon) => {
                    self.pos += 1;
                    args.push(Expr::Placeholder);
                    after_semi = true;
                }
                None => return Err(syntax()),
                _ => {
                    let e = self.parse_expr()?;
                    args.push(e);
                    after_semi = false;
                    self.skip_newlines();
                    if matches!(self.peek(), Some(Token::Semicolon)) {
                        self.pos += 1;
                        after_semi = true;
                        continue;
                    }
                    break;
                }
            }
        }
        self.expect_close(Token::RBrack)?;
        Ok(args)
    }

    fn parse_parens(&mut self) -> Result<Expr> {
        self.expect_close(Token::LParen)?;
        self.skip_newlines();
        if matches!(self.peek(), Some(Token::RParen)) {
            self.pos += 1;
            return Ok(Expr::List(Vec::new()));
        }
        // `([] c1:...;c2:...)` table constructor.
        let mut is_table = false;
        if matches!(self.peek(), Some(Token::LBrack)) {
            is_table = true;
            self.pos += 1;
            if matches!(self.peek(), Some(Token::RBrack)) { self.pos += 1; }
        }
        let mut items = Vec::new();
        let mut after_semi = false;
        loop {
            self.skip_newlines();
            match self.peek().cloned() {
                Some(Token::RParen) => {
                    if after_semi { items.push(Expr::Placeholder); }
                    break;
                }
                None => return Err(syntax()),
                Some(Token::Semicolon) => {
                    self.pos += 1;
                    items.push(Expr::Placeholder);
                    after_semi = true;
                }
                _ => {
                    items.push(self.parse_expr()?);
                    after_semi = false;
                    self.skip_newlines();
                    if matches!(self.peek(), Some(Token::Semicolon)) {
                        self.pos += 1;
                        after_semi = true;
                        continue;
                    }
                    break;
                }
            }
        }
        self.expect_close(Token::RParen)?;
        if is_table {
            let mut cols = Vec::new();
            for item in items {
                match item {
                    Expr::Assign { name, value, .. } => cols.push((name, *value)),
                    other => cols.push((String::new(), other)),
                }
            }
            return Ok(Expr::Table(cols));
        }
        if items.len() == 1 { Ok(items.remove(0)) } else { Ok(Expr::List(items)) }
    }

    fn parse_lambda(&mut self) -> Result<Expr> {
        self.expect_close(Token::LBrace)?;
        self.skip_newlines();
        let mut params = Vec::new();
        if matches!(self.peek(), Some(Token::LBrack)) {
            self.pos += 1;
            loop {
                self.skip_newlines();
                if matches!(self.peek(), Some(Token::RBrack)) { break; }
                match self.bump() {
                    Some(Token::Ident(s)) => params.push(s),
                    _ => return Err(syntax()),
                }
                if matches!(self.peek(), Some(Token::Semicolon)) { self.pos += 1; }
                else { break; }
            }
            self.expect_close(Token::RBrack)?;
        }
        self.skip_newlines();
        let mut items = Vec::new();
        let mut after_semi = false;
        loop {
            self.skip_newlines();
            match self.peek().cloned() {
                Some(Token::RBrace) => {
                    if after_semi { items.push(Expr::Placeholder); }
                    break;
                }
                None => return Err(syntax()),
                Some(Token::Semicolon) => {
                    self.pos += 1;
                    items.push(Expr::Placeholder);
                    after_semi = true;
                }
                _ => {
                    items.push(self.parse_expr()?);
                    after_semi = false;
                    self.skip_newlines();
                    if matches!(self.peek(), Some(Token::Semicolon)) {
                        self.pos += 1;
                        after_semi = true;
                        continue;
                    }
                    break;
                }
            }
        }
        self.expect_close(Token::RBrace)?;
        let body = if items.is_empty() {
            Expr::Lit(Value::Nil)
        } else if items.len() == 1 {
            items.remove(0)
        } else {
            Expr::Sequence(items)
        };
        Ok(Expr::Lambda { params, body: Box::new(body) })
    }

    // ---- special bracketed forms ---------------------------------------
    fn parse_cond(&mut self) -> Result<Expr> {
        self.pos += 1; // skip `$`; `parse_brackets` consumes the `[`
        let mut items = self.parse_brackets()?;
        let otherwise = match items.pop() { Some(e) => e, None => return Err(syntax()) };
        let mut branches = Vec::new();
        let mut i = 0;
        while i + 1 < items.len() {
            branches.push((items[i].clone(), items[i + 1].clone()));
            i += 2;
        }
        if branches.is_empty() { return Err(syntax()); }
        Ok(Expr::Cond { branches, otherwise: Box::new(otherwise) })
    }

    fn parse_control(&mut self) -> Result<Expr> {
        let kind = match self.bump() {
            Some(Token::Ident(s)) if s == "if" => ControlKind::If,
            Some(Token::Ident(s)) if s == "do" => ControlKind::Do,
            Some(Token::Ident(s)) if s == "while" => ControlKind::While,
            _ => return Err(syntax()),
        };
        let args = self.parse_brackets()?;
        Ok(Expr::Control { kind, args })
    }

    fn parse_trap(&mut self, deep: bool) -> Result<Expr> {
        self.pos += 1; // `@` or `.`
        self.expect_close(Token::LBrack)?;
        let args = self.parse_brackets()?;
        Ok(Expr::Trap { deep, args })
    }

    // ---- q-SQL ----------------------------------------------------------
    fn parse_sql(&mut self, kind: SqlKind) -> Result<Expr> {
        self.skip_newlines();
        self.stops.push("from".into());
        self.stops.push("where".into());
        self.stops.push("by".into());
        let columns = self.parse_sql_columns()?;
        let by = if kind == SqlKind::Select && self.eat_ident("by") {
            self.parse_sql_columns()?
        } else {
            Vec::new()
        };
        if !self.eat_ident("from") { self.stops.clear(); return Err(syntax()); }
        self.skip_newlines();
        let table = match self.parse_expr() {
            Ok(e) => e,
            Err(e) => { self.stops.clear(); return Err(e); }
        };
        let where_ = if self.eat_ident("where") {
            self.skip_newlines();
            match self.parse_expr() {
                Ok(e) => Some(Box::new(e)),
                Err(e) => { self.stops.clear(); return Err(e); }
            }
        } else { None };
        self.stops.clear();
        Ok(Expr::Sql(Sql {
            kind,
            columns,
            by,
            table: Box::new(table),
            where_,
        }))
    }

    fn parse_sql_columns(&mut self) -> Result<Vec<SqlColumn>> {
        let mut cols = Vec::new();
        self.push_stop_token(Token::Verb(",".into()));
        loop {
            self.skip_newlines();
            if self.eof() || self.peek_is_stop() || self.peek_is_stop_token() || Self::is_delim(self.peek().unwrap()) {
                break;
            }
            let mut alias = None;
            if let Some(Token::Ident(name)) = self.peek() {
                if matches!(self.peek2(), Some(Token::Colon)) {
                    alias = Some(name.clone());
                    self.pos += 2;
                    self.skip_newlines();
                }
            }
            let expr = self.parse_expr()?;
            cols.push(SqlColumn { expr, alias });
            self.skip_newlines();
            if matches!(self.peek(), Some(Token::Verb(s)) if s == ",") {
                self.pos += 1;
                continue;
            }
            if matches!(self.peek(), Some(Token::Semicolon)) {
                self.pos += 1;
                continue;
            }
            break;
        }
        Ok(cols)
    }
}

fn adverb_symbol(k: Adverb) -> &'static str {
    match k {
        Adverb::Each => "'",
        Adverb::Over => "/",
        Adverb::Scan => "\\",
        Adverb::Prior => "':",
        Adverb::EachLeft => "\\:",
        Adverb::EachRight => "/:",
    }
}

// ---- literal conversion ------------------------------------------------
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn date_days(y: i64, m: i64, d: i64) -> i64 {
    days_from_civil(y, m, d) - days_from_civil(2000, 1, 1)
}

fn parse_date(s: &str) -> Option<(i64, i64, i64)> {
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() != 3 { return None; }
    Some((parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?))
}

fn parse_time(s: &str) -> Option<(i64, i64, f64)> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() < 2 { return None; }
    let h: i64 = parts[0].parse().ok()?;
    let m: i64 = parts[1].parse().ok()?;
    let sec: f64 = if parts.len() > 2 { parts[2].parse().ok()? } else { 0.0 };
    Some((h, m, sec))
}

fn number_value(raw: &str) -> Value {
    let s = raw.trim();
    // hex byte / byte vector
    if let Some(hx) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        let mut bytes = Vec::new();
        let cs: Vec<char> = hx.chars().collect();
        let mut i = 0;
        while i < cs.len() {
            let hi = cs[i].to_digit(16).unwrap_or(0);
            let lo = if i + 1 < cs.len() { cs[i + 1].to_digit(16) } else { None };
            let v = (hi << 4) | lo.unwrap_or(0);
            bytes.push(v as u8);
            i += 2;
        }
        return if bytes.len() == 1 { Value::Byte(bytes[0]) } else { Value::VecG(bytes) };
    }

    // timestamp: yyyy.mm.ddThh:mm:ss.nnnnnnnnn
    if let Some(tpos) = s.find('T') {
        let (ds, ts) = s.split_at(tpos);
        let ts = &ts[1..];
        if let (Some((y, mo, d)), Some((h, mi, sec))) = (parse_date(ds), parse_time(ts)) {
            let secs = date_days(y, mo, d) * 86400 + h * 3600 + mi * 60;
            let nanos = (secs as i128) * 1_000_000_000 + (sec * 1_000_000_000.0) as i128;
            return Value::Timestamp(nanos);
        }
    }

    // time: hh:mm:ss[.frac]
    if s.contains(':') {
        if let Some((h, m, sec)) = parse_time(s) {
            return Value::Time(((h * 3600 + m * 60) as f64 * 1000.0 + sec * 1000.0) as i64);
        }
    }

    // date: yyyy.mm.dd
    if s.matches('.').count() == 2 {
        let body = s.trim_start_matches('-');
        if let Some((y, m, d)) = parse_date(body) {
            let days = date_days(y, m, d);
            let d = if s.starts_with('-') { -days } else { days };
            return Value::Date(d as i32);
        }
    }

    match s {
        "0N" | "+0N" => return Value::Null(Type::Long),
        "-0N" => return Value::Null(Type::Long),
        "0n" | "+0n" | "-0n" => return Value::Null(Type::Float),
        "0W" | "+0W" => return Value::Long(i64::MAX),
        "-0W" => return Value::Long(i64::MIN),
        "0w" | "+0w" => return Value::Float(f64::INFINITY),
        "-0w" => return Value::Float(f64::NEG_INFINITY),
        _ => {}
    }

    if let Some(body) = s.strip_suffix('b') {
        if !body.is_empty() && body.chars().all(|c| c == '0' || c == '1') {
            if body.len() == 1 {
                return Value::Bool(body == "1");
            }
            return Value::VecB(body.chars().map(|c| c == '1').collect());
        }
    }

    let strip = |c: char| -> Option<&str> { s.strip_suffix(c) };
    if let Some(b) = strip('h') { return Value::Short(b.parse().unwrap_or(0)); }
    if let Some(b) = strip('i') { return Value::Int(b.parse().unwrap_or(0)); }
    if let Some(b) = strip('j') { return Value::Long(b.parse().unwrap_or(0)); }
    if let Some(b) = strip('e') { return Value::Real(b.parse().unwrap_or(0.0)); }
    if let Some(b) = strip('f') { return Value::Float(b.parse().unwrap_or(0.0)); }
    if let Some(b) = strip('n') { return Value::Real(b.parse().unwrap_or(f32::NAN)); }
    if let Some(b) = strip('N') { return Value::Long(b.parse().unwrap_or(0)); }

    if s.contains('.') {
        Value::Float(s.parse().unwrap_or(0.0))
    } else {
        Value::Long(s.parse().unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn associativity() {
        let e = parse_one("2+3*4").unwrap();
        match e {
            Expr::Call(op, args) => {
                assert!(matches!(*op, Expr::Verb(ref v) if v == "+"));
                assert!(matches!(args[1], Expr::Call(_, _)));
            }
            _ => panic!("expected call"),
        }
    }

    #[test]
    fn vector_and_list() {
        assert!(matches!(parse_one("1 2 3").unwrap(), Expr::Vector(_)));
        assert!(matches!(parse_one("(1 2;3 4)").unwrap(), Expr::List(_)));
    }
}

