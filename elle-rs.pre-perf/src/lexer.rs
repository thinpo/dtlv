//! Lexical scanner for the q-dialect source used by `elle`.
//!
//! The scanner never fails: unexpected characters become `Token::Unknown` and
//! the parser turns those into a `syntax` error.  Keeping the token payloads
//! simple strings (rather than `Value`, which is not `PartialEq`) lets `Token`
//! derive `PartialEq` while still carrying everything the parser needs.

use crate::value::Adverb;

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    /// A raw numeric literal (digits, suffixes, dates, times, timestamps).
    Number(String),
    /// A double-quoted string, already escape-decoded.
    Str(Vec<char>),
    /// A backtick symbol (empty string for a bare backtick).
    Symbol(String),
    /// An identifier / namespace-qualified name (including leading dots).
    Ident(String),
    /// A primitive verb, possibly with the monadic `:` suffix (`+:`).
    Verb(String),
    /// A standalone adverb (`'`, `/`, `\\`, `':`, `\\:`, `/:`).
    Adverb(Adverb),
    LParen,
    RParen,
    LBrack,
    RBrack,
    LBrace,
    RBrace,
    Semicolon,
    Colon,
    DoubleColon,
    Newline,
    /// A `\` system command; the payload is the text after the introducer.
    System(String),
    Unknown(char),
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.'
}

fn is_digit(c: char) -> bool {
    c.is_ascii_digit()
}

fn is_hex(c: char) -> bool {
    c.is_ascii_hexdigit()
}

/// Characters that can appear inside a numeric literal.  The parser decides
/// what they mean (suffix, date separator, time separator, ...).
fn is_number_char(c: char) -> bool {
    c.is_ascii_digit()
        || matches!(c, '.' | ':' | 'T' | 't' | 'e' | 'E' | 'b' | 'h' | 'i' | 'j'
            | 'f' | 'n' | 'N' | 'w' | 'W')
}

/// Tokenize a source fragment.  This function is total.
pub fn tokenize(src: &str) -> Vec<Token> {
    let cs: Vec<char> = src.chars().collect();
    let n = cs.len();
    let mut out = Vec::new();
    let mut i = 0usize;
    // `/` and `\` start comments / system commands only when they begin a
    // token (start of line, after whitespace or a delimiter).
    let mut token_start = true;

    while i < n {
        let c = cs[i];
        match c {
            ' ' | '\t' | '\r' => {
                i += 1;
                token_start = true;
            }
            '\n' => {
                out.push(Token::Newline);
                i += 1;
                token_start = true;
            }
            ';' => {
                out.push(Token::Semicolon);
                i += 1;
                token_start = true;
            }
            '(' => { out.push(Token::LParen); i += 1; token_start = true; }
            '[' => { out.push(Token::LBrack); i += 1; token_start = true; }
            '{' => { out.push(Token::LBrace); i += 1; token_start = true; }
            ')' => { out.push(Token::RParen); i += 1; token_start = false; }
            ']' => { out.push(Token::RBrack); i += 1; token_start = false; }
            '}' => { out.push(Token::RBrace); i += 1; token_start = false; }

            // line comment
            '/' if token_start => {
                while i < n && cs[i] != '\n' { i += 1; }
                token_start = true;
            }

            // system command (\d .q, \l q.q, \w, and the `\\` introducer)
            '\\' if token_start => {
                i += 1;
                if i < n && cs[i] == '\\' { i += 1; }
                let start = i;
                while i < n && cs[i] != '\n' { i += 1; }
                let cmd: String = cs[start..i].iter().collect();
                out.push(Token::System(cmd.trim().to_string()));
                token_start = true;
            }

            '"' => {
                i += 1;
                let mut chars = Vec::new();
                while i < n {
                    let d = cs[i];
                    if d == '"' { i += 1; break; }
                    if d == '\\' && i + 1 < n {
                        let e = cs[i + 1];
                        let r = match e {
                            'n' => '\n', 't' => '\t', 'r' => '\r',
                            '"' => '"', '\\' => '\\', other => other,
                        };
                        chars.push(r);
                        i += 2;
                    } else {
                        chars.push(d);
                        i += 1;
                    }
                }
                out.push(Token::Str(chars));
                token_start = false;
            }

            '`' => {
                i += 1;
                let start = i;
                while i < n && is_ident_char(cs[i]) { i += 1; }
                let s: String = cs[start..i].iter().collect();
                out.push(Token::Symbol(s));
                token_start = false;
            }

            ':' => {
                i += 1;
                if i < n && cs[i] == ':' {
                    i += 1;
                    out.push(Token::DoubleColon);
                } else {
                    out.push(Token::Colon);
                }
                token_start = false;
            }

            // number (including a leading sign stuck to the digits)
            d if is_digit(d)
                || ((d == '-' || d == '+') && token_start && i + 1 < n
                    && (is_digit(cs[i + 1]) || (cs[i + 1] == '.' && i + 2 < n && is_digit(cs[i + 2])))) =>
            {
                let start = i;
                if cs[i] == '-' || cs[i] == '+' { i += 1; }
                // hex byte / byte-vector literal
                if cs[i] == '0' && i + 1 < n && (cs[i + 1] == 'x' || cs[i + 1] == 'X') {
                    i += 2;
                    let hs = i;
                    while i < n && is_hex(cs[i]) { i += 1; }
                    if i > hs {
                        let s: String = cs[hs..i].iter().collect();
                        out.push(Token::Number(format!("0x{}", s)));
                    } else {
                        let s: String = cs[start..i].iter().collect();
                        out.push(Token::Number(s));
                    }
                } else {
                    while i < n && is_number_char(cs[i]) { i += 1; }
                    // Negative primitive verbs like -5!, -6!, -70!, -71!, -76!
                    if i < n && cs[i] == '!' {
                        i += 1;
                        let s: String = cs[start..i].iter().collect();
                        out.push(Token::Verb(s));
                    } else {
                        let s: String = cs[start..i].iter().collect();
                        out.push(Token::Number(s));
                    }
                }
                token_start = false;
            }

            // leading-dot numbers such as `.5`
            '.' if i + 1 < n && is_digit(cs[i + 1]) => {
                let start = i;
                i += 1;
                while i < n && is_number_char(cs[i]) { i += 1; }
                let s: String = cs[start..i].iter().collect();
                out.push(Token::Number(s));
                token_start = false;
            }

            // identifiers (including dotted namespaces such as `.q.signum`)
            '.' if i + 1 < n && (cs[i + 1].is_alphabetic() || cs[i + 1] == '_') => {
                let start = i;
                i += 1;
                while i < n && is_ident_char(cs[i]) { i += 1; }
                let s: String = cs[start..i].iter().collect();
                out.push(Token::Ident(s));
                token_start = false;
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = i;
                i += 1;
                while i < n && is_ident_char(cs[i]) { i += 1; }
                let s: String = cs[start..i].iter().collect();
                out.push(Token::Ident(s));
                token_start = false;
            }

            // primitive verbs and their adverb suffixes
            v if is_verb_char(v) => {
                i += 1;
                let mut name = v.to_string();
                let mut pushed = false;
                let mut monadic = false;
                // A directly attached `:` makes a monadic-only derived verb,
                // but `':` / `:'` are each-prior and take precedence.
                loop {
                    if i + 1 < n
                        && ((cs[i] == '\'' && cs[i + 1] == ':')
                            || (cs[i] == ':' && cs[i + 1] == '\''))
                    {
                        out.push(Token::Verb(name.clone()));
                        out.push(Token::Adverb(Adverb::Prior));
                        i += 2;
                        pushed = true;
                        break;
                    }
                    if i + 1 < n && cs[i] == '\\' && cs[i + 1] == ':' {
                        out.push(Token::Verb(name.clone()));
                        out.push(Token::Adverb(Adverb::EachLeft));
                        i += 2;
                        pushed = true;
                        break;
                    }
                    if i + 1 < n && cs[i] == '/' && cs[i + 1] == ':' {
                        out.push(Token::Verb(name.clone()));
                        out.push(Token::Adverb(Adverb::EachRight));
                        i += 2;
                        pushed = true;
                        break;
                    }
                    if !monadic && cs.get(i) == Some(&':') && cs.get(i + 1) != Some(&':') {
                        name.push(':');
                        i += 1;
                        monadic = true; // no further adverbs after monadic derivation
                        continue;
                    }
                    if cs.get(i) == Some(&'\'') {
                        out.push(Token::Verb(name.clone()));
                        out.push(Token::Adverb(Adverb::Each));
                        i += 1;
                        pushed = true;
                        break;
                    }
                    if cs.get(i) == Some(&'/') {
                        out.push(Token::Verb(name.clone()));
                        out.push(Token::Adverb(Adverb::Over));
                        i += 1;
                        pushed = true;
                        break;
                    }
                    if cs.get(i) == Some(&'\\') {
                        out.push(Token::Verb(name.clone()));
                        out.push(Token::Adverb(Adverb::Scan));
                        i += 1;
                        pushed = true;
                        break;
                    }
                    break;
                }
                if !pushed { out.push(Token::Verb(name)); }
                token_start = false;
            }

            // standalone adverbs (when not attached to a verb)
            '\'' => {
                if i + 1 < n && cs[i + 1] == ':' {
                    out.push(Token::Adverb(Adverb::Prior));
                    i += 2;
                } else {
                    out.push(Token::Adverb(Adverb::Each));
                    i += 1;
                }
                token_start = false;
            }
            '/' => { out.push(Token::Adverb(Adverb::Over)); i += 1; token_start = false; }
            '\\' => {
                if i + 1 < n && cs[i + 1] == ':' {
                    out.push(Token::Adverb(Adverb::EachLeft));
                    i += 2;
                } else {
                    out.push(Token::Adverb(Adverb::Scan));
                    i += 1;
                }
                token_start = false;
            }

            other => {
                out.push(Token::Unknown(other));
                i += 1;
                token_start = false;
            }
        }
    }
    out
}

fn is_verb_char(c: char) -> bool {
    matches!(c, '+' | '-' | '*' | '%' | '&' | '|' | '^' | '<' | '>' | '='
        | '~' | '@' | '?' | '#' | '$' | '!' | ',' | '_' | '.')
}

/// `a` and `b` are the two-character verbs used by the dialect.
pub fn is_two_char_verb(op: &str) -> bool {
    matches!(op, "<=" | ">=" | "<>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke() {
        let t = tokenize("1+2\nf'[1 2]");
        assert_eq!(t[0], Token::Number("1".into()));
        assert_eq!(t[1], Token::Verb("+".into()));
        assert_eq!(t[2], Token::Number("2".into()));
        assert_eq!(t[3], Token::Newline);
    }
}
