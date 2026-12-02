//! Evaluator (FR-LANG-02..06): `-6!`, builtins, adverbs, control flow, q-SQL.

use crate::ast::{ControlKind, Expr, Sql, SqlKind};
use crate::error::{QError, Result};
use crate::memory::Arena;
use crate::value::{Adverb, EngineApi, FuncKind, Function, NativeFn, Type, Value};
use std::collections::HashMap;

/// The interpreter instance: globals, lexical frames and the object arena.
pub struct Engine {
    pub globals: HashMap<String, Value>,
    pub locals: Vec<HashMap<String, Value>>,
    pub arena: Arena,
    pub quiet: bool,
    pub namespace: String,
    steps: u64,
    max_steps: u64,
}

impl Default for Engine {
    fn default() -> Self { Self::new() }
}

impl Engine {
    pub fn new() -> Self {
        let mut globals = HashMap::new();
        globals.insert("system".into(), Value::Function(Function::native("system", system_builtin())));
        Engine {
            globals,
            locals: Vec::new(),
            arena: Arena::new(),
            quiet: false,
            namespace: ".".into(),
            steps: 0,
            max_steps: 5_000_000,
        }
    }

    fn tick(&mut self) -> Result<()> {
        // No evaluation budget: data size is bounded by memory, not by a step count.
        self.steps += 1;
        Ok(())
    }

    /// Parse and evaluate a source fragment, returning its final value.
    pub fn run(&mut self, src: &str) -> Result<Value> {
        let exprs = crate::parser::parse(src)?;
        let mut last = Value::Nil;
        for e in &exprs { last = self.eval(e)?; }
        Ok(last)
    }

    /// Like `run`, but returns `None` when the final top-level expression is
    /// an assignment (the q REPL does not echo assignment results).
    pub fn run_quiet(&mut self, src: &str) -> Result<Option<Value>> {
        let exprs = crate::parser::parse(src)?;
        let mut last: Option<(Value, bool)> = None;
        for e in &exprs {
            let v = self.eval(e)?;
            last = Some((v, matches!(e, Expr::Assign { .. })));
        }
        Ok(last.and_then(|(v, assigned)| if assigned { None } else { Some(v) }))
    }

    /// Parse a source string into the `-5!` tree value (used by `.q.parse`).
    pub fn parse_tree(&mut self, src: &str) -> Result<Value> {
        let exprs = crate::parser::parse(src)?;
        if exprs.len() == 1 {
            let tree = exprs[0].to_tree();
            if let Value::List(items) = tree { Ok(Value::Tree(items)) } else { Ok(Value::Tree(vec![tree])) }
        } else {
            Ok(Value::Tree(exprs.iter().map(Expr::to_tree).collect()))
        }
    }

    /// Evaluate an already-produced parse tree value (`.q.eval`).
    pub fn eval_tree(&mut self, tree: &Value) -> Result<Value> {
        let expr = tree_to_expr(tree)?;
        self.eval(&expr)
    }

    pub fn eval(&mut self, e: &Expr) -> Result<Value> {
        self.tick()?;
        match e {
            Expr::Lit(v) => Ok(v.clone()),
            Expr::Var(name) => self.resolve(name),
            Expr::Verb(s) => Ok(Value::Verb(s.clone())),
            Expr::Placeholder => Ok(Value::Nil),
            Expr::List(xs) => {
                let mut out = Vec::with_capacity(xs.len());
                for x in xs { out.push(self.eval(x)?); }
                Ok(Value::List(out))
            }
            Expr::Vector(xs) => {
                let mut out = Vec::with_capacity(xs.len());
                for x in xs { out.push(self.eval(x)?); }
                Ok(Value::from_elements(out))
            }
            Expr::Sequence(xs) => {
                let mut last = Value::Nil;
                for x in xs { last = self.eval(x)?; }
                Ok(last)
            }
            Expr::Table(cols) => {
                let mut keys = Vec::new();
                let mut vals = Vec::new();
                for (name, expr) in cols {
                    keys.push(Value::Sym(name.clone()));
                    vals.push(self.eval(expr)?);
                }
                Ok(Value::Table(Box::new(Value::Dict(
                    Box::new(Value::from_elements(keys)),
                    Box::new(Value::from_elements(vals)),
                ))))
            }
            Expr::Call(f, args) => {
                // `-5!` / `-6!` need parser and tree-evaluator access.
                if let Expr::Var(name) = &**f {
                    if matches!(name.as_str(), ".q.parse" | "parse" | ".q.eval" | "eval") {
                        let mut vals = Vec::with_capacity(args.len());
                        for a in args { vals.push(self.eval(a)?); }
                        return self.call_named(name, &vals);
                    }
                }
                let fun = self.eval(f)?;
                let mut vals = Vec::with_capacity(args.len());
                for a in args { vals.push(self.eval(a)?); }
                self.apply(&fun, &vals)
            }
            Expr::Lambda { params, body } => Ok(Value::Function(Function {
                name: "{lambda}".into(),
                kind: FuncKind::Lambda { params: params.clone(), body: body.clone() },
            })),
            Expr::Assign { name, value, global } => {
                let v = self.eval(value)?;
                self.assign(name, v.clone(), *global);
                Ok(v)
            }
            Expr::Cond { branches, otherwise } => {
                for (c, t) in branches {
                    if self.eval(c)?.as_bool() { return self.eval(t); }
                }
                self.eval(otherwise)
            }
            Expr::Control { kind, args } => {
                let mut it = args.iter();
                let cond = it.next().ok_or_else(|| QError::new("rank"))?;
                match kind {
                    ControlKind::If => {
                        if self.eval(cond)?.as_bool() {
                            for a in it { self.eval(a)?; }
                        }
                        // `if` evaluates for side effects and returns `::`.
                        Ok(Value::Nil)
                    }
                    ControlKind::Do => {
                        let n = self.eval(cond)?.as_i64().max(0) as usize;
                        let body: Vec<_> = it.collect();
                        for _ in 0..n.min(1_000_000) {
                            for a in &body { self.eval(a)?; }
                        }
                        Ok(Value::Nil)
                    }
                    ControlKind::While => {
                        let body: Vec<_> = it.collect();
                        while self.eval(cond)?.as_bool() {
                            for a in &body { self.eval(a)?; }
                        }
                        Ok(Value::Nil)
                    }
                }
            }
            Expr::Trap { deep: _, args } => {
                if args.len() < 2 { return Err(QError::new("rank")); }
                let target = match self.eval(&args[0]) {
                    Ok(v) => v,
                    Err(e) => return self.trap_fallback(&args[2..], &e),
                };
                if args.len() == 2 { return Ok(target); }
                // `@[x;i;f;y]` / `.[x;i;f;y]`: index/amend with error fallback.
                match self.index(&target, &[args[1].clone()]) {
                    Ok(v) => Ok(v),
                    Err(e) => self.trap_fallback(&args[2..], &e),
                }
            }
            Expr::Sql(sql) => self.eval_sql(sql),
            Expr::Adverb { op, kind, right } => {
                let f = self.eval(op)?;
                if let Some(r) = right {
                    let v = self.eval(r)?;
                    self.apply_adverb(&f, *kind, &v)
                } else {
                    Ok(Value::Function(Function {
                        name: format!("{}adverb", crate::format::show(&f)),
                        kind: FuncKind::Adverb { base: Box::new(f), kind: *kind, right: None },
                    }))
                }
            }
        }
    }

    fn trap_fallback(&mut self, tail: &[Expr], err: &QError) -> Result<Value> {
        if tail.len() >= 2 {
            let f = self.eval(&tail[0])?;
            let mut eargs = Vec::new();
            for a in &tail[1..] { eargs.push(self.eval(a)?); }
            return self.apply(&f, &eargs);
        }
        if tail.len() == 1 {
            return self.eval(&tail[0]);
        }
        Err(err.clone())
    }

    pub fn resolve(&mut self, name: &str) -> Result<Value> {
        for frame in self.locals.iter().rev() {
            if let Some(v) = frame.get(name) { return Ok(v.clone()); }
        }
        if let Some(v) = self.globals.get(name) { return Ok(v.clone()); }
        if let Some(f) = crate::qlib::builtin(name) {
            let fun = Value::Function(Function::native(name, f));
            // Zero-argument constants behave like values, not functions.
            if zero_arg_constant(name) { return self.apply(&fun, &[]); }
            return Ok(fun);
        }
        Err(QError::with_msg("name", name))
    }

    fn index(&mut self, target: &Value, args: &[Expr]) -> Result<Value> {
        let idx = self.eval(&args[0])?;
        self.apply(target, &[idx])
    }

    // ---- application ---------------------------------------------------
    pub fn apply(&mut self, f: &Value, args: &[Value]) -> Result<Value> {
        self.tick()?;
        match f {
            Value::Verb(name) => match crate::qlib::builtin(name) {
                // Primitive verbs (NativeFn) receive bracket args unpacked:
                // `+[1;2]` → plus([1, 2]), `-70![r;l]` → asof_join_core([r, l])
                Some(native) if args.len() == 1 => {
                    match &args[0] {
                        Value::List(items) => native(self, items),
                        other => native(self, &[other.clone()]),
                    }
                }
                Some(native) => native(self, args),
                None => Err(QError::with_msg("nyi", name)),
            },
            Value::Function(fun) => match &fun.kind {
                FuncKind::Native(native) => native(self, args),
                FuncKind::Lambda { params, body } => {
                    let mut frame = HashMap::new();
                    let implicit = ["x", "y", "z"];
                    for (i, name) in params.iter().enumerate() {
                        if let Some(v) = args.get(i) { frame.insert(name.clone(), v.clone()); }
                    }
                    if params.is_empty() {
                        for (i, name) in implicit.iter().enumerate() {
                            if let Some(v) = args.get(i) { frame.insert((*name).into(), v.clone()); }
                        }
                    }
                    // `.z.s` is the q self-reference for recursive lambdas.
                    frame.insert(".z.s".into(), f.clone());
                    self.locals.push(frame);
                    let r = self.eval(body);
                    self.locals.pop();
                    r
                }
                FuncKind::Projected { base, args: bound } => {
                    let mut merged: Vec<Value> = Vec::new();
                    let mut ai = 0;
                    for b in bound {
                        match b {
                            Some(v) => merged.push(v.clone()),
                            None => { if let Some(v) = args.get(ai) { merged.push(v.clone()); ai += 1; } }
                        }
                    }
                    while ai < args.len() { merged.push(args[ai].clone()); ai += 1; }
                    self.apply(base, &merged)
                }
                FuncKind::Adverb { base, kind, right } => {
                    if let Some(r) = right { self.apply_adverb(base, *kind, r) }
                    else if let Some(v) = args.first() { self.apply_adverb(base, *kind, v) }
                    else { Ok(f.clone()) }
                }
                FuncKind::Compose { first, second } => {
                    let mid = self.apply(second, args)?;
                    self.apply(first, &[mid])
                }
            },
            Value::Dict(k, v) => {
                if args.len() != 1 { return Err(QError::new("rank")); }
                let keys = k.elements();
                let vals = v.elements();
                match &args[0] {
                    Value::List(keys_list) => {
                        // Column selection: t[col1 col2] returns sub-table
                        let mut new_keys = Vec::new();
                        let mut new_vals = Vec::new();
                        for key in keys_list {
                            let idx = self.find_key(&keys, key)?;
                            new_keys.push(keys[idx].clone());
                            new_vals.push(vals[idx].clone());
                        }
                        Ok(Value::Dict(
                            Box::new(Value::from_elements(new_keys)),
                            Box::new(Value::from_elements(new_vals)),
                        ))
                    }
                    other => {
                        let idx = self.find_key(&keys, other)?;
                        Ok(vals.get(idx).cloned().unwrap_or_else(|| Value::Null(Type::List)))
                    }
                }
            }
            Value::Table(d) => self.apply(d, args),
            Value::KeyedTable(k, _) => self.apply(k, args),
            Value::List(xs) | Value::Tree(xs) => {
                if args.len() != 1 { return Err(QError::new("rank")); }
                let i = args[0].as_i64();
                let n = xs.len() as i64;
                if i < 0 || i >= n { return Err(QError::new("index")); }
                Ok(xs[i as usize].clone())
            }
            Value::Attr(_, inner) => self.apply(inner, args),
            Value::Nil => Err(QError::new("index")),
            Value::VecJ(v) => self.index_vector(v, args),
            Value::VecI(v) => self.index_vector(v, args),
            Value::VecH(v) => self.index_vector(v, args),
            Value::VecB(v) => self.index_vector(v, args),
            Value::VecG(v) => self.index_vector(v, args),
            Value::VecE(v) => self.index_vector(v, args),
            Value::VecF(v) => self.index_vector(v, args),
            Value::VecC(v) => self.index_vector(v, args),
            Value::VecS(v) => self.index_vector(v, args),
            Value::VecD(v) => self.index_vector(v, args),
            Value::VecT(v) => self.index_vector(v, args),
            Value::VecP(v) => self.index_vector(v, args),
            _ => Err(QError::with_msg("type", crate::format::show(f))),
        }
    }

    fn index_vector<T: Clone + Into<Value>>(&self, v: &[T], args: &[Value]) -> Result<Value> {
        if args.len() != 1 { return Err(QError::new("rank")); }
        let idx = &args[0];
        if idx.is_atom() {
            let n = idx.as_i64();
            if n < 0 || n as usize >= v.len() { return Err(QError::new("index")); }
            return Ok(v[n as usize].clone().into());
        }
        let mut out = Vec::new();
        for i in idx.elements() {
            let n = i.as_i64();
            if n < 0 || n as usize >= v.len() { return Err(QError::new("index")); }
            out.push(v[n as usize].clone().into());
        }
        Ok(Value::from_elements(out))
    }

    fn find_key(&self, keys: &[Value], needle: &Value) -> Result<usize> {
        for (i, k) in keys.iter().enumerate() {
            if k == needle { return Ok(i); }
        }
        Err(QError::with_msg("key", crate::format::show(needle)))
    }

    fn apply_adverb(&mut self, base: &Value, kind: Adverb, right: &Value) -> Result<Value> {
        let elems = right.elements();
        match kind {
            Adverb::Each => {
                let mut out = Vec::with_capacity(elems.len());
                for x in &elems { out.push(self.apply(base, &[x.clone()])?); }
                Ok(Value::from_elements(out))
            }
            Adverb::Over => {
                if elems.is_empty() { return Ok(Value::Nil); }
                let mut acc = elems[0].clone();
                for x in &elems[1..] { acc = self.apply(base, &[acc, x.clone()])?; }
                Ok(acc)
            }
            Adverb::Scan => {
                if elems.is_empty() { return Ok(Value::Nil); }
                let mut acc = elems[0].clone();
                let mut out = vec![acc.clone()];
                for x in &elems[1..] {
                    acc = self.apply(base, &[acc, x.clone()])?;
                    out.push(acc.clone());
                }
                Ok(Value::from_elements(out))
            }
            Adverb::Prior => {
                let mut out = Vec::new();
                for w in elems.windows(2) {
                    out.push(self.apply(base, &[w[1].clone(), w[0].clone()])?);
                }
                Ok(Value::from_elements(out))
            }
            Adverb::EachLeft => {
                let mut rows = Vec::new();
                for x in &elems {
                    let mut row = Vec::new();
                    for y in &elems { row.push(self.apply(base, &[x.clone(), y.clone()])?); }
                    rows.push(Value::from_elements(row));
                }
                Ok(Value::List(rows))
            }
            Adverb::EachRight => {
                let mut rows = Vec::new();
                for y in &elems {
                    let mut row = Vec::new();
                    for x in &elems { row.push(self.apply(base, &[x.clone(), y.clone()])?); }
                    rows.push(Value::from_elements(row));
                }
                Ok(Value::List(rows))
            }
        }
    }

    // ---- q-SQL ----------------------------------------------------------
    fn eval_sql(&mut self, sql: &Sql) -> Result<Value> {
        let mut tbl = self.eval(&sql.table)?;
        // Resolve a table by name through `.Q.v` semantics.
        if matches!(tbl, Value::Sym(_)) {
            let name = tbl.as_str().to_string();
            tbl = self.globals.get(&name).cloned().unwrap_or(tbl);
        }
        let dict = match &tbl {
            Value::Table(d) => (**d).clone(),
            Value::Dict(k, v) => Value::Dict(k.clone(), v.clone()),
            other => return Err(QError::with_msg("type", format!("q-SQL on {}", crate::format::show(other)))),
        };
        let (keys_val, vals_val) = match &dict {
            Value::Dict(k, v) => (k.elements(), v.elements()),
            _ => return Err(QError::new("type")),
        };
        let mut colmap: HashMap<String, Value> = HashMap::new();
        let mut col_order: Vec<String> = Vec::new();
        for (k, v) in keys_val.iter().zip(vals_val.iter()) {
            let name = k.as_str().to_string();
            if !colmap.contains_key(&name) { col_order.push(name.clone()); }
            colmap.insert(name, v.clone());
        }
        // WHERE clause: evaluate in a frame where column names resolve to vectors.
        let mut selected = Vec::new();
        if let Some(w) = &sql.where_ {
            let mask = self.eval_with_columns(w, &colmap)?;
            for (i, b) in mask.elements().iter().enumerate() {
                if b.as_bool() { selected.push(i); }
            }
        } else {
            selected.extend(0..colmap.values().next().map(|v| v.count()).unwrap_or(0));
        }
        for v in colmap.values_mut() {
            *v = pick_indices(v, &selected);
        }

        let mut out_keys: Vec<Value> = Vec::new();
        let mut out_vals: Vec<Value> = Vec::new();

        if sql.kind == SqlKind::Delete {
            let mut keep: Vec<usize> = (0..colmap.values().next().map(|v| v.count()).unwrap_or(0)).collect();
            if let Some(w) = &sql.where_ {
                let mask = self.eval_with_columns(w, &colmap)?;
                keep = mask.elements().iter().enumerate().filter(|(_, b)| !b.as_bool()).map(|(i, _)| i).collect();
            }
            let drop_names: Vec<String> = sql.columns.iter().filter_map(|c| expr_name(&c.expr)).collect();
            for name in &col_order {
                if drop_names.contains(name) { continue; }
                if let Some(v) = colmap.get_mut(name) {
                    *v = pick_indices(v, &keep);
                    out_keys.push(Value::Sym(name.clone())); out_vals.push(v.clone());
                }
            }
            return Ok(Value::Table(Box::new(Value::Dict(
                Box::new(Value::from_elements(out_keys)),
                Box::new(Value::from_elements(out_vals)),
            ))));
        }

        if sql.kind == SqlKind::Exec {
            if let Some(c) = sql.columns.first() {
                let v = self.eval_sql_column(c, &colmap)?;
                return Ok(v);
            }
            return Ok(Value::Nil);
        }

        if sql.kind == SqlKind::Update {
            for c in &sql.columns {
                if let Some(name) = &c.alias {
                    let v = self.eval_sql_column(c, &colmap)?;
                    colmap.insert(name.clone(), v);
                }
            }
            for name in col_order.iter().chain(sql.columns.iter().filter_map(|c| c.alias.as_ref())) {
                if let Some(v) = colmap.get(name) {
                    out_keys.push(Value::Sym(name.clone())); out_vals.push(v.clone());
                }
            }
            return Ok(Value::Table(Box::new(Value::Dict(
                Box::new(Value::from_elements(out_keys)),
                Box::new(Value::from_elements(out_vals)),
            ))));
        }

        // SELECT: either grouped by `by`, or plain column projection.
        if !sql.by.is_empty() {
            let mut groups: Vec<(Vec<Value>, Vec<usize>)> = Vec::new();
            let n = colmap.values().next().map(|v| v.count()).unwrap_or(0);
            let bycols: Vec<(String, Vec<Value>)> = sql.by.iter().filter_map(|c| {
                let nm = expr_name(&c.expr)?;
                let vals = colmap.get(&nm)?.elements();
                Some((nm, vals))
            }).collect();
            for i in 0..n {
                let key: Vec<Value> = bycols.iter().map(|(_, v)| v[i].clone()).collect();
                if let Some((_, ids)) = groups.iter_mut().find(|(k, _)| *k == key) { ids.push(i); }
                else { groups.push((key, vec![i])); }
            }
            // Build aggregate column names once (same for every group), deduplicating like q (price, price1, price2)
            let mut seen_names: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
            let agg_names: Vec<Value> = sql.columns.iter()
                .map(|c| {
                    let name = c.alias.clone().or_else(|| expr_name(&c.expr)).unwrap_or_default();
                            name
                })
                .map(|name| {
                    let count = seen_names.entry(name.clone()).or_insert(0);
                    if *count == 0 {
                        *count += 1;
                        name
                    } else {
                        *count += 1;
                        format!("{}{}", name, count)
                    }
                })
                .map(Value::Sym)
                .collect();
            let mut key_rows: Vec<Vec<Value>> = Vec::new();
            let mut agg_rows: Vec<Vec<Value>> = Vec::new();
            for (key, ids) in &groups {
                let mut sub = colmap.clone();
                for v in sub.values_mut() { *v = pick_indices(v, ids); }
                let mut row = Vec::new();
                for c in &sql.columns {
                    row.push(self.eval_sql_column(c, &sub)?);
                }
                key_rows.push(key.clone());
                agg_rows.push(row);
            }
            let key_names: Vec<Value> = bycols.iter().map(|(nm, _)| Value::Sym(nm.clone())).collect();
            let key_cols: Vec<Value> = (0..bycols.len())
                .map(|i| Value::from_elements(key_rows.iter().map(|r| r[i].clone()).collect()))
                .collect();
            let val_cols: Vec<Value> = (0..agg_names.len())
                .map(|i| Value::from_elements(agg_rows.iter().map(|r| r[i].clone()).collect()))
                .collect();
            let keys_table = Value::Table(Box::new(Value::Dict(
                Box::new(Value::from_elements(key_names)),
                Box::new(Value::from_elements(key_cols)),
            )));
            let vals_table = Value::Table(Box::new(Value::Dict(
                Box::new(Value::from_elements(agg_names)),
                Box::new(Value::from_elements(val_cols)),
            )));
            return Ok(Value::KeyedTable(Box::new(keys_table), Box::new(vals_table)));
        }

        if sql.columns.is_empty() {
            for name in &col_order {
                if let Some(v) = colmap.get(name) {
                    out_keys.push(Value::Sym(name.clone())); out_vals.push(v.clone());
                }
            }
        } else {
            for c in &sql.columns {
                let name = c.alias.clone().or_else(|| expr_name(&c.expr)).unwrap_or_default();
                out_keys.push(Value::Sym(name));
                out_vals.push(self.eval_sql_column(c, &colmap)?);
            }
        }
        Ok(Value::Table(Box::new(Value::Dict(
            Box::new(Value::from_elements(out_keys)),
            Box::new(Value::from_elements(out_vals)),
        ))))
    }

    fn eval_sql_column(&mut self, c: &crate::ast::SqlColumn, cols: &HashMap<String, Value>) -> Result<Value> {
        match &c.expr {
            Expr::Var(name) => cols.get(name).cloned().ok_or_else(|| QError::with_msg("name", name)),
            Expr::Lit(Value::Sym(name)) => cols.get(name).cloned().ok_or_else(|| QError::with_msg("name", name)),
            _ => self.eval_with_columns(&c.expr, cols),
        }
    }

    pub fn eval_with_columns(&mut self, e: &Expr, cols: &HashMap<String, Value>) -> Result<Value> {
        self.locals.push(cols.clone());
        let r = self.eval(e);
        self.locals.pop();
        r
    }
}

impl EngineApi for Engine {
    fn eval_expr(&mut self, expr: &Expr) -> Result<Value> { self.eval(expr) }
    fn apply(&mut self, f: &Value, args: &[Value]) -> Result<Value> { self.apply(f, args) }
    fn lookup(&self, name: &str) -> Option<Value> {
        for frame in self.locals.iter().rev() {
            if let Some(v) = frame.get(name) { return Some(v.clone()); }
        }
        if let Some(v) = self.globals.get(name) { return Some(v.clone()); }
        crate::qlib::builtin(name).map(|f| Value::Function(Function::native(name, f)))
    }
    fn assign(&mut self, name: &str, value: Value, global: bool) {
        if global || self.locals.is_empty() {
            self.globals.insert(name.to_string(), value);
        } else {
            self.locals.last_mut().unwrap().insert(name.to_string(), value);
        }
    }
    fn call_named(&mut self, name: &str, args: &[Value]) -> Result<Value> {
        // `.q.parse` / `.q.eval` need the parser and tree interpreter.
        if name == ".q.parse" || name == "parse" {
            let src = args.first().ok_or_else(|| QError::new("rank"))?.as_string();
            if src.starts_with('\\') {
                return Ok(Value::List(vec![Value::Sym("system".into()),
                    Value::VecC(src[1..].chars().collect())]));
            }
            return self.parse_tree(&src);
        }
        if name == ".q.eval" || name == "eval" {
            let tree = args.first().ok_or_else(|| QError::new("rank"))?;
            return self.eval_tree(tree);
        }
        if name == ".z.s" {
            if let Some(v) = self.lookup(name) { return self.apply(&v, args); }
        }
        let f = self.resolve(name)?;
        self.apply(&f, args)
    }
}

/// Names whose native builtin takes no arguments and therefore evaluates to
/// a value when used bare (`pi`, `.Q.A`, `.ffi.sizeof`, ...).
fn zero_arg_constant(name: &str) -> bool {
    matches!(name,
        "pi" | "eb" | "ln2" | ".q.pi" | ".q.eb" | ".q.ln2"
        | ".ffi.sizeof" | ".Q.A" | ".Q.n" | ".q.mdict.dummy")
}

fn expr_name(e: &Expr) -> Option<String> {
    match e {
        Expr::Var(s) => Some(s.clone()),
        Expr::Lit(Value::Sym(s)) => Some(s.clone()),
        Expr::Lit(Value::VecC(c)) => Some(c.iter().collect()),
        // `sum px` is named `px` in q-SQL unless given an explicit alias.
        Expr::Call(f, args) if args.len() == 1 => {
            if matches!(&**f, Expr::Var(op) if matches!(op.as_str(),
                "sum" | "prd" | "avg" | "min" | "max" | "count" | "first" | "last"
                | "med" | "var" | "dev" | "cov" | "cor" | "wsum" | "wavg")) {
                expr_name(&args[0])
            } else { None }
        }
        _ => None,
    }
}

fn pick_indices(v: &Value, ids: &[usize]) -> Value {
    let elems = v.elements();
    Value::from_elements(ids.iter().filter_map(|&i| elems.get(i).cloned()).collect())
}

/// Convert a `-5!` parse tree back into an AST for `.q.eval`.
fn tree_to_expr(v: &Value) -> Result<Expr> {
    match v {
        Value::Tree(items) => tree_to_expr(&Value::List(items.clone())),
        Value::Sym(s) => {
            if crate::qlib::builtin(s).is_some() { Ok(Expr::Var(s.clone())) }
            else { Ok(Expr::Lit(Value::Sym(s.clone()))) }
        }
        Value::List(xs) if xs.is_empty() => Ok(Expr::Lit(Value::Nil)),
        Value::List(xs) => {
            let first = &xs[0];
            let op = match first {
                Value::Sym(s) => s.clone(),
                _ => return Err(QError::new("type")),
            };
            let mut args = Vec::new();
            for x in &xs[1..] { args.push(tree_to_expr(x)?); }
            if args.len() == 1 { Ok(Expr::Call(Box::new(Expr::Var(op)), args)) }
            else { Ok(Expr::Call(Box::new(Expr::Var(op)), args)) }
        }
        other => Ok(Expr::Lit(other.clone())),
    }
}

/// Register `system` handling: `\`-commands are parsed as calls to this name.
pub fn system_builtin() -> NativeFn {
    |_eng, args| {
        let cmd = args.first().ok_or_else(|| QError::new("rank"))?.as_string();
        match cmd.as_str() {
            "w" => Ok(Value::Nil),
            "d ." | "d .q" | "d .Q" | "d .h" | "d .j" | "d .ffi" | "d .pq" => Ok(Value::Nil),
            _ => Err(QError::new("nyi")),
        }
    }
}
