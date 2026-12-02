//! Parse-tree representation produced by the `-5!` front end and consumed by `-6!`.

use crate::value::{FuncKind, Value};

#[derive(Clone, Debug, PartialEq)]
pub enum SqlKind { Select, Update, Delete, Exec }

#[derive(Clone, Debug, PartialEq)]
pub struct SqlColumn {
    /// Aggregate/expression, e.g. `sum `px` or a plain column name.
    pub expr: Expr,
    /// Alias assigned by `col:expr`.
    pub alias: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sql {
    pub kind: SqlKind,
    pub columns: Vec<SqlColumn>,
    pub by: Vec<SqlColumn>,
    pub table: Box<Expr>,
    pub where_: Option<Box<Expr>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    /// Literal atom, vector, string, or symbol literal.
    Lit(Value),
    /// Variable reference (`x`) or global name (`getenv`).
    Var(String),
    /// General list `(a;b;c)`.
    List(Vec<Expr>),
    /// Simple vector `1 2 3` (homogeneous sequence of literals).
    Vector(Vec<Expr>),
    /// `f[arg1;arg2]`; also used for indexing `x[1 2]`.
    Call(Box<Expr>, Vec<Expr>),
    /// `{[a;b] body}` or `{body}` (implicit parameter `x`).
    Lambda { params: Vec<String>, body: Box<Expr> },
    /// `x:expr` (local) / `x::expr` (global).
    Assign { name: String, value: Box<Expr>, global: bool },
    /// `$[c1;t1;c2;t2;else]` or `$[c;t;f]`.
    Cond { branches: Vec<(Expr, Expr)>, otherwise: Box<Expr> },
    /// `if[c;stmts...]`, `do[n;stmts...]`, `while[c;stmts...]`.
    Control { kind: ControlKind, args: Vec<Expr> },
    /// `;`-separated sequence; value of the last expression is returned.
    Sequence(Vec<Expr>),
    /// Table constructor `([] col:expr; col2:expr)`.
    Table(Vec<(String, Expr)>),
    /// `@[x;y;f]`, `.[x;y;f]`: trap / amend.
    Trap { deep: bool, args: Vec<Expr> },
    /// `select/by/from` and friends.
    Sql(Sql),
    /// A primitive verb token used as a first-class value (`+/`, `-':`, ...).
    Verb(String),
    /// `a\b`, `a/b`, `a':b`, `a\:b`, `a/:b`, `f each x` (converted by parser).
    Adverb { op: Box<Expr>, kind: crate::value::Adverb, right: Option<Box<Expr>> },
    /// Projection placeholder supplied by `f[10;]`.
    Placeholder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKind { If, Do, While }

impl Expr {
    /// Convert to the q parse-tree shape used by `-5!` / `.q.parse`.
    pub fn to_tree(&self) -> Value {
        match self {
            Expr::Lit(v) => v.clone(),
            Expr::Var(s) => Value::Sym(s.clone()),
            Expr::Verb(s) => Value::Sym(s.clone()),
            Expr::List(xs) => Value::List(xs.iter().map(Expr::to_tree).collect()),
            Expr::Vector(xs) => Value::from_elements(xs.iter().map(Expr::to_tree).collect()),
            Expr::Call(f, args) => {
                let mut v = vec![f.to_tree()];
                v.extend(args.iter().map(Expr::to_tree));
                Value::List(v)
            }
            Expr::Adverb { op, kind, right } => {
                let mut s = op.to_tree().as_string();
                s.push_str(match kind {
                    crate::value::Adverb::Each => "'",
                    crate::value::Adverb::Over => "/",
                    crate::value::Adverb::Scan => "\\",
                    crate::value::Adverb::Prior => "':",
                    crate::value::Adverb::EachLeft => "\\:",
                    crate::value::Adverb::EachRight => "/:",
                });
                if let Some(r) = right { Value::List(vec![Value::Sym(s), r.to_tree()]) }
                else { Value::Sym(s) }
            }
            Expr::Lambda { params, body } => Value::List(vec![
                Value::Sym(String::new()),
                Value::VecS(params.clone()),
                body.to_tree(),
            ]),
            Expr::Assign { name, value, global } => Value::List(vec![
                Value::Sym(if *global { "::".into() } else { ":".into() }),
                Value::Sym(name.clone()),
                value.to_tree(),
            ]),
            Expr::Cond { branches, otherwise } => {
                let mut v = vec![Value::Sym("$".into())];
                for (c, t) in branches { v.push(c.to_tree()); v.push(t.to_tree()); }
                v.push(otherwise.to_tree());
                Value::List(v)
            }
            Expr::Sequence(xs) => Value::List(xs.iter().map(Expr::to_tree).collect()),
            Expr::Table(cols) => Value::List(vec![
                Value::Sym("+".into()),
                Value::List(cols.iter().map(|(n, e)| Value::List(vec![Value::Sym(n.clone()), e.to_tree()])).collect()),
            ]),
            Expr::Placeholder => Value::Sym(String::new()),
            other => Value::Sym(crate::format::show(&Value::Function(
                crate::value::Function {
                    name: format!("{:?}", other),
                    kind: FuncKind::Native(|_, _| Err(crate::error::QError::new("nyi"))),
                },
            ))),
        }
    }
}
