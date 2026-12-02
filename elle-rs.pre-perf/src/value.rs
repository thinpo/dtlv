//! Tagged object model (FR-OBJ-01..03, §4 of the design spec).
//!
//! The native runtime encodes `payload | (qtype << 58)`.  We keep the same
//! 58-bit payload mask and 6-bit type tag as constants so identity checks and
//! type-code arithmetic match the documented ABI, but represent values safely
//! in Rust instead of hand-rolled tagged pointers.

use crate::error::{QError, Result};
use std::fmt;

pub const PAYLOAD_MASK: u64 = 0x03ff_ffff_ffff_ffff; // 58 bits
pub const TYPE_SHIFT: u32 = 58;
/// Fr-OBJ-02: types whose objects carry a refcount (mask 0x19284).
pub const REFCOUNT_MASK: u32 = 0x1_9284;

/// Encode a tagged word exactly as the native `_k*` constructors do.
pub fn tag(qtype: i32, payload: u64) -> u64 {
    ((qtype as u64 & 0x3f) << TYPE_SHIFT) | (payload & PAYLOAD_MASK)
}
pub fn untag(word: u64) -> (i32, u64) {
    ((word >> TYPE_SHIFT) as i32, word & PAYLOAD_MASK)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Type {
    Bool, Byte, Short, Int, Long, Real, Float, Char, Sym,
    Date, Time, Timestamp,
    List, Dict, Table, KeyedTable, Function, Verb, Null,
}

impl Type {
    /// q type code used by `@x` and the native header (`-0x1c`).
    pub fn code(self) -> i32 {
        match self {
            Type::Bool => 1,
            Type::Byte => 4,
            Type::Short => 5,
            Type::Int => 6,
            Type::Long => 7,
            Type::Real => 8,
            Type::Float => 9,
            Type::Char => 10,
            Type::Sym => 11,
            Type::Date => 14,
            Type::Time => 19,
            Type::Timestamp => 15,
            Type::List => 0,
            Type::Dict => 99,
            Type::Table => 98,
            Type::KeyedTable => 98,
            Type::Function => 100,
            Type::Verb => 102,
            Type::Null => 0,
        }
    }

    pub fn from_code(c: i32) -> Type {
        match c {
            1 => Type::Bool, 4 => Type::Byte, 5 => Type::Short, 6 => Type::Int,
            7 => Type::Long, 8 => Type::Real, 9 => Type::Float, 10 => Type::Char,
            11 => Type::Sym, 14 => Type::Date, 15 => Type::Timestamp, 19 => Type::Time,
            98 => Type::Table, 99 => Type::Dict, 100 => Type::Function, 102 => Type::Verb,
            _ => Type::List,
        }
    }

    /// Size of one element in bytes (`size_table_1001dc99c`, FR-MEM-02).
    pub fn size(self) -> usize {
        match self {
            Type::Bool | Type::Byte | Type::Char => 1,
            Type::Short => 2,
            Type::Int | Type::Real | Type::Date => 4,
            Type::Long | Type::Float | Type::Time | Type::Timestamp => 8,
            _ => 8,
        }
    }

    pub fn letter(self) -> char {
        match self {
            Type::Bool => 'b', Type::Byte => 'x', Type::Short => 'h', Type::Int => 'i',
            Type::Long => 'j', Type::Real => 'e', Type::Float => 'f', Type::Char => 'c',
            Type::Sym => 's', Type::Date => 'd', Type::Time => 't',
            Type::Timestamp => 'p', Type::List => 'h', Type::Dict => '?',
            Type::Table => '+', Type::KeyedTable => '#', Type::Function => 'm',
            Type::Verb => 'm', Type::Null => ' ',
        }
    }
}

/// Higher-order function forms used by the evaluator.
#[derive(Clone, Debug, PartialEq)]
pub enum FuncKind {
    /// A builtin registered in the evaluator's native registry.
    Native(NativeFn),
    /// `{[a;b] body}` with lexical parameters.
    Lambda { params: Vec<String>, body: Box<crate::ast::Expr> },
    /// `f[10;]` fixes leading arguments.
    Projected { base: Box<Value>, args: Vec<Option<Value>> },
    /// each / over / scan / prior / each-left / each-right.
    Adverb { base: Box<Value>, kind: Adverb, right: Option<Box<Value>> },
    /// Composition `f@g` (forward composition).
    Compose { first: Box<Value>, second: Box<Value> },
}

pub type NativeFn = fn(&mut dyn EngineApi, &[Value]) -> Result<Value>;

/// The minimal surface qlib builtins need from the evaluator (kept in this
/// module so `value`, `eval` and `qlib` can all name it without a cycle).
pub trait EngineApi {
    fn eval_expr(&mut self, expr: &crate::ast::Expr) -> Result<Value>;
    fn apply(&mut self, f: &Value, args: &[Value]) -> Result<Value>;
    fn lookup(&self, name: &str) -> Option<Value>;
    fn assign(&mut self, name: &str, value: Value, global: bool);
    fn call_named(&mut self, name: &str, args: &[Value]) -> Result<Value>;
}

/// q vector attributes (FR-OBJ-03 flag byte; `-2!x`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attribute {
    Sorted,
    Unique,
    Parted,
    Grouped,
}

impl Attribute {
    pub fn prefix(self) -> &'static str {
        match self {
            Attribute::Sorted => "`s#",
            Attribute::Unique => "`u#",
            Attribute::Parted => "`p#",
            Attribute::Grouped => "`g#",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adverb {
    Each,       // '
    Over,       // /
    Scan,       // \
    Prior,      // ':
    EachLeft,   // \:
    EachRight,  // /:
}

#[derive(Clone, Debug)]
pub struct Function {
    pub name: String,
    pub kind: FuncKind,
}

impl Function {
    pub fn native(name: impl Into<String>, f: NativeFn) -> Self {
        Function { name: name.into(), kind: FuncKind::Native(f) }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    // ---- atoms -------------------------------------------------------
    Bool(bool),
    Byte(u8),
    Short(i16),
    Int(i32),
    Long(i64),
    Real(f32),
    Float(f64),
    Char(char),
    Sym(String),
    Date(i32),
    Time(i64),
    Timestamp(i128),
    /// Typed null literal (`0N`, `0n`, `` ` `` ...).
    Null(Type),
    // ---- homogeneous vectors -----------------------------------------
    VecB(Vec<bool>),
    VecG(Vec<u8>),
    VecH(Vec<i16>),
    VecI(Vec<i32>),
    VecJ(Vec<i64>),
    VecE(Vec<f32>),
    VecF(Vec<f64>),
    VecC(Vec<char>),
    VecS(Vec<String>),
    VecD(Vec<i32>),
    VecT(Vec<i64>),
    VecP(Vec<i128>),
    // ---- aggregates ---------------------------------------------------
    /// General list; `()` is the empty generic list (type 0h).
    List(Vec<Value>),
    /// A `-5!` parse tree: printed operator-first, one argument per line.
    Tree(Vec<Value>),
    /// A vector carrying a q attribute (`s#`, `u#`, `p#`, `g#`).
    Attr(Attribute, Box<Value>),
    /// Dictionary: key list -> value list (type 99h).
    Dict(Box<Value>, Box<Value>),
    /// Table: dictionary of columns (type 98h).  Kept as a dict so column
    /// lookup and `flip` follow the generic dictionary rules.
    Table(Box<Value>),
    /// Keyed table: keys table -> value table.
    KeyedTable(Box<Value>, Box<Value>),
    Function(Function),
    /// A primitive verb used as a first-class value (`+`, `#`, `@`, ...).
    Verb(String),
    /// Missing result / empty generic list.
    Nil,
}

impl Value {
    // ---- identity / type ----------------------------------------------
    pub fn ty(&self) -> Type {
        match self {
            Value::Bool(_) => Type::Bool, Value::Byte(_) => Type::Byte,
            Value::Short(_) => Type::Short, Value::Int(_) => Type::Int,
            Value::Long(_) => Type::Long, Value::Real(_) => Type::Real,
            Value::Float(_) => Type::Float, Value::Char(_) => Type::Char,
            Value::Sym(_) => Type::Sym, Value::Date(_) => Type::Date,
            Value::Time(_) => Type::Time, Value::Timestamp(_) => Type::Timestamp,
            Value::Null(t) => *t,
            Value::VecB(_) => Type::Bool, Value::VecG(_) => Type::Byte,
            Value::VecH(_) => Type::Short, Value::VecI(_) => Type::Int,
            Value::VecJ(_) => Type::Long, Value::VecE(_) => Type::Real,
            Value::VecF(_) => Type::Float, Value::VecC(_) => Type::Char,
            Value::VecS(_) => Type::Sym, Value::VecD(_) => Type::Date,
            Value::VecT(_) => Type::Time, Value::VecP(_) => Type::Timestamp,
            Value::Attr(_, inner) => inner.ty(),
            Value::List(_) | Value::Tree(_) | Value::Nil => Type::List,
            Value::Dict(_, _) => Type::Dict,
            Value::Table(_) | Value::KeyedTable(_, _) => Type::Table,
            Value::Function(_) => Type::Function,
            Value::Verb(_) => Type::Verb,
        }
    }

    pub fn code(&self) -> i32 { self.ty().code() }

    pub fn is_atom(&self) -> bool {
        !matches!(self, Value::VecB(_) | Value::VecG(_) | Value::VecH(_) | Value::VecI(_)
            | Value::VecJ(_) | Value::VecE(_) | Value::VecF(_) | Value::VecC(_)
            | Value::VecS(_) | Value::VecD(_) | Value::VecT(_) | Value::VecP(_)
            | Value::Attr(_, _) | Value::List(_) | Value::Tree(_) | Value::Nil | Value::Dict(_, _) | Value::Table(_)
            | Value::KeyedTable(_, _) | Value::Function(_) | Value::Verb(_))
    }

    pub fn is_null(&self) -> bool {
        match self {
            Value::Null(_) => true,
            Value::Bool(_) | Value::Byte(_) | Value::Short(_) | Value::Int(_)
            | Value::Long(_) | Value::Real(_) | Value::Float(_) | Value::Char(_)
            | Value::Sym(_) | Value::Date(_) | Value::Time(_) | Value::Timestamp(_) => false,
            _ => false,
        }
    }

    pub fn count(&self) -> usize {
        match self {
            Value::VecB(v) => v.len(), Value::VecG(v) => v.len(), Value::VecH(v) => v.len(),
            Value::VecI(v) => v.len(), Value::VecJ(v) => v.len(), Value::VecE(v) => v.len(),
            Value::VecF(v) => v.len(), Value::VecC(v) => v.len(), Value::VecS(v) => v.len(),
            Value::VecD(v) => v.len(), Value::VecT(v) => v.len(), Value::VecP(v) => v.len(),
            Value::Attr(_, inner) => inner.count(),
            Value::List(v) => v.len(), Value::Tree(v) => v.len(), Value::Nil => 0,
            Value::Dict(k, _) => k.count(),
            Value::Table(d) => match &**d {
                Value::Dict(_, vals) => vals.elements().first().map(|v| v.count()).unwrap_or(0),
                other => other.count(),
            },
            Value::KeyedTable(k, _) => k.count(),
            Value::Null(_) => 0,
            _ => 1,
        }
    }

    /// Convert a value into a flat list of its elements (atoms yield one).
    pub fn elements(&self) -> Vec<Value> {
        match self {
            Value::VecB(v) => v.iter().map(|&x| Value::Bool(x)).collect(),
            Value::VecG(v) => v.iter().map(|&x| Value::Byte(x)).collect(),
            Value::VecH(v) => v.iter().map(|&x| Value::Short(x)).collect(),
            Value::VecI(v) => v.iter().map(|&x| Value::Int(x)).collect(),
            Value::VecJ(v) => v.iter().map(|&x| Value::Long(x)).collect(),
            Value::VecE(v) => v.iter().map(|&x| Value::Real(x)).collect(),
            Value::VecF(v) => v.iter().map(|&x| Value::Float(x)).collect(),
            Value::VecC(v) => v.iter().map(|&x| Value::Char(x)).collect(),
            Value::VecS(v) => v.iter().map(|s| Value::Sym(s.clone())).collect(),
            Value::VecD(v) => v.iter().map(|&x| Value::Date(x)).collect(),
            Value::VecT(v) => v.iter().map(|&x| Value::Time(x)).collect(),
            Value::VecP(v) => v.iter().map(|&x| Value::Timestamp(x)).collect(),
            Value::Attr(_, inner) => inner.elements(),
            Value::List(v) => v.clone(),
            Value::Tree(v) => v.clone(),
            Value::Nil => vec![],
            other => vec![other.clone()],
        }
    }

    /// Build a list of values, preserving a uniform vector type when possible.
    pub fn from_elements(elems: Vec<Value>) -> Value {
        if elems.len() == 1 {
            if let Value::Attr(_, inner) = &elems[0] { return (**inner).clone(); }
        }
        if elems.is_empty() { return Value::Nil; }
        // A typed vector cannot represent nulls in this model; keep a general
        // list so fill operations can observe them (e.g. `1 0N 0N 4`).
        if elems.iter().any(|v| v.is_null()) { return Value::List(elems); }
        let t = elems[0].ty();
        if elems.iter().all(|v| v.is_atom() && v.ty() == t) && t != Type::List && t != Type::Dict {
            match t {
                Type::Bool => Value::VecB(elems.into_iter().map(|v| v.as_bool()).collect()),
                Type::Byte => Value::VecG(elems.into_iter().map(|v| v.as_i64() as u8).collect()),
                Type::Short => Value::VecH(elems.into_iter().map(|v| v.as_i64() as i16).collect()),
                Type::Int => Value::VecI(elems.into_iter().map(|v| v.as_i64() as i32).collect()),
                Type::Long => Value::VecJ(elems.into_iter().map(|v| v.as_i64()).collect()),
                Type::Real => Value::VecE(elems.into_iter().map(|v| v.as_f64() as f32).collect()),
                Type::Float => Value::VecF(elems.into_iter().map(|v| v.as_f64()).collect()),
                Type::Char => Value::VecC(elems.into_iter().map(|v| v.as_char()).collect()),
                Type::Sym => Value::VecS(elems.into_iter().map(|v| v.as_str().to_string()).collect()),
                Type::Date => Value::VecD(elems.into_iter().map(|v| v.as_i64() as i32).collect()),
                Type::Time => Value::VecT(elems.into_iter().map(|v| v.as_i64()).collect()),
                Type::Timestamp => Value::VecP(elems.into_iter().map(|v| v.as_i128()).collect()),
                _ => Value::List(elems),
            }
        } else {
            Value::List(elems)
        }
    }

    // ---- coercion ------------------------------------------------------
    pub fn as_bool(&self) -> bool {
        match self { Value::Bool(b) => *b, Value::Byte(b) => *b != 0,
            Value::Short(s) => *s != 0, Value::Int(i) => *i != 0, Value::Long(l) => *l != 0,
            Value::Real(r) => *r != 0.0, Value::Float(f) => *f != 0.0, _ => false }
    }
    pub fn as_i64(&self) -> i64 {
        match self {
            Value::Bool(b) => *b as i64, Value::Byte(b) => *b as i64,
            Value::Short(s) => *s as i64, Value::Int(i) => *i as i64, Value::Long(l) => *l,
            Value::Real(r) => *r as i64, Value::Float(f) => *f as i64,
            Value::Date(d) => *d as i64, Value::Time(t) => *t,
            Value::Char(c) => *c as i64, _ => 0,
        }
    }
    pub fn as_i128(&self) -> i128 {
        match self { Value::Timestamp(t) => *t, other => other.as_i64() as i128 }
    }
    pub fn as_f64(&self) -> f64 {
        match self {
            Value::Real(r) => *r as f64, Value::Float(f) => *f,
            Value::Bool(b) => *b as u8 as f64, Value::Byte(b) => *b as f64,
            Value::Short(s) => *s as f64, Value::Int(i) => *i as f64,
            Value::Long(l) => *l as f64, Value::Date(d) => *d as f64,
            Value::Time(t) => *t as f64, Value::Char(c) => *c as u32 as f64,
            _ => f64::NAN,
        }
    }
    pub fn as_char(&self) -> char {
        match self { Value::Char(c) => *c, Value::Byte(b) => *b as char,
            _ => '\0' }
    }
    pub fn as_str(&self) -> &str {
        match self { Value::Sym(s) => s.as_str(), _ => "" }
    }
    pub fn as_string(&self) -> String {
        match self {
            Value::Sym(s) => s.clone(),
            Value::VecC(v) => v.iter().collect(),
            Value::Char(c) => c.to_string(),
            other => crate::format::show(other),
        }
    }

    pub fn is_numeric(t: Type) -> bool {
        matches!(t, Type::Bool | Type::Byte | Type::Short | Type::Int | Type::Long
            | Type::Real | Type::Float | Type::Date | Type::Time | Type::Timestamp)
    }

    /// Arithmetic promotion: real/float dominate long, which dominates int...
    pub fn promote(a: Type, b: Type) -> Type {
        use Type::*;
        if a == Float || b == Float { return Float; }
        if a == Real || b == Real { return Real; }
        if a == Timestamp || b == Timestamp { return Timestamp; }
        if a == Time || b == Time { return Time; }
        if a == Long || b == Long { return Long; }
        if a == Date || b == Date { return Date; }
        if a == Int || b == Int { return Int; }
        if a == Short || b == Short { return Short; }
        Byte
    }

    pub fn cast_to(&self, t: Type) -> Value {
        match t {
            Type::Bool => Value::Bool(self.as_bool()),
            Type::Byte => Value::Byte(self.as_i64() as u8),
            Type::Short => Value::Short(self.as_i64() as i16),
            Type::Int => Value::Int(self.as_i64() as i32),
            Type::Long => Value::Long(self.as_i64()),
            Type::Real => Value::Real(self.as_f64() as f32),
            Type::Float => Value::Float(self.as_f64()),
            Type::Char => Value::Char(self.as_char()),
            Type::Sym => Value::Sym(self.as_string()),
            _ => self.clone(),
        }
    }

    pub fn null(t: Type) -> Value {
        match t {
            Type::Bool => Value::Null(Type::Bool), Type::Byte => Value::Null(Type::Byte),
            Type::Short => Value::Null(Type::Short), Type::Int => Value::Null(Type::Int),
            Type::Long => Value::Null(Type::Long), Type::Real => Value::Null(Type::Real),
            Type::Float => Value::Null(Type::Float), Type::Char => Value::Char(' '),
            Type::Sym => Value::Sym(String::new()),
            other => Value::Null(other),
        }
    }

    pub fn neg(&self) -> Result<Value> {
        Ok(match self {
            Value::Bool(v) => Value::Bool(!v),
            Value::Byte(v) => Value::Byte(!v),
            Value::Short(v) => Value::Short(-v),
            Value::Int(v) => Value::Int(-v),
            Value::Long(v) => Value::Long(-v),
            Value::Real(v) => Value::Real(-v),
            Value::Float(v) => Value::Float(-v),
            Value::VecB(v) => Value::VecB(v.iter().map(|x| !x).collect()),
            Value::VecG(v) => Value::VecG(v.iter().map(|x| !x).collect()),
            Value::VecH(v) => Value::VecH(v.iter().map(|x| -x).collect()),
            Value::VecI(v) => Value::VecI(v.iter().map(|x| -x).collect()),
            Value::VecJ(v) => Value::VecJ(v.iter().map(|x| -x).collect()),
            Value::VecE(v) => Value::VecE(v.iter().map(|x| -x).collect()),
            Value::VecF(v) => Value::VecF(v.iter().map(|x| -x).collect()),
            Value::Null(t) => Value::Null(*t),
            _ => return Err(QError::new("type")),
        })
    }
}

impl PartialEq for Function {
    fn eq(&self, other: &Self) -> bool { self.name == other.name }
}

impl From<i64> for Value { fn from(v: i64) -> Self { Value::Long(v) } }
impl From<i32> for Value { fn from(v: i32) -> Self { Value::Int(v) } }
impl From<i16> for Value { fn from(v: i16) -> Self { Value::Short(v) } }
impl From<u8> for Value { fn from(v: u8) -> Self { Value::Byte(v) } }
impl From<i128> for Value { fn from(v: i128) -> Self { Value::Timestamp(v) } }
impl From<f64> for Value { fn from(v: f64) -> Self { Value::Float(v) } }
impl From<f32> for Value { fn from(v: f32) -> Self { Value::Real(v) } }
impl From<bool> for Value { fn from(v: bool) -> Self { Value::Bool(v) } }
impl From<char> for Value { fn from(v: char) -> Self { Value::Char(v) } }
impl From<String> for Value { fn from(v: String) -> Self { Value::Sym(v) } }
impl From<&str> for Value { fn from(v: &str) -> Self { Value::Sym(v.to_string()) } }

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", crate::format::show(self))
    }
}
