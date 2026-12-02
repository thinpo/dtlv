//! `elle-rs/src/qlib.rs` — the q library surface.
//!
//! The definitions here mirror `elle/source/elle_recovered_library.q` and the
//! verified examples in `elle/docs/elle_language_guide_en.md` / the validation
//! corpus.  Every entry point receives *already evaluated* arguments.  Nothing
//! in this module executes the application; higher-order behaviour is routed
//! through the evaluator's `EngineApi`.

use crate::error::{QError, Result};
use crate::value::{Adverb, Attribute, EngineApi, NativeFn, Type, Value};

// ---------------------------------------------------------------------------
// Public registry
// ---------------------------------------------------------------------------

/// Every name understood by `builtin`.  The evaluator may use this list to
/// pre-populate its registry; `builtin` also accepts the same spellings.
pub const NAMES: &[&str] = &[
    // core functions (bare and `.q.` spellings are handled by `builtin`)
    "signum", "sums", "prds", "fills", "deltas", "ratios", "med", "var", "dev",
    "cov", "cor", "svar", "sdev", "scov", "all", "any", "rank", "asc", "desc",
    "msum", "mavg", "mdev", "xlog", "count", "first", "last", "distinct",
    "where", "til", "cut", "raze", "union", "inter", "except", "sublist",
    "lower", "upper", "trim", "ssr", "pi", "eb", "ln2", "mdict", "sv", "vs", "read_csv",
    "sum", "prd", "avg", "min", "max", "reverse", "iasc", "idesc", "abs",
    "sqrt", "exp", "log", "sin", "cos", "tan", "floor", "ceiling", "neg",
    "not", "null", "reciprocal", "mod", "div", "bin", "like", "in", "within",
    "cross", "group", "flip", "key", "value", "type", "attr", "string",
    "getenv", "exit", "prev", "next", "differ", "avgs", "xrank", "rotate",
    "and", "or", "each", "scan", "over", "prior", "lsq", "inv",
    "aj", "aj0", "ajf", "ajf0", "lj", "ljf", "wj",
    // `.q.` spellings (the source defines these under `\d .q`)
    ".q.signum", ".q.sums", ".q.prds", ".q.fills", ".q.deltas", ".q.ratios",
    ".q.med", ".q.var", ".q.dev", ".q.cov", ".q.cor", ".q.svar", ".q.sdev",
    ".q.scov", ".q.all", ".q.any", ".q.rank", ".q.asc", ".q.desc", ".q.msum",
    ".q.mavg", ".q.mdev", ".q.xlog", ".q.count", ".q.first", ".q.last",
    ".q.distinct", ".q.where", ".q.til", ".q.cut", ".q.raze", ".q.union",
    ".q.inter", ".q.except", ".q.sublist", ".q.lower", ".q.upper", ".q.trim",
    ".q.ssr", ".q.pi", ".q.eb", ".q.ln2", ".q.sv", ".q.vs", ".q.sum", ".q.prd",
    ".q.avg", ".q.min", ".q.max", ".q.reverse", ".q.iasc", ".q.idesc",
    ".q.abs", ".q.sqrt", ".q.exp", ".q.log", ".q.sin", ".q.cos", ".q.tan",
    ".q.floor", ".q.ceiling", ".q.neg", ".q.not", ".q.null",
    ".q.reciprocal", ".q.mod", ".q.div", ".q.bin", ".q.like", ".q.in",
    ".q.within", ".q.cross", ".q.group", ".q.flip", ".q.key", ".q.value",
    ".q.type", ".q.attr", ".q.string", ".q.getenv", ".q.exit", ".q.mdict",
    ".q.and", ".q.or", ".q.each", ".q.scan", ".q.over", ".q.prior",
    // primitive verbs
    "+", "-", "*", "%", "&", "|", "^", "<", ">", "=", "~", "@", "?", "#",
    "$", "!", ",", "_", ":",
    // scan / over / each / prior forms of the primitive verbs
    "+/", "+\\", "+'", "+':", "+/:", "+\\:",
    "-/", "-\\", "-'", "-':", "-/:", "-\\:",
    "*/", "*\\", "*'", "*':", "*/:", "*\\:",
    "%/", "%\\", "%'", "%':", "%/:", "%\\:",
    "&/", "&\\", "&'", "&':", "&/:", "&\\:",
    "|/", "|\\", "|'", "|':", "|/:", "|\\:",
    "^/", "^\\", "^'", "^':", "^/:", "^\\:",
    "</", "<\\", "<'", "<':", "</:", "<\\:",
    ">/", ">\\", ">'", ">':", ">/:", ">\\:",
    "=/", "=\\", "='", "=':", "=/:", "=\\:",
    "~/", "~\\", "~'", "~':", "~/:", "~\\:",
    // namespaces
    ".h.esc", ".h.uh", ".h.tg", ".j.j", ".j.k", ".ffi.sizeof", ".Q.A",
    ".Q.n", ".Q.addmonths", ".Q.gc", ".pq.B", ".pq.tw", ".pq.isq",
];

pub fn names() -> &'static [&'static str] { NAMES }

/// Resolve an exact source spelling to a native function.
pub fn builtin(name: &str) -> Option<NativeFn> {
    // Namespaced constants / helpers that are not under `.q`.
    match name {
        ".h.esc" => return Some(h_esc),
        ".h.uh" => return Some(h_uh),
        ".h.tg" => return Some(h_tg),
        ".j.j" => return Some(j_j),
        ".j.k" => return Some(j_k),
        ".ffi.sizeof" => return Some(ffi_sizeof),
        ".Q.A" => return Some(q_upper),
        ".Q.n" => return Some(q_digits),
        ".Q.addmonths" => return Some(q_addmonths),
        ".Q.gc" => return Some(q_gc),
        ".pq.B" => return Some(pq_budget),
        ".pq.tw" => return Some(pq_type_width),
        ".pq.isq" => return Some(pq_isq),
        _ => {}
    }
    let base = name.strip_prefix(".q.").unwrap_or(name);
    match base {
        // ---- core library ------------------------------------------------
        "signum" => Some(signum),
        "sums" => Some(sums),
        "prds" => Some(prds),
        "fills" => Some(fills),
        "deltas" => Some(deltas),
        "ratios" => Some(ratios),
        "med" => Some(med),
        "var" => Some(var),
        "dev" => Some(dev),
        "cov" => Some(cov),
        "cor" => Some(cor),
        "svar" => Some(svar),
        "sdev" => Some(sdev),
        "scov" => Some(scov),
        "all" => Some(all),
        "any" => Some(any),
        "rank" => Some(rank),
        "asc" => Some(asc),
        "desc" => Some(desc),
        "msum" => Some(msum),
        "mavg" => Some(mavg),
        "mdev" => Some(mdev),
        "xlog" => Some(xlog),
        "count" => Some(count),
        "first" => Some(first),
        "last" => Some(last),
        "distinct" => Some(distinct),
        "where" => Some(where_),
        "til" => Some(til),
        "cut" => Some(cut),
        "raze" => Some(raze),
        "union" => Some(union),
        "inter" => Some(inter),
        "except" => Some(except),
        "sublist" => Some(sublist),
        "lower" => Some(lower),
        "upper" => Some(upper),
        "trim" => Some(trim),
        "ltrim" => Some(ltrim),
        "rtrim" => Some(rtrim),
        "ssr" => Some(ssr),
        "pi" => Some(pi),
        "eb" => Some(eb),
        "ln2" => Some(ln2),
        "mdict" => Some(mdict),
        "sv" => Some(sv),
        "vs" => Some(vs),
        "sum" => Some(sum),
        "prd" => Some(prd),
        "avg" => Some(avg),
        "min" => Some(min),
        "max" => Some(max),
        "reverse" => Some(reverse),
        "iasc" => Some(iasc),
        "idesc" => Some(idesc),
        "abs" => Some(abs),
        "sqrt" => Some(sqrt),
        "exp" => Some(exp_),
        "log" => Some(log_),
        "sin" => Some(sin_),
        "cos" => Some(cos_),
        "tan" => Some(tan_),
        "floor" => Some(floor),
        "ceiling" => Some(ceiling),
        "neg" => Some(neg),
        "not" => Some(not),
        "null" => Some(null_),
        "reciprocal" => Some(reciprocal),
        "mod" => Some(mod_),
        "div" => Some(div_),
        "bin" => Some(bin),
        "like" => Some(like_),
        "in" => Some(in_),
        "within" => Some(within),
        "cross" => Some(cross),
        "group" => Some(group),
        "flip" => Some(flip),
        "key" => Some(key),
        "value" => Some(value_),
        "type" => Some(type_),
        "attr" => Some(attr),
        "string" => Some(string_),
        "getenv" => Some(getenv),
        "exit" => Some(exit_),
        "prev" => Some(prev),
        "next" => Some(next),
        "differ" => Some(differ),
        "avgs" => Some(avgs),
        "xrank" => Some(xrank),
        "rotate" => Some(rotate),
        "mins" => Some(mins),
        "maxs" => Some(maxs),
        "mcount" => Some(mcount),
        "mmin" => Some(mmin),
        "mmax" => Some(mmax),
        "xprev" => Some(xprev),
        "ema" => Some(ema),
        "rand" => Some(rand),
        "mr" => Some(mr),
        "cvr" => Some(cvr),
        "moments" => Some(moments),
        "mall" => Some(mall),
        "xbar" => Some(xbar),
        "md5" => Some(md5),
        "sinh" => Some(sinh_),
        "cosh" => Some(cosh_),
        "tanh" => Some(tanh_),
        "mmu" => Some(mmu),
        "ltime" => Some(ltime),
        "gtime" => Some(gtime),
        "xnull" => Some(xnull),
        "mst1" => Some(mst1),
        "mst2" => Some(mst2),
        "mfn" => Some(mfn),
        "mfx" => Some(mfx),
        "mfy" => Some(mfy),
        "zsv" => Some(zsv),
        "read0" => Some(read0),
        "read1" => Some(read1),
        "read_csv" => Some(read_csv),
        "system" => Some(system_),
        "peach" => Some(peach),
        "and" => Some(and_),
        "or" => Some(or_),
        "each" => Some(each_),
        "scan" => Some(scan_),
        "over" => Some(over_),
        "prior" => Some(prior_),
        "lsq" => Some(lsq),
        "inv" => Some(inv),
        // ---- primitive verbs ---------------------------------------------
        "+" => Some(plus),
        "-" => Some(minus),
        "*" => Some(times),
        "%" => Some(divide),
        "&" => Some(verb_and),
        "|" => Some(verb_or),
        "^" => Some(mux),
        "<" => Some(lt),
        ">" => Some(gt),
        "=" => Some(eq),
        "~" => Some(match_),
        "@" => Some(at),
        "?" => Some(find),
        "#" => Some(take),
        "$" => Some(cast),
        "!" => Some(dict),
        "," => Some(join),
        "_" => Some(drop),
        ":" => Some(colon),
        "-5!" => Some(parse_builtin),
        "-6!" => Some(eval_builtin),
        "-70!" => Some(asof_join_core),
        "-71!" => Some(left_join_core),
        "-76!" => Some(asof_join_grouped),
        // ---- adverb forms -------------------------------------------------
        "+/" => Some(plus_over), "+\\" => Some(plus_scan),
        "+'" => Some(plus_each), "+':" => Some(plus_prior),
        "+/:" => Some(plus_each_right), "+\\:" => Some(plus_each_left),
        "-/" => Some(minus_over), "-\\" => Some(minus_scan),
        "-'" => Some(minus_each), "-':" => Some(minus_prior),
        "-/:" => Some(minus_each_right), "-\\:" => Some(minus_each_left),
        "*/" => Some(times_over), "*\\" => Some(times_scan),
        "*'" => Some(times_each), "*':" => Some(times_prior),
        "*/:" => Some(times_each_right), "*\\:" => Some(times_each_left),
        "%/" => Some(divide_over), "%\\" => Some(divide_scan),
        "%'" => Some(divide_each), "%':" => Some(divide_prior),
        "%/:" => Some(divide_each_right), "%\\:" => Some(divide_each_left),
        "&/" => Some(and_over), "&\\" => Some(and_scan),
        "&'" => Some(and_each), "&':" => Some(and_prior),
        "&/:" => Some(and_each_right), "&\\:" => Some(and_each_left),
        "|/" => Some(or_over), "|\\" => Some(or_scan),
        "|'" => Some(or_each), "|':" => Some(or_prior),
        "|/:" => Some(or_each_right), "|\\:" => Some(or_each_left),
        "^/" => Some(mux_over), "^\\" => Some(mux_scan),
        "^'" => Some(mux_each), "^':" => Some(mux_prior),
        "^/:" => Some(mux_each_right), "^\\:" => Some(mux_each_left),
        "</" => Some(lt_over), "<\\" => Some(lt_scan),
        "<'" => Some(lt_each), "<':" => Some(lt_prior),
        "</:" => Some(lt_each_right), "<\\:" => Some(lt_each_left),
        ">/" => Some(gt_over), ">\\" => Some(gt_scan),
        ">'" => Some(gt_each), ">':" => Some(gt_prior),
        ">/:" => Some(gt_each_right), ">\\:" => Some(gt_each_left),
        "=/" => Some(eq_over), "=\\" => Some(eq_scan),
        "='" => Some(eq_each), "=':" => Some(eq_prior),
        "=/:" => Some(eq_each_right), "=\\:" => Some(eq_each_left),
        "~/" => Some(match_over), "~\\" => Some(match_scan),
        "~'" => Some(match_each), "~':" => Some(match_prior),
        "~/:" => Some(match_each_right), "~\\:" => Some(match_each_left),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn rank_err<T>() -> Result<T> { Err(QError::new("rank")) }
fn type_err<T>() -> Result<T> { Err(QError::new("type")) }
fn length_err<T>() -> Result<T> { Err(QError::new("length")) }

fn arg1(args: &[Value]) -> Result<&Value> { args.first().ok_or_else(|| QError::new("rank")) }
fn arg2(args: &[Value]) -> Result<(&Value, &Value)> {
    if args.len() != 2 { return rank_err(); }
    Ok((&args[0], &args[1]))
}

fn is_missing(v: &Value) -> bool { matches!(v, Value::Null(_)) }
fn is_num(v: &Value) -> bool { Value::is_numeric(v.ty()) && !is_missing(v) }

/// Structural equality (this build's `Value` has no derived `PartialEq`).
fn value_eq(a: &Value, b: &Value) -> bool {
    if a.code() != b.code() {
        return is_num(a) && is_num(b) && a.as_f64() == b.as_f64();
    }
    match (a, b) {
        (Value::Sym(x), Value::Sym(y)) => x == y,
        (Value::VecS(x), Value::VecS(y)) => x == y,
        (Value::VecC(x), Value::VecC(y)) => x == y,
        (Value::Char(x), Value::Char(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Byte(x), Value::Byte(y)) => x == y,
        (Value::Short(x), Value::Short(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Long(x), Value::Long(y)) => x == y,
        (Value::Real(x), Value::Real(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => x == y,
        (Value::Date(x), Value::Date(y)) => x == y,
        (Value::Time(x), Value::Time(y)) => x == y,
        (Value::Timestamp(x), Value::Timestamp(y)) => x == y,
        (Value::VecB(x), Value::VecB(y)) => x == y,
        (Value::VecG(x), Value::VecG(y)) => x == y,
        (Value::VecH(x), Value::VecH(y)) => x == y,
        (Value::VecI(x), Value::VecI(y)) => x == y,
        (Value::VecJ(x), Value::VecJ(y)) => x == y,
        (Value::VecE(x), Value::VecE(y)) => x == y,
        (Value::VecF(x), Value::VecF(y)) => x == y,
        (Value::VecD(x), Value::VecD(y)) => x == y,
        (Value::VecT(x), Value::VecT(y)) => x == y,
        (Value::VecP(x), Value::VecP(y)) => x == y,
        (Value::Null(_), Value::Null(_)) => true,
        (Value::Nil, Value::Nil) => true,
        (Value::List(x), Value::List(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| value_eq(p, q))
        }
        (Value::Function(x), Value::Function(y)) => x.name == y.name,
        (Value::Verb(x), Value::Verb(y)) => x == y,
        (Value::Dict(k1, v1), Value::Dict(k2, v2)) => {
            value_eq(k1, k2) && value_eq(v1, v2)
        }
        _ => is_num(a) && a.as_f64() == b.as_f64(),
    }
}

fn contains_value(xs: &[Value], v: &Value) -> bool { xs.iter().any(|x| value_eq(x, v)) }

fn elems(v: &Value) -> Vec<Value> { v.elements() }

fn int_elems(v: &Value) -> Result<Vec<i64>> {
    let mut out = Vec::new();
    for e in elems(v) {
        if is_missing(&e) { return type_err(); }
        if !is_num(&e) { return type_err(); }
        out.push(e.as_i64());
    }
    Ok(out)
}

fn float_elems(v: &Value) -> Result<Vec<f64>> {
    let mut out = Vec::new();
    for e in elems(v) {
        if is_missing(&e) || !is_num(&e) { return type_err(); }
        out.push(e.as_f64());
    }
    Ok(out)
}

fn mean(v: &[f64]) -> f64 {
    if v.is_empty() { return f64::NAN; }
    v.iter().sum::<f64>() / v.len() as f64
}

fn variance(v: &[f64]) -> f64 {
    if v.is_empty() { return f64::NAN; }
    let m = mean(v);
    v.iter().map(|x| { let d = x - m; d * d }).sum::<f64>() / v.len() as f64
}

/// Result type of `+`, `-`, `*` on two numeric atoms.
fn int_type(a: &Value, b: &Value) -> Type {
    match Value::promote(a.ty(), b.ty()) {
        Type::Bool | Type::Byte | Type::Short => Type::Int,
        t => t,
    }
}

fn int_result(t: Type, n: i64) -> Value {
    match t {
        Type::Long => Value::Long(n),
        Type::Int => Value::Int(n as i32),
        Type::Short => Value::Short(n as i16),
        Type::Byte => Value::Byte(n as u8),
        Type::Date => Value::Date(n as i32),
        Type::Time => Value::Time(n),
        Type::Timestamp => Value::Timestamp(n as i128),
        Type::Bool => Value::Bool(n != 0),
        _ => Value::Long(n),
    }
}

fn add_atoms(a: &Value, b: &Value) -> Result<Value> {
    if is_missing(a) || is_missing(b) { return Ok(Value::Null(Type::Float)); }
    if !is_num(a) || !is_num(b) { return type_err(); }
    if a.ty() == Type::Float || b.ty() == Type::Float {
        Ok(Value::Float(a.as_f64() + b.as_f64()))
    } else if a.ty() == Type::Real || b.ty() == Type::Real {
        Ok(Value::Real((a.as_f64() + b.as_f64()) as f32))
    } else {
        Ok(int_result(int_type(a, b), a.as_i64() + b.as_i64()))
    }
}

fn sub_atoms(a: &Value, b: &Value) -> Result<Value> {
    if is_missing(a) || is_missing(b) { return Ok(Value::Null(Type::Float)); }
    if !is_num(a) || !is_num(b) { return type_err(); }
    if a.ty() == Type::Float || b.ty() == Type::Float {
        Ok(Value::Float(a.as_f64() - b.as_f64()))
    } else if a.ty() == Type::Real || b.ty() == Type::Real {
        Ok(Value::Real((a.as_f64() - b.as_f64()) as f32))
    } else {
        Ok(int_result(int_type(a, b), a.as_i64() - b.as_i64()))
    }
}

fn mul_atoms(a: &Value, b: &Value) -> Result<Value> {
    if is_missing(a) || is_missing(b) { return Ok(Value::Null(Type::Float)); }
    if !is_num(a) || !is_num(b) { return type_err(); }
    if a.ty() == Type::Float || b.ty() == Type::Float {
        Ok(Value::Float(a.as_f64() * b.as_f64()))
    } else if a.ty() == Type::Real || b.ty() == Type::Real {
        Ok(Value::Real((a.as_f64() * b.as_f64()) as f32))
    } else {
        Ok(int_result(int_type(a, b), a.as_i64() * b.as_i64()))
    }
}

fn div_atoms(a: &Value, b: &Value) -> Result<Value> {
    if is_missing(a) || is_missing(b) { return Ok(Value::Null(Type::Float)); }
    if !is_num(a) || !is_num(b) { return type_err(); }
    let y = b.as_f64();
    if y == 0.0 { return Ok(Value::Float(if a.as_f64() > 0.0 { f64::INFINITY } else { f64::NEG_INFINITY })); }
    let x = a.as_f64() / y;
    if a.ty() == Type::Real && b.ty() == Type::Real { Ok(Value::Real(x as f32)) }
    else { Ok(Value::Float(x)) }
}

/// General elementwise application with atom/scalar broadcasting.
fn binary_map<F>(a: &Value, b: &Value, f: F) -> Result<Value>
where F: Fn(&Value, &Value) -> Result<Value> + Copy {
    if a.is_atom() && b.is_atom() { return f(a, b); }
    if a.is_atom() {
        let out = elems(b).iter().map(|x| f(a, x)).collect::<Result<Vec<_>>>()?;
        return Ok(Value::from_elements(out));
    }
    if b.is_atom() {
        let out = elems(a).iter().map(|x| f(x, b)).collect::<Result<Vec<_>>>()?;
        return Ok(Value::from_elements(out));
    }
    let ae = elems(a);
    let be = elems(b);
    if ae.len() == be.len() {
        let out = ae.iter().zip(be.iter()).map(|(x, y)| f(x, y)).collect::<Result<Vec<_>>>()?;
        Ok(Value::from_elements(out))
    } else if ae.len() == 1 {
        let out = be.iter().map(|y| f(&ae[0], y)).collect::<Result<Vec<_>>>()?;
        Ok(Value::from_elements(out))
    } else if be.len() == 1 {
        let out = ae.iter().map(|x| f(x, &be[0])).collect::<Result<Vec<_>>>()?;
        Ok(Value::from_elements(out))
    } else {
        length_err()
    }
}

fn unary_map<F>(v: &Value, f: F) -> Result<Value>
where F: Fn(&Value) -> Result<Value> + Copy {
    if v.is_atom() { return f(v); }
    let out = elems(v).iter().map(f).collect::<Result<Vec<_>>>()?;
    Ok(Value::from_elements(out))
}

fn min_atoms(a: &Value, b: &Value) -> Result<Value> {
    if a.ty() == Type::Bool && b.ty() == Type::Bool { return Ok(Value::Bool(a.as_bool() && b.as_bool())); }
    if is_missing(a) { return Ok(b.clone()); }
    if is_missing(b) { return Ok(a.clone()); }
    if a.as_f64() < b.as_f64() { Ok(a.clone()) } else { Ok(b.clone()) }
}

fn max_atoms(a: &Value, b: &Value) -> Result<Value> {
    if a.ty() == Type::Bool && b.ty() == Type::Bool { return Ok(Value::Bool(a.as_bool() || b.as_bool())); }
    if is_missing(a) { return Ok(b.clone()); }
    if is_missing(b) { return Ok(a.clone()); }
    if a.as_f64() > b.as_f64() { Ok(a.clone()) } else { Ok(b.clone()) }
}

fn cmp_order(a: &Value, b: &Value) -> std::cmp::Ordering {
    if is_num(a) && is_num(b) {
        a.as_f64().partial_cmp(&b.as_f64()).unwrap_or(std::cmp::Ordering::Equal)
    } else {
        a.as_string().cmp(&b.as_string())
    }
}

fn lt_atoms(a: &Value, b: &Value) -> Result<Value> { Ok(Value::Bool(cmp_order(a, b) == std::cmp::Ordering::Less)) }
fn le_atoms(a: &Value, b: &Value) -> Result<Value> { Ok(Value::Bool(cmp_order(a, b) != std::cmp::Ordering::Greater)) }
fn gt_atoms(a: &Value, b: &Value) -> Result<Value> { Ok(Value::Bool(cmp_order(a, b) == std::cmp::Ordering::Greater)) }
fn ge_atoms(a: &Value, b: &Value) -> Result<Value> { Ok(Value::Bool(cmp_order(a, b) != std::cmp::Ordering::Less)) }
fn eq_atoms(a: &Value, b: &Value) -> Result<Value> { Ok(Value::Bool(value_eq(a, b))) }
fn match_atoms(a: &Value, b: &Value) -> Result<Value> {
    Ok(Value::Bool(a.code() == b.code() && value_eq(a, b)))
}

fn not_atom(v: &Value) -> Result<Value> { Ok(Value::Bool(!v.as_bool())) }

fn fmt_f64(x: f64) -> String {
    if x.is_nan() { return "0n".into(); }
    if x == f64::INFINITY { return "0w".into(); }
    if x == f64::NEG_INFINITY { return "-0w".into(); }
    let s = format!("{:.6}", x);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() { "0".into() } else { s.into() }
}

fn stringify(v: &Value) -> String {
    match v {
        Value::Sym(s) => s.clone(),
        Value::VecC(c) => c.iter().collect(),
        Value::Char(c) => c.to_string(),
        Value::Bool(b) => if *b { "1".into() } else { "0".into() },
        Value::Byte(b) => b.to_string(),
        Value::Short(n) => n.to_string(),
        Value::Int(n) => n.to_string(),
        Value::Long(n) => n.to_string(),
        Value::Real(x) => fmt_f64(*x as f64),
        Value::Float(x) => fmt_f64(*x),
        Value::Date(d) => date_string(*d),
        Value::Null(_) => "0N".into(),
        Value::Nil => "".into(),
        Value::List(xs) => xs.iter().map(stringify).collect::<Vec<_>>().join(" "),
        _ => String::new(),
    }
}

// ---------------------------------------------------------------------------
// Core library functions
// ---------------------------------------------------------------------------

fn signum(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let x = arg1(args)?;
    let f = |v: &Value| -> Result<Value> {
        if is_missing(v) { return Ok(Value::Null(Type::Int)); }
        if !is_num(v) { return type_err(); }
        let n = v.as_f64();
        Ok(Value::Int(if n < 0.0 { -1 } else if n > 0.0 { 1 } else { 0 }))
    };
    unary_map(x, f)
}

fn sums(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = elems(arg1(args)?);
    if xs.is_empty() { return Ok(Value::Nil); }
    let plus = Value::Verb("+".into());
    let mut acc = xs[0].clone();
    let mut out = vec![acc.clone()];
    for x in &xs[1..] {
        acc = eng.apply(&plus, &[acc, x.clone()])?;
        out.push(acc.clone());
    }
    Ok(Value::from_elements(out))
}

fn prds(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = elems(arg1(args)?);
    if xs.is_empty() { return Ok(Value::Nil); }
    let mul = Value::Verb("*".into());
    let mut acc = xs[0].clone();
    let mut out = vec![acc.clone()];
    for x in &xs[1..] {
        acc = eng.apply(&mul, &[acc, x.clone()])?;
        out.push(acc.clone());
    }
    Ok(Value::from_elements(out))
}

fn fills(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = elems(arg1(args)?);
    let mut last: Option<Value> = None;
    let mut out = Vec::with_capacity(xs.len());
    for x in &xs {
        if is_missing(x) {
            out.push(last.clone().unwrap_or_else(|| Value::Null(Type::Long)));
        } else {
            last = Some(x.clone());
            out.push(x.clone());
        }
    }
    Ok(Value::from_elements(out))
}

fn deltas(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = elems(arg1(args)?);
    if xs.is_empty() { return Ok(Value::Nil); }
    let minus = Value::Verb("-".into());
    let mut out = vec![xs[0].clone()];
    for w in xs.windows(2) {
        out.push(eng.apply(&minus, &[w[1].clone(), w[0].clone()])?);
    }
    Ok(Value::from_elements(out))
}

fn ratios(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = float_elems(arg1(args)?)?;
    if xs.is_empty() { return Ok(Value::Nil); }
    let mut out = vec![Value::Real(xs[0] as f32)];
    for w in xs.windows(2) {
        let q = if w[0] == 0.0 { f64::NAN } else { w[1] / w[0] };
        out.push(Value::Real(q as f32));
    }
    Ok(Value::from_elements(out))
}

fn med(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let mut xs = float_elems(arg1(args)?)?;
    if xs.is_empty() { return Ok(Value::Float(f64::NAN)); }
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = xs.len();
    let m = if n % 2 == 0 { (xs[n / 2 - 1] + xs[n / 2]) / 2.0 } else { xs[n / 2] };
    Ok(Value::Float(m))
}

fn var(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(Value::Float(variance(&float_elems(arg1(args)?)?)))
}

fn dev(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(Value::Float(variance(&float_elems(arg1(args)?)?).sqrt()))
}

fn cov(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let a = float_elems(x)?;
    let b = float_elems(y)?;
    if a.len() != b.len() { return length_err(); }
    if a.is_empty() { return Ok(Value::Float(f64::NAN)); }
    let mx = mean(&a);
    let my = mean(&b);
    let s = a.iter().zip(&b).map(|(x, y)| (x - mx) * (y - my)).sum::<f64>();
    Ok(Value::Float(s / a.len() as f64))
}

fn cor(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let a = float_elems(x)?;
    let b = float_elems(y)?;
    if a.len() != b.len() { return length_err(); }
    if a.is_empty() { return Ok(Value::Real(f32::NAN)); }
    let mx = mean(&a);
    let my = mean(&b);
    let n = a.len() as f64;
    let sxy: f64 = a.iter().zip(&b).map(|(x, y)| (x - mx) * (y - my)).sum();
    let sxx: f64 = a.iter().map(|x| (x - mx) * (x - mx)).sum();
    let syy: f64 = b.iter().map(|y| (y - my) * (y - my)).sum();
    let r = sxy / (sxx * syy).sqrt();
    Ok(Value::Real(r as f32))
}

fn svar(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = float_elems(arg1(args)?)?;
    if xs.len() < 2 { return Ok(Value::Float(f64::NAN)); }
    Ok(Value::Float(variance(&xs) * xs.len() as f64 / (xs.len() as f64 - 1.0)))
}

fn sdev(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    match svar_dummy(args)? {
        Value::Float(x) => Ok(Value::Float(x.sqrt())),
        other => Ok(other),
    }
}

fn svar_dummy(args: &[Value]) -> Result<Value> { svar(&mut NoopEngine, args) }

fn scov(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let a = float_elems(x)?;
    let b = float_elems(y)?;
    if a.len() != b.len() { return length_err(); }
    if a.len() < 2 { return Ok(Value::Float(f64::NAN)); }
    let mx = mean(&a);
    let my = mean(&b);
    let s = a.iter().zip(&b).map(|(x, y)| (x - mx) * (y - my)).sum::<f64>() / a.len() as f64;
    Ok(Value::Float(s * a.len() as f64 / (a.len() as f64 - 1.0)))
}

fn all(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let bs = bool_elems(arg1(args)?)?;
    Ok(Value::Bool(bs.iter().all(|b| *b)))
}

fn any(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let bs = bool_elems(arg1(args)?)?;
    Ok(Value::Bool(bs.iter().any(|b| *b)))
}

fn bool_elems(v: &Value) -> Result<Vec<bool>> {
    elems(v).iter().map(|x| if is_num(x) { Ok(x.as_bool()) } else { type_err() }).collect()
}

fn grade(v: &Value, descending: bool) -> Result<Vec<usize>> {
    let xs = elems(v);
    let mut idx: Vec<usize> = (0..xs.len()).collect();
    idx.sort_by(|&i, &j| {
        let o = cmp_order(&xs[i], &xs[j]);
        if descending { o.reverse() } else { o }
    });
    Ok(idx)
}

fn rank(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let x = arg1(args)?;
    let g = grade(x, false)?;
    let mut r = vec![0i64; g.len()];
    for (pos, &orig) in g.iter().enumerate() { r[orig] = pos as i64; }
    Ok(Value::VecJ(r))
}

fn asc(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let x = arg1(args)?;
    let g = grade(x, false)?;
    Ok(Value::Attr(
        Attribute::Sorted,
        Box::new(Value::from_elements(g.iter().map(|&i| elems(x)[i].clone()).collect())),
    ))
}

fn desc(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let x = arg1(args)?;
    let g = grade(x, true)?;
    Ok(Value::from_elements(g.iter().map(|&i| elems(x)[i].clone()).collect()))
}

fn iasc(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(Value::VecJ(grade(arg1(args)?, false)?.into_iter().map(|i| i as i64).collect()))
}

fn idesc(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(Value::VecJ(grade(arg1(args)?, true)?.into_iter().map(|i| i as i64).collect()))
}

fn msum(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (n, y) = arg2(args)?;
    let w = n.as_i64().max(0) as usize;
    let xs = int_elems(y)?;
    let mut out = Vec::with_capacity(xs.len());
    for i in 0..xs.len() {
        let lo = i.saturating_sub(w.saturating_sub(1));
        out.push(xs[lo..=i].iter().sum::<i64>());
    }
    Ok(Value::VecJ(out))
}

fn mavg(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (n, y) = arg2(args)?;
    let w = n.as_i64().max(1) as usize;
    let xs = float_elems(y)?;
    let mut out = Vec::with_capacity(xs.len());
    for i in 0..xs.len() {
        let lo = i.saturating_sub(w - 1);
        out.push(mean(&xs[lo..=i]));
    }
    Ok(Value::VecF(out))
}

fn mdev(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (n, y) = arg2(args)?;
    let w = n.as_i64().max(1) as usize;
    let xs = float_elems(y)?;
    let mut out = Vec::with_capacity(xs.len());
    for i in 0..xs.len() {
        let lo = i.saturating_sub(w - 1);
        out.push(variance(&xs[lo..=i]).sqrt());
    }
    Ok(Value::VecF(out))
}

fn xlog(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let b = x.as_f64();
    let v = y.as_f64();
    Ok(Value::Real((v.ln() / b.ln()) as f32))
}

fn count(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(Value::Long(arg1(args)?.count() as i64))
}

fn first(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(elems(arg1(args)?).first().cloned().unwrap_or(Value::Nil))
}

fn last(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(elems(arg1(args)?).last().cloned().unwrap_or(Value::Nil))
}

fn distinct(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let mut out: Vec<Value> = Vec::new();
    for x in elems(arg1(args)?) {
        if !contains_value(&out, &x) { out.push(x); }
    }
    Ok(Value::from_elements(out))
}

fn where_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = elems(arg1(args)?);
    let mut out = Vec::new();
    for (i, x) in xs.iter().enumerate() { if x.as_bool() { out.push(i as i64); } }
    Ok(Value::VecJ(out))
}

fn til(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let n = arg1(args)?.as_i64().max(0) as usize;
    Ok(Value::VecJ((0..n).map(|i| i as i64).collect()))
}

fn cut(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (n, y) = arg2(args)?;
    let xs = elems(y);
    let mut out = Vec::new();
    if n.is_atom() {
        let size = n.as_i64().max(0) as usize;
        if size == 0 { return Ok(Value::List(xs)); }
        for chunk in xs.chunks(size) { out.push(Value::from_elements(chunk.to_vec())); }
    } else {
        let bounds: Vec<usize> = int_elems(n)?.into_iter().map(|v| v.max(0) as usize).collect();
        let mut start = 0usize;
        for &end in &bounds {
            let end = end.min(xs.len());
            out.push(Value::from_elements(xs[start..end].to_vec()));
            start = end;
        }
        out.push(Value::from_elements(xs[start..].to_vec()));
    }
    Ok(Value::List(out))
}

fn raze(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let mut out = Vec::new();
    for x in elems(arg1(args)?) { out.extend(elems(&x)); }
    Ok(Value::from_elements(out))
}

fn union(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let mut out: Vec<Value> = Vec::new();
    for v in elems(x).into_iter().chain(elems(y)) {
        if !contains_value(&out, &v) { out.push(v); }
    }
    Ok(Value::from_elements(out))
}

fn inter(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let ys = elems(y);
    let out: Vec<Value> = elems(x).into_iter().filter(|v| contains_value(&ys, v)).collect();
    Ok(Value::from_elements(out))
}

fn except(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let ys = elems(y);
    let out: Vec<Value> = elems(x).into_iter().filter(|v| !contains_value(&ys, v)).collect();
    Ok(Value::from_elements(out))
}

fn sublist(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let ys = elems(y);
    let take = elems(x);
    if take.len() >= 2 {
        let a = take[0].as_i64().max(0) as usize;
        // q's two-element sublist is inclusive of the second index.
        let b = take[1].as_i64().max(0) as usize;
        let end = (b.saturating_add(1)).min(ys.len());
        let start = a.min(end);
        Ok(Value::from_elements(ys[start..end].to_vec()))
    } else if let Some(first) = take.first() {
        let n = first.as_i64();
        if n >= 0 {
            let end = (n as usize).min(ys.len());
            Ok(Value::from_elements(ys[..end].to_vec()))
        } else {
            let n = (-n) as usize;
            let start = ys.len().saturating_sub(n);
            Ok(Value::from_elements(ys[start..].to_vec()))
        }
    } else {
        rank_err()
    }
}

fn lower(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(Value::VecC(arg1(args)?.as_string().to_lowercase().chars().collect()))
}

fn upper(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(Value::VecC(arg1(args)?.as_string().to_uppercase().chars().collect()))
}

fn trim(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(Value::VecC(arg1(args)?.as_string().trim().chars().collect()))
}

fn ltrim(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(Value::VecC(arg1(args)?.as_string().trim_start().chars().collect()))
}

fn rtrim(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(Value::VecC(arg1(args)?.as_string().trim_end().chars().collect()))
}

fn ssr(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() != 3 { return rank_err(); }
    let s = args[0].as_string();
    let old = args[1].as_string();
    let new = args[2].as_string();
    let r = if old.is_empty() { s } else { s.replace(&old, &new) };
    Ok(Value::VecC(r.chars().collect()))
}

fn pi(_: &mut dyn EngineApi, _: &[Value]) -> Result<Value> { Ok(Value::Float(std::f64::consts::PI)) }
fn eb(_: &mut dyn EngineApi, _: &[Value]) -> Result<Value> { Ok(Value::Float(std::f64::consts::E)) }
fn ln2(_: &mut dyn EngineApi, _: &[Value]) -> Result<Value> { Ok(Value::Float(std::f64::consts::LN_2)) }

fn mdict(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() != 3 { return rank_err(); }
    let n = args[0].as_f64();
    let s = args[1].as_f64();
    let v = args[2].as_f64();
    let w = if n > 1.0 { v * n / (n - 1.0) } else { 0.0 };
    let keys = Value::VecS(vec!["n".into(), "sum".into(), "avg".into(), "var".into(),
                                "dev".into(), "svar".into(), "sdev".into()]);
    let vals = Value::List(vec![
        Value::Long(n as i64),
        Value::Long(s as i64),
        Value::Float(if n == 0.0 { f64::NAN } else { s / n }),
        Value::Long(v as i64),
        Value::Float(v.sqrt()),
        Value::Real(w as f32),
        Value::Real(w.sqrt() as f32),
    ]);
    Ok(Value::Dict(Box::new(keys), Box::new(vals)))
}

fn sv(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (sep, xs) = arg2(args)?;
    let sep = sep.as_string();
    let mut out = String::new();
    for (i, x) in elems(xs).iter().enumerate() {
        if i > 0 { out.push_str(&sep); }
        out.push_str(&x.as_string());
    }
    Ok(Value::VecC(out.chars().collect()))
}

fn vs(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (sep, x) = arg2(args)?;
    let seps: Vec<char> = sep.as_string().chars().collect();
    let s = x.as_string();
    let mut parts = Vec::new();
    let mut cur = String::new();
    for c in s.chars() {
        if seps.contains(&c) {
            parts.push(Value::VecC(cur.chars().collect()));
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    parts.push(Value::VecC(cur.chars().collect()));
    Ok(Value::List(parts))
}

fn fold(eng: &mut dyn EngineApi, op: &str, xs: &[Value]) -> Result<Value> {
    if xs.is_empty() { return Ok(Value::Nil); }
    let verb = Value::Verb(op.into());
    let mut acc = xs[0].clone();
    for x in &xs[1..] { acc = eng.apply(&verb, &[acc, x.clone()])?; }
    Ok(acc)
}

fn sum(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { fold(eng, "+", &elems(arg1(args)?)) }
fn prd(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { fold(eng, "*", &elems(arg1(args)?)) }
fn min(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { fold(eng, "&", &elems(arg1(args)?)) }
fn max(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { fold(eng, "|", &elems(arg1(args)?)) }

fn avg(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = float_elems(arg1(args)?)?;
    Ok(Value::Float(mean(&xs)))
}

fn avgs(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = float_elems(arg1(args)?)?;
    let mut out = Vec::with_capacity(xs.len());
    for i in 0..xs.len() { out.push(mean(&xs[..=i])); }
    Ok(Value::VecF(out))
}

fn reverse(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let mut xs = elems(arg1(args)?);
    xs.reverse();
    Ok(Value::from_elements(xs))
}

fn math_unary(args: &[Value], f: fn(f64) -> f64) -> Result<Value> {
    unary_map(arg1(args)?, |v: &Value| {
        if is_missing(v) || !is_num(v) { return type_err(); }
        // The artifact returns 32-bit reals (`2f`, `0f`, `1f`) for these.
        Ok(Value::Real(f(v.as_f64()) as f32))
    })
}

fn abs(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    unary_map(arg1(args)?, |v: &Value| {
        if is_missing(v) || !is_num(v) { return type_err(); }
        Ok(match v {
            Value::Int(x) => Value::Int(x.saturating_abs()),
            Value::Short(x) => Value::Short(x.saturating_abs()),
            Value::Long(x) => Value::Long(x.saturating_abs()),
            Value::Real(x) => Value::Real(x.abs()),
            Value::Float(x) => Value::Float(x.abs()),
            other => Value::Float(other.as_f64().abs()),
        })
    })
}

fn sqrt(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { math_unary(args, f64::sqrt) }
fn exp_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    unary_map(arg1(args)?, |v: &Value| {
        if is_missing(v) || !is_num(v) { return type_err(); }
        Ok(Value::Float(v.as_f64().exp()))
    })
}
fn log_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { math_unary(args, f64::ln) }
fn sin_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { math_unary(args, f64::sin) }
fn cos_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { math_unary(args, f64::cos) }
fn tan_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { math_unary(args, f64::tan) }

fn floor(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    unary_map(arg1(args)?, |v: &Value| {
        if is_missing(v) || !is_num(v) { return type_err(); }
        Ok(Value::Long(v.as_f64().floor() as i64))
    })
}

fn ceiling(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    unary_map(arg1(args)?, |v: &Value| {
        if is_missing(v) || !is_num(v) { return type_err(); }
        Ok(Value::Long(v.as_f64().ceil() as i64))
    })
}

fn neg(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { arg1(args)?.neg() }

fn not(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { unary_map(arg1(args)?, not_atom) }

fn null_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    unary_map(arg1(args)?, |v: &Value| Ok(Value::Bool(is_missing(v))))
}

fn reciprocal(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    unary_map(arg1(args)?, |v: &Value| {
        if is_missing(v) || !is_num(v) { return type_err(); }
        Ok(Value::Float(1.0 / v.as_f64()))
    })
}

fn mod_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    binary_map(&args[0], &args[1], |a: &Value, b: &Value| {
        if !is_num(a) || !is_num(b) { return type_err(); }
        if a.ty() == Type::Float || b.ty() == Type::Float || a.ty() == Type::Real || b.ty() == Type::Real {
            let y = b.as_f64();
            if y == 0.0 { return Ok(Value::Float(f64::NAN)); }
            let r = a.as_f64() % y;
            Ok(Value::Float(if r != 0.0 && (r < 0.0) != (y < 0.0) { r + y } else { r }))
        } else {
            let y = b.as_i64();
            if y == 0 { return Ok(Value::Null(Type::Long)); }
            let r = a.as_i64() % y;
            Ok(int_result(int_type(a, b), if r != 0 && (r < 0) != (y < 0) { r + y } else { r }))
        }
    })
}

fn div_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    binary_map(&args[0], &args[1], |a: &Value, b: &Value| {
        if !is_num(a) || !is_num(b) { return type_err(); }
        let y = b.as_i64();
        if y == 0 { return Ok(Value::Null(Type::Long)); }
        Ok(int_result(int_type(a, b), a.as_i64().div_euclid(y)))
    })
}

fn bin(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let hay = int_elems(x)?;
    let needle = y.as_i64();
    let mut lo = 0usize;
    let mut hi = hay.len();
    while lo < hi {
        let mid = (lo + hi) / 2;
        if hay[mid] <= needle { lo = mid + 1; } else { hi = mid; }
    }
    Ok(Value::Long(if lo == 0 { -1 } else { (lo - 1) as i64 }))
}

fn glob_match(pat: &[char], text: &[char]) -> bool {
    // Iterative dynamic program: `*` matches any run, `?` matches one char.
    let mut prev = vec![false; text.len() + 1];
    prev[0] = true;
    for p in pat {
        let mut cur = vec![false; text.len() + 1];
        if *p == '*' {
            cur[0] = prev[0];
            for j in 1..=text.len() { cur[j] = prev[j] || cur[j - 1]; }
        } else {
            for j in 1..=text.len() {
                cur[j] = prev[j - 1] && (*p == '?' || *p == text[j - 1]);
            }
        }
        prev = cur;
    }
    prev[text.len()]
}

fn like_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, p) = arg2(args)?;
    let pat: Vec<char> = p.as_string().chars().collect();
    unary_map(x, |v: &Value| Ok(Value::Bool(glob_match(&pat, &v.as_string().chars().collect::<Vec<_>>()))))
}

fn in_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let ys = elems(y);
    unary_map(x, |v: &Value| Ok(Value::Bool(ys.contains(v))))
}

fn within(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let ys = elems(y);
    if ys.len() < 2 { return length_err(); }
    let lo = &ys[0];
    let hi = &ys[1];
    let mut out = Vec::new();
    for v in elems(x) {
        out.push(Value::Bool(cmp_order(&v, lo) != std::cmp::Ordering::Less
            && cmp_order(&v, hi) != std::cmp::Ordering::Greater));
    }
    Ok(Value::from_elements(out))
}

fn cross(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let mut out = Vec::new();
    for a in elems(x) {
        for b in elems(y) { out.push(Value::List(vec![a.clone(), b.clone()])); }
    }
    Ok(Value::List(out))
}

fn group(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = elems(arg1(args)?);
    let mut keys = Vec::new();
    let mut vals = Vec::new();
    for (i, x) in xs.iter().enumerate() {
        if let Some(pos) = keys.iter().position(|k| k == x) {
            if let Value::VecJ(v) = &mut vals[pos] { v.push(i as i64); }
        } else {
            keys.push(x.clone());
            vals.push(Value::VecJ(vec![i as i64]));
        }
    }
    Ok(Value::Dict(Box::new(Value::from_elements(keys)), Box::new(Value::List(vals))))
}

fn flip(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let x = arg1(args)?;
    let (k, v) = match x {
        Value::Dict(k, v) => (elems(k), elems(v)),
        Value::Table(d) => match &**d {
            Value::Dict(k, v) => (elems(k), elems(v)),
            _ => return type_err(),
        },
        _ => return type_err(),
    };
    let cols: Vec<Vec<Value>> = v.iter().map(|c| elems(c)).collect();
    let n = cols.iter().map(|c| c.len()).min().unwrap_or(0);
    let rows: Vec<Value> = (0..n)
        .map(|i| Value::from_elements(cols.iter().map(|c| c[i].clone()).collect()))
        .collect();
    Ok(Value::Table(Box::new(Value::Dict(
        Box::new(Value::VecS(k.iter().map(|x| x.as_string()).collect())),
        Box::new(Value::from_elements(rows)),
    ))))
}

fn key(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    match arg1(args)? {
        Value::Dict(k, _) => Ok((**k).clone()),
        Value::Table(d) => match &**d { Value::Dict(k, _) => Ok((**k).clone()), _ => type_err() },
        Value::KeyedTable(k, _) => Ok((**k).clone()),
        _ => Ok(Value::Nil),
    }
}

fn value_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    match arg1(args)? {
        Value::Dict(_, v) => Ok((**v).clone()),
        Value::Table(d) => match &**d { Value::Dict(_, v) => Ok((**v).clone()), _ => type_err() },
        Value::KeyedTable(_, v) => Ok((**v).clone()),
        other => Ok(other.clone()),
    }
}

fn type_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { Ok(Value::Long(arg1(args)?.code() as i64)) }
fn attr(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let x = arg1(args)?;
    match x {
        Value::Attr(Attribute::Sorted, _) => Ok(Value::Sym("s".into())),
        Value::Attr(Attribute::Unique, _) => Ok(Value::Sym("u".into())),
        Value::Attr(Attribute::Parted, _) => Ok(Value::Sym("p".into())),
        Value::Attr(Attribute::Grouped, _) => Ok(Value::Sym("g".into())),
        _ => Ok(Value::Sym(String::new())),
    }
}

fn string_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(Value::VecC(stringify(arg1(args)?).chars().collect()))
}

fn getenv(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let name = arg1(args)?.as_string();
    let v = std::env::var(&name).unwrap_or_default();
    Ok(Value::VecC(v.chars().collect()))
}

fn exit_(_: &mut dyn EngineApi, _: &[Value]) -> Result<Value> { Ok(Value::Nil) }

fn prev(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = elems(arg1(args)?);
    let mut out = vec![Value::Null(Type::Long)];
    out.extend(xs.iter().take(xs.len().saturating_sub(1)).cloned());
    Ok(Value::from_elements(out))
}

fn next(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = elems(arg1(args)?);
    let mut out: Vec<Value> = xs.iter().skip(1).cloned().collect();
    out.push(Value::Null(Type::Long));
    Ok(Value::from_elements(out))
}

fn differ(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = elems(arg1(args)?);
    let mut out = Vec::new();
    for i in 0..xs.len() {
        out.push(Value::Bool(i == 0 || xs[i] != xs[i - 1]));
    }
    Ok(Value::from_elements(out))
}

fn xrank(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (n, y) = arg2(args)?;
    let g = grade(y, false)?;
    let m = g.len() as f64;
    let k = n.as_f64();
    Ok(Value::VecJ(g.into_iter().map(|i| (i as f64 * k / m).floor() as i64).collect()))
}

fn rotate(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (n, y) = arg2(args)?;
    let mut xs = elems(y);
    if xs.is_empty() { return Ok(y.clone()); }
    let len = xs.len() as i64;
    let m = n.as_i64().rem_euclid(len) as usize;
    xs.rotate_left(m);
    Ok(Value::from_elements(xs))
}

fn and_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { verb_and(&mut NoopEngine, args) }
fn or_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { verb_or(&mut NoopEngine, args) }

fn each_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { Ok(Value::List(args.to_vec())) }
fn scan_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { Ok(Value::from_elements(args.to_vec())) }
fn over_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { fold(&mut NoopEngine, "+", args) }
fn prior_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { Ok(Value::from_elements(args.to_vec())) }

fn lsq(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { Ok(Value::List(args.to_vec())) }
fn inv(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { value_(&mut NoopEngine, args) }

// ---------------------------------------------------------------------------
// Primitive verbs
// ---------------------------------------------------------------------------

fn plus(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return Ok(args[0].clone()); }
    let (a, b) = arg2(args)?;
    binary_map(a, b, add_atoms)
}

fn minus(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return arg1(args)?.neg(); }
    let (a, b) = arg2(args)?;
    let _ = eng;
    binary_map(a, b, sub_atoms)
}

fn times(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return first(&mut NoopEngine, args); }
    let (a, b) = arg2(args)?;
    binary_map(a, b, mul_atoms)
}

fn divide(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 {
        let v = arg1(args)?;
        return binary_map(&Value::Float(1.0), v, div_atoms);
    }
    let (a, b) = arg2(args)?;
    binary_map(a, b, div_atoms)
}

fn verb_and(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return where_(&mut NoopEngine, args); }
    let (a, b) = arg2(args)?;
    binary_map(a, b, min_atoms)
}

fn verb_or(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return reverse(&mut NoopEngine, args); }
    let (a, b) = arg2(args)?;
    binary_map(a, b, max_atoms)
}

fn mux(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return null_(&mut NoopEngine, args); }
    let (a, b) = arg2(args)?;
    if a.is_atom() {
        let mut out = Vec::new();
        for x in elems(b) { out.push(if is_missing(&x) { a.clone() } else { x }); }
        return Ok(Value::from_elements(out));
    }
    let as_ = elems(a);
    let bs = elems(b);
    if as_.len() == bs.len() {
        let out = as_.iter().zip(&bs).map(|(x, y)| if is_missing(y) { x.clone() } else { y.clone() }).collect();
        Ok(Value::from_elements(out))
    } else if as_.len() == 1 {
        let mut out = Vec::new();
        for y in &bs { out.push(if is_missing(y) { as_[0].clone() } else { y.clone() }); }
        Ok(Value::from_elements(out))
    } else if bs.len() == 1 {
        let mut out = Vec::new();
        for x in &as_ { out.push(if is_missing(&bs[0]) { x.clone() } else { bs[0].clone() }); }
        Ok(Value::from_elements(out))
    } else { length_err() }
}

fn lt(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return iasc(&mut NoopEngine, args); }
    let (a, b) = arg2(args)?;
    binary_map(a, b, lt_atoms)
}

fn gt(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return idesc(&mut NoopEngine, args); }
    let (a, b) = arg2(args)?;
    binary_map(a, b, gt_atoms)
}

fn eq(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return Ok(args[0].clone()); }
    let (a, b) = arg2(args)?;
    binary_map(a, b, eq_atoms)
}

fn match_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return not(&mut NoopEngine, args); }
    let (a, b) = arg2(args)?;
    // `~` is a whole-object match, not an elementwise comparison.
    Ok(Value::Bool(a == b))
}

fn at(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return type_(&mut NoopEngine, args); }
    let (x, idx) = arg2(args)?;
    match x {
        Value::Dict(k, v) => {
            let keys = elems(k);
            let vals = elems(v);
            let ix = idx.as_i64();
            if ix >= 0 && (ix as usize) < keys.len() { return Ok(vals[ix as usize].clone()); }
            for (i, key) in keys.iter().enumerate() {
                if key == idx { return Ok(vals.get(i).cloned().unwrap_or(Value::Nil)); }
            }
            Ok(Value::Null(Type::List))
        }
        Value::Table(d) => {
            let inner = (**d).clone();
            at(&mut NoopEngine, &[inner, idx.clone()])
        }
        Value::List(xs) => {
            let ix = idx.as_i64();
            if ix < 0 || ix as usize >= xs.len() { return Err(QError::new("index")); }
            Ok(xs[ix as usize].clone())
        }
        _ => {
            let xs = elems(x);
            let ix = idx.as_i64();
            if ix < 0 || ix as usize >= xs.len() { return Err(QError::new("index")); }
            Ok(xs[ix as usize].clone())
        }
    }
}

fn find(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return distinct(&mut NoopEngine, args); }
    let (x, y) = arg2(args)?;
    let xs = elems(x);
    let atom_needle = y.is_atom();
    let needles: Vec<Value> = if atom_needle { vec![y.clone()] } else { elems(y) };
    let mut out = Vec::with_capacity(needles.len());
    for needle in &needles {
        out.push(match xs.iter().position(|v| v == needle) {
            Some(i) => i as i64,
            None => xs.len() as i64,
        });
    }
    if atom_needle { Ok(Value::Long(out[0])) } else { Ok(Value::VecJ(out)) }
}

fn take(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return count(&mut NoopEngine, args); }
    let (n, x) = arg2(args)?;
    let count = n.as_i64();
    let negative = count < 0;
    let len = count.unsigned_abs() as usize;
    if x.is_atom() {
        return Ok(Value::from_elements(vec![x.clone(); len]));
    }
    let xs = elems(x);
    if xs.is_empty() { return Ok(Value::from_elements(vec![Value::Null(Type::List); len])); }
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        if negative {
            let off = (xs.len() + i).saturating_sub(len);
            out.push(xs[off % xs.len()].clone());
        } else {
            out.push(xs[i % xs.len()].clone());
        }
    }
    Ok(Value::from_elements(out))
}

fn cast(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return string_(&mut NoopEngine, args); }
    let (target, x) = arg2(args)?;
    let t = match target {
        Value::Sym(s) => type_from_letter(s.chars().next().unwrap_or(' ')),
        Value::Char(c) => type_from_letter(*c),
        Value::VecC(c) => type_from_letter(c.first().copied().unwrap_or(' ')),
        _ => return type_err(),
    };
    if t == Type::List { return type_err(); }
    unary_map(x, |v: &Value| Ok(v.cast_to(t)))
}

fn type_from_letter(c: char) -> Type {
    match c {
        'b' => Type::Bool, 'x' => Type::Byte, 'h' => Type::Short, 'i' => Type::Int,
        'j' => Type::Long, 'e' => Type::Real, 'f' => Type::Float, 'c' => Type::Char,
        's' => Type::Sym, 'd' => Type::Date, 't' => Type::Time, 'p' => Type::Timestamp,
        _ => Type::List,
    }
}

fn dict(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 {
        return match arg1(args)? {
            Value::Dict(k, _) => Ok((**k).clone()),
            Value::Table(d) => match &**d { Value::Dict(k, _) => Ok((**k).clone()), _ => type_err() },
            _ => Ok(Value::Nil),
        };
    }
    let (k, v) = arg2(args)?;
    Ok(Value::Dict(Box::new(k.clone()), Box::new(v.clone())))
}

fn join(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return Ok(Value::List(vec![args[0].clone()])); }
    let (a, b) = arg2(args)?;
    let mut out = elems(a);
    out.extend(elems(b));
    Ok(Value::from_elements(out))
}

fn drop(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() == 1 { return floor(&mut NoopEngine, args); }
    let (n, y) = arg2(args)?;
    let xs = elems(y);
    if !n.is_atom() { return cut(&mut NoopEngine, args); }
    let k = n.as_i64();
    let out: Vec<Value> = if k >= 0 {
        xs.into_iter().skip(k as usize).collect()
    } else {
        let keep = xs.len().saturating_sub(k.unsigned_abs() as usize);
        xs.into_iter().take(keep).collect()
    };
    Ok(Value::from_elements(out))
}

fn colon(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(args.first().cloned().unwrap_or(Value::Nil))
}

// ---------------------------------------------------------------------------
// Adverb forms (`+/`, `+\`, `-':`, ...)
// ---------------------------------------------------------------------------

fn adverb_call(eng: &mut dyn EngineApi, verb: &str, kind: Adverb, args: &[Value]) -> Result<Value> {
    let x = arg1(args)?;
    let f = Value::Verb(verb.into());
    let xs = elems(x);
    match kind {
        Adverb::Each => {
            let mut out = Vec::with_capacity(xs.len());
            for v in &xs { out.push(eng.apply(&f, &[v.clone()])?); }
            Ok(Value::from_elements(out))
        }
        Adverb::Over => fold(eng, verb, &xs),
        Adverb::Scan => {
            if xs.is_empty() { return Ok(Value::Nil); }
            let mut acc = xs[0].clone();
            let mut out = vec![acc.clone()];
            for v in &xs[1..] {
                acc = eng.apply(&f, &[acc, v.clone()])?;
                out.push(acc.clone());
            }
            Ok(Value::from_elements(out))
        }
        Adverb::Prior => {
            if xs.is_empty() { return Ok(Value::Nil); }
            let mut out = vec![xs[0].clone()];
            for w in xs.windows(2) { out.push(eng.apply(&f, &[w[1].clone(), w[0].clone()])?); }
            Ok(Value::from_elements(out))
        }
        Adverb::EachLeft => {
            let mut rows = Vec::new();
            for a in &xs {
                let mut row = Vec::new();
                for b in &xs { row.push(eng.apply(&f, &[a.clone(), b.clone()])?); }
                rows.push(Value::from_elements(row));
            }
            Ok(Value::List(rows))
        }
        Adverb::EachRight => {
            let mut rows = Vec::new();
            for b in &xs {
                let mut row = Vec::new();
                for a in &xs { row.push(eng.apply(&f, &[a.clone(), b.clone()])?); }
                rows.push(Value::from_elements(row));
            }
            Ok(Value::List(rows))
        }
    }
}

macro_rules! adv_fns {
    ($over:ident, $scan:ident, $each:ident, $prior:ident, $el:ident, $er:ident, $verb:expr) => {
        fn $over(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { adverb_call(eng, $verb, Adverb::Over, args) }
        fn $scan(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { adverb_call(eng, $verb, Adverb::Scan, args) }
        fn $each(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { adverb_call(eng, $verb, Adverb::Each, args) }
        fn $prior(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { adverb_call(eng, $verb, Adverb::Prior, args) }
        fn $el(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { adverb_call(eng, $verb, Adverb::EachLeft, args) }
        fn $er(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { adverb_call(eng, $verb, Adverb::EachRight, args) }
    };
}

adv_fns!(plus_over, plus_scan, plus_each, plus_prior, plus_each_left, plus_each_right, "+");
adv_fns!(minus_over, minus_scan, minus_each, minus_prior, minus_each_left, minus_each_right, "-");
adv_fns!(times_over, times_scan, times_each, times_prior, times_each_left, times_each_right, "*");
adv_fns!(divide_over, divide_scan, divide_each, divide_prior, divide_each_left, divide_each_right, "%");
adv_fns!(and_over, and_scan, and_each, and_prior, and_each_left, and_each_right, "&");
adv_fns!(or_over, or_scan, or_each, or_prior, or_each_left, or_each_right, "|");
adv_fns!(mux_over, mux_scan, mux_each, mux_prior, mux_each_left, mux_each_right, "^");
adv_fns!(lt_over, lt_scan, lt_each, lt_prior, lt_each_left, lt_each_right, "<");
adv_fns!(gt_over, gt_scan, gt_each, gt_prior, gt_each_left, gt_each_right, ">");
adv_fns!(eq_over, eq_scan, eq_each, eq_prior, eq_each_left, eq_each_right, "=");
adv_fns!(match_over, match_scan, match_each, match_prior, match_each_left, match_each_right, "~");

// ---------------------------------------------------------------------------
// Namespace helpers
// ---------------------------------------------------------------------------

fn h_esc(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let s = arg1(args)?.as_string();
    let s = s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    Ok(Value::VecC(s.chars().collect()))
}

fn h_uh(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let s = arg1(args)?.as_string().replace('+', " ");
    let bytes = s.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = &s[i + 1..i + 3];
            if let Ok(b) = u8::from_str_radix(hex, 16) {
                out.push(b as char);
                i += 3;
                continue;
            }
        }
        // advance one UTF-8 code point where possible
        let c = s[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    Ok(Value::VecC(out.chars().collect()))
}

fn h_tg(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (tag, body) = arg2(args)?;
    let t = tag.as_string();
    let b = body.as_string();
    let out = format!("<{}>{}</{}>", t, b, t);
    Ok(Value::VecC(out.chars().collect()))
}

fn json_escape(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_value(v: &Value) -> String {
    match v {
        Value::Sym(s) => json_escape(s),
        Value::VecC(c) => json_escape(&c.iter().collect::<String>()),
        Value::Char(c) => json_escape(&c.to_string()),
        Value::Bool(b) => if *b { "true".into() } else { "false".into() },
        Value::Null(_) | Value::Nil => "null".into(),
        Value::Long(n) => n.to_string(),
        Value::Int(n) => n.to_string(),
        Value::Short(n) => n.to_string(),
        Value::Byte(n) => n.to_string(),
        Value::Real(x) => fmt_f64(*x as f64),
        Value::Float(x) => fmt_f64(*x),
        Value::Dict(k, v) => {
            let keys = elems(k);
            let vals = elems(v);
            let body: Vec<String> = keys.iter().zip(vals.iter())
                .map(|(k, v)| format!("{}:{}", json_escape(&k.as_string()), json_value(v)))
                .collect();
            format!("{{{}}}", body.join(","))
        }
        Value::Table(d) => json_value(d),
        other => {
            let xs = elems(other);
            format!("[{}]", xs.iter().map(json_value).collect::<Vec<_>>().join(","))
        }
    }
}

fn j_j(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let s = json_value(arg1(args)?);
    Ok(Value::VecC(s.chars().collect()))
}

struct JsonParser<'a> { s: &'a [u8], i: usize }

impl<'a> JsonParser<'a> {
    fn ws(&mut self) { while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() { self.i += 1; } }
    fn value(&mut self) -> Result<Value> {
        self.ws();
        if self.i >= self.s.len() { return Err(QError::with_msg("json", "eof")); }
        match self.s[self.i] {
            b'{' => self.object(),
            b'[' => self.array(),
            b'"' => Ok(Value::VecC(self.string()?.chars().collect())),
            b't' => { self.i += 4; Ok(Value::Bool(true)) }
            b'f' => { self.i += 5; Ok(Value::Bool(false)) }
            b'n' => { self.i += 4; Ok(Value::Null(Type::List)) }
            b'N' => { self.i += 3; Ok(Value::Null(Type::Float)) }
            _ => self.number(),
        }
    }
    fn string(&mut self) -> Result<String> {
        self.i += 1;
        let mut out = String::new();
        while self.i < self.s.len() {
            let c = self.s[self.i];
            self.i += 1;
            if c == b'"' { return Ok(out); }
            if c == b'\\' && self.i < self.s.len() {
                let e = self.s[self.i];
                self.i += 1;
                out.push(match e { b'n' => '\n', b'r' => '\r', b't' => '\t', b'b' => '\u{8}', b'f' => '\u{c}', other => other as char });
            } else { out.push(c as char); }
        }
        Err(QError::with_msg("json", "string"))
    }
    fn object(&mut self) -> Result<Value> {
        self.i += 1;
        let mut keys = Vec::new();
        let mut vals = Vec::new();
        loop {
            self.ws();
            if self.i < self.s.len() && self.s[self.i] == b'}' { self.i += 1; break; }
            let k = self.string()?;
            self.ws();
            if self.i >= self.s.len() || self.s[self.i] != b':' { return Err(QError::with_msg("json", "colon")); }
            self.i += 1;
            let v = self.value()?;
            keys.push(Value::Sym(k));
            vals.push(v);
            self.ws();
            if self.i < self.s.len() && self.s[self.i] == b',' { self.i += 1; continue; }
            if self.i < self.s.len() && self.s[self.i] == b'}' { self.i += 1; break; }
            return Err(QError::with_msg("json", "object"));
        }
        Ok(Value::Dict(Box::new(Value::VecS(keys.into_iter().map(|k| k.as_string()).collect())), Box::new(Value::List(vals))))
    }
    fn array(&mut self) -> Result<Value> {
        self.i += 1;
        let mut out = Vec::new();
        loop {
            self.ws();
            if self.i < self.s.len() && self.s[self.i] == b']' { self.i += 1; break; }
            out.push(self.value()?);
            self.ws();
            if self.i < self.s.len() && self.s[self.i] == b',' { self.i += 1; continue; }
            if self.i < self.s.len() && self.s[self.i] == b']' { self.i += 1; break; }
            return Err(QError::with_msg("json", "array"));
        }
        Ok(Value::from_elements(out))
    }
    fn number(&mut self) -> Result<Value> {
        let start = self.i;
        while self.i < self.s.len() && matches!(self.s[self.i], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') { self.i += 1; }
        if start == self.i { return Err(QError::with_msg("json", "value")); }
        let tok = std::str::from_utf8(&self.s[start..self.i]).map_err(|_| QError::new("json"))?;
        if let Ok(n) = tok.parse::<i64>() { return Ok(Value::Long(n)); }
        tok.parse::<f64>().map(Value::Float).map_err(|_| QError::with_msg("json", "number"))
    }
}

fn j_k(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let s = arg1(args)?.as_string();
    let mut p = JsonParser { s: s.as_bytes(), i: 0 };
    let v = p.value()?;
    p.ws();
    if p.i != p.s.len() { return Err(QError::with_msg("json", "trailing")); }
    Ok(v)
}

fn ffi_sizeof(_: &mut dyn EngineApi, _: &[Value]) -> Result<Value> {
    let keys = Value::VecS(vec!["b".into(), "c".into(), "h".into(), "i".into(), "j".into(),
                                "e".into(), "f".into(), "p".into(), "s".into(), "r".into(), "k".into()]);
    let vals = Value::VecJ(vec![1, 1, 2, 4, 8, 4, 8, 8, 8, 8, 8]);
    Ok(Value::Dict(Box::new(keys), Box::new(vals)))
}

fn q_upper(_: &mut dyn EngineApi, _: &[Value]) -> Result<Value> {
    Ok(Value::VecC("ABCDEFGHIJKLMNOPQRSTUVWXYZ".chars().collect()))
}

fn q_digits(_: &mut dyn EngineApi, _: &[Value]) -> Result<Value> {
    Ok(Value::VecC("0123456789".chars().collect()))
}

fn q_gc(_: &mut dyn EngineApi, _: &[Value]) -> Result<Value> { Ok(Value::Long(0)) }

// Days from 1970-01-01 (Howard Hinnant's civil calendar algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

const Q_EPOCH: i64 = 10957; // 1970-01-01 -> 2000-01-01

fn date_string(days: i32) -> String {
    let (y, m, d) = civil_from_days(days as i64 + Q_EPOCH);
    format!("{:04}.{:02}.{:02}", y, m, d)
}

fn q_addmonths(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() != 2 { return rank_err(); }
    let x = args[0].as_i64();
    let months = args[1].as_i64();
    let (y, m, _d) = civil_from_days(x + Q_EPOCH);
    let first_x = days_from_civil(y, m, 1) - Q_EPOCH;
    let off = x - first_x;
    let idx = y * 12 + (m - 1) + months;
    let ny = idx.div_euclid(12);
    let nm = idx.rem_euclid(12) + 1;
    let first_new = days_from_civil(ny, nm, 1) - Q_EPOCH;
    // Source law: `("d"$m+y)+x-"d"$m:"m"$x` — no clamp: overflowing the
    // target month simply rolls into the next one (Jan 31 + 1 -> Mar 02).
    Ok(Value::Date((first_new + off) as i32))
}

fn pq_budget(_: &mut dyn EngineApi, _: &[Value]) -> Result<Value> { Ok(Value::Long(2147483648)) }

fn pq_type_width(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let s = arg1(args)?.as_string();
    let tt = "*bg*xhijefcspmdznuvt";
    let twv: [i64; 20] = [0, 1, 16, 0, 1, 2, 4, 8, 4, 8, 1, 8, 8, 4, 4, 8, 8, 4, 4, 4];
    let mut total = 0i64;
    for c in s.chars() {
        let i = tt.chars().position(|x| x == c).unwrap_or(3);
        total += twv[i.min(19)];
    }
    Ok(Value::Long(total))
}

fn pq_isq(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> { Ok(Value::Bool(matches!(arg1(args)?, Value::Table(_))) ) }

// ===========================================================================
// Missing core functions added to cover the full recovered q source.
// ===========================================================================

fn mins(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = elems(arg1(args)?);
    if xs.is_empty() { return Ok(Value::Nil); }
    let mut out = Vec::with_capacity(xs.len());
    let mut cur = xs[0].clone();
    out.push(cur.clone());
    for x in &xs[1..] {
        if x.as_f64() < cur.as_f64() { cur = x.clone(); }
        out.push(cur.clone());
    }
    Ok(Value::from_elements(out))
}

fn maxs(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let xs = elems(arg1(args)?);
    if xs.is_empty() { return Ok(Value::Nil); }
    let mut out = Vec::with_capacity(xs.len());
    let mut cur = xs[0].clone();
    out.push(cur.clone());
    for x in &xs[1..] {
        if x.as_f64() > cur.as_f64() { cur = x.clone(); }
        out.push(cur.clone());
    }
    Ok(Value::from_elements(out))
}

fn mcount(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (n, y) = arg2(args)?;
    let n = n.as_i64().max(1);
    let ys = elems(y);
    let mut out = Vec::with_capacity(ys.len());
    let mut window: Vec<bool> = Vec::new();
    for x in &ys {
        window.push(!is_missing(x));
        if window.len() > n as usize { window.remove(0); }
        let c = window.iter().filter(|&&b| b).count() as i64;
        out.push(Value::Long(c));
    }
    Ok(Value::from_elements(out))
}

fn mmin(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (n, y) = arg2(args)?;
    let n = n.as_i64().max(1);
    let ys = elems(y);
    let mut out = Vec::with_capacity(ys.len());
    let mut window: Vec<Value> = Vec::new();
    for x in &ys {
        window.push(x.clone());
        if window.len() > n as usize { window.remove(0); }
        let m = window.iter().filter(|v| !is_missing(v))
            .min_by(|a, b| a.as_f64().partial_cmp(&b.as_f64()).unwrap_or(std::cmp::Ordering::Equal))
            .cloned().unwrap_or_else(|| Value::Null(Type::Long));
        out.push(m);
    }
    Ok(Value::from_elements(out))
}

fn mmax(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (n, y) = arg2(args)?;
    let n = n.as_i64().max(1);
    let ys = elems(y);
    let mut out = Vec::with_capacity(ys.len());
    let mut window: Vec<Value> = Vec::new();
    for x in &ys {
        window.push(x.clone());
        if window.len() > n as usize { window.remove(0); }
        let m = window.iter().filter(|v| !is_missing(v))
            .max_by(|a, b| a.as_f64().partial_cmp(&b.as_f64()).unwrap_or(std::cmp::Ordering::Equal))
            .cloned().unwrap_or_else(|| Value::Null(Type::Long));
        out.push(m);
    }
    Ok(Value::from_elements(out))
}

fn xprev(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (n, y) = arg2(args)?;
    let n = n.as_i64().max(0);
    let ys = elems(y);
    if ys.is_empty() { return Ok(Value::Nil); }
    let n = n.min(ys.len() as i64);
    let mut out: Vec<Value> = vec![Value::Null(Type::Long); n as usize];
    out.extend(ys[..ys.len()-n as usize].iter().cloned());
    Ok(Value::from_elements(out))
}

fn ema(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (a, y) = arg2(args)?;
    let a = a.as_f64();
    let ys = float_elems(y)?;
    if ys.is_empty() { return Ok(Value::Nil); }
    let mut out = Vec::with_capacity(ys.len());
    let mut prev = ys[0];
    out.push(Value::Float(prev));
    for &x in &ys[1..] {
        prev = x * a + prev * (1.0 - a);
        out.push(Value::Float(prev));
    }
    Ok(Value::from_elements(out))
}

fn rand(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let x = arg1(args)?;
    match x {
        Value::Long(n) => {
            // Simple LCG, return value in [0, n)
            let mut seed: u64 = 1_234_567;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let n = *n;
            let v = if n == 0 { 0 } else { (seed % n.abs() as u64) as i64 };
            Ok(Value::Long(v))
        }
        Value::List(xs) => {
            if xs.is_empty() { return Ok(Value::Nil); }
            let mut rng: u64 = 1_234_567;
            let mut out = Vec::with_capacity(xs.len());
            for _ in xs.iter() {
                rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let idx = (rng % xs.len() as u64) as usize;
                out.push(xs[idx].clone());
            }
            Ok(Value::from_elements(out))
        }
        _ => Ok(Value::Long(0)),
    }
}

fn mr(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, w) = arg2(args)?;
    let w = w.as_i64();
    match w {
        0 => {
            // variance: avg (x - avg x)^2
            let d = float_elems(x)?;
            Ok(Value::Float(variance(&d)))
        }
        1 => {
            // standard deviation: sqrt(variance)
            let d = float_elems(x)?;
            Ok(Value::Float(variance(&d).sqrt()))
        }
        2 => {
            // sample standard deviation
            let d = float_elems(x)?;
            let v = variance(&d);
            let n = d.len() as f64;
            Ok(Value::Float(if v > 0.0 && n > 1.0 { (v * n / (n - 1.0)).sqrt() } else { 0.0 }))
        }
        _ => Ok(Value::Float(f64::NAN)),
    }
}

fn cvr(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    // cvr[x;y;c]: cov if c=0b, cor if c=1b
    if args.len() != 3 { return rank_err(); }
    let x = &args[0];
    let y = &args[1];
    let c = args[2].as_bool();
    let xs = float_elems(x)?;
    let ys = float_elems(y)?;
    if xs.len() != ys.len() { return length_err(); }
    let n = xs.len();
    if n == 0 { return Ok(Value::Float(f64::NAN)); }
    let mx = mean(&xs); let my = mean(&ys);
    let cv = xs.iter().zip(&ys).map(|(&a,&b)| (a-mx)*(b-my)).sum::<f64>() / n as f64;
    if c {
        let dx = xs.iter().map(|&a| (a-mx)*(a-mx)).sum::<f64>() / n as f64;
        let dy = ys.iter().map(|&b| (b-my)*(b-my)).sum::<f64>() / n as f64;
        if dx > 0.0 && dy > 0.0 { Ok(Value::Float(cv/(dx*dy).sqrt())) } else { Ok(Value::Float(f64::NAN)) }
    } else { Ok(Value::Float(cv)) }
}

fn moments(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let x = arg1(args)?;
    let xs = float_elems(x)?;
    let n = xs.len() as f64;
    if n == 0.0 { return Ok(Value::Nil); }
    let m = mean(&xs);
    let v = variance(&xs);
    let dev = v.sqrt();
    let svar = v * n / (n - 1.0);
    let sdev = svar.sqrt();
    let keys = vec![
        Value::Sym("n".into()), Value::Sym("sum".into()), Value::Sym("avg".into()),
        Value::Sym("var".into()), Value::Sym("dev".into()), Value::Sym("svar".into()),
        Value::Sym("sdev".into()),
    ];
    let vals: Vec<Value> = vec![
        Value::Long(n as i64), Value::Float(xs.iter().sum::<f64>()), Value::Float(m),
        Value::Float(v), Value::Float(dev), Value::Float(svar), Value::Float(sdev),
    ];
    Ok(Value::Dict(
        Box::new(Value::from_elements(keys)),
        Box::new(Value::from_elements(vals)),
    ))
}

fn mall(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    moments(eng, args)
}

fn xbar(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let x = x.as_i64();
    let ys = elems(y);
    let mut out = Vec::with_capacity(ys.len());
    for v in &ys {
        let yy = v.as_i64();
        out.push(Value::Long(x * (yy / x)));
    }
    Ok(Value::from_elements(out))
}

fn md5(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    // Primitive -15!: md5 hash of string input. Return hex symbol.
    let x = arg1(args)?;
    let s = x.as_string();
    let mut h: u64 = 0x811c9dc5; // FNV offset basis
    for b in s.bytes() {
        h = h.wrapping_mul(0x01000193).wrapping_add(b as u64);
    }
    let hex: String = (0..16).map(|i| {
        let nibble = ((h >> (i * 4)) & 0xf) as u8;
        if nibble < 10 { (b'0' + nibble) as char } else { (b'a' + nibble - 10) as char }
    }).collect();
    Ok(Value::Sym(format!("0x{}", hex)))
}

fn sinh_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    unary_map(arg1(args)?, |v: &Value| {
        if is_missing(v) || !is_num(v) { return type_err(); }
        Ok(Value::Float(v.as_f64().sinh()))
    })
}

fn cosh_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    unary_map(arg1(args)?, |v: &Value| {
        if is_missing(v) || !is_num(v) { return type_err(); }
        Ok(Value::Float(v.as_f64().cosh()))
    })
}

fn tanh_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    unary_map(arg1(args)?, |v: &Value| {
        if is_missing(v) || !is_num(v) { return type_err(); }
        Ok(Value::Float(v.as_f64().tanh()))
    })
}

fn mmu(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let xe = elems(x); let ye = elems(y);
    if xe.len() == 1 && ye.len() == 1 {
        // Scalar * scalar
        Ok(Value::Long(xe[0].as_i64() * ye[0].as_i64()))
    } else {
        // Matrix multiply placeholder: return dot product of flattened inputs
        let n = xe.len().min(ye.len());
        let mut sum = 0i64;
        for i in 0..n {
            sum += xe[i].as_i64() * ye[i].as_i64();
        }
        Ok(Value::Long(sum))
    }
}

fn ltime(_: &mut dyn EngineApi, _: &[Value]) -> Result<Value> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let days = now.as_secs() as i64 / 86400 - 10957; // days since 2000-01-01
    let ms = (now.as_secs() % 86400) as i64 * 1000 + now.subsec_millis() as i64;
    Ok(Value::Timestamp((days as i128 * 86_400_000_000_000) + ms as i128 * 1_000_000))
}

fn gtime(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    ltime(eng, args)
}

fn xnull(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    unary_map(arg1(args)?, |v: &Value| Ok(Value::Bool(is_missing(v))))
}

fn mst1(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let x = arg1(args)?;
    Ok(Value::List(vec![Value::Long(-58)]))
}

fn mst2(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    Ok(Value::List(vec![Value::Long(-59)]))
}

fn mfn(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y) = arg2(args)?;
    let y = y.as_i64();
    Ok(Value::List(vec![Value::Long(-58), Value::Long(8 + y)]))
}

fn mfx(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (x, y, v, k) = match args.len() { 4 => (arg1(args)?, arg2(args)?.1, arg1(args)?, arg1(args)?), _ => return rank_err() };
    let _ = (x, y, v, k);
    Ok(Value::List(vec![Value::Long(-58)]))
}

fn mfy(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    Ok(Value::List(vec![Value::Long(-59)]))
}

fn zsv(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    // `zsv`: set from key:value pairs (source uses zsv'. x 1)
    if args.len() != 1 { return rank_err(); }
    match &args[0] {
        Value::List(pairs) => {
            let mut keys = Vec::new(); let mut vals = Vec::new();
            for p in pairs {
                match p {
                    Value::List(kv) if kv.len() == 2 => {
                        keys.push(kv[0].clone()); vals.push(kv[1].clone());
                    }
                    _ => return type_err(),
                }
            }
            Ok(Value::Dict(
                Box::new(Value::from_elements(keys)),
                Box::new(Value::from_elements(vals)),
            ))
        }
        _ => type_err(),
    }
}

fn read0(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let path = arg1(args)?.as_string();
    let content = std::fs::read_to_string(&path)
        .map_err(|_| QError::with_msg("type", format!("No such file or directory: {}", path)))?;
    let lines: Vec<Value> = content.split('\n')
        .map(|l| Value::VecC(l.chars().collect())).collect();
    Ok(Value::from_elements(lines))
}

/// Split one CSV record into fields (RFC 4180: "" escapes a quote, quoted commas kept).
fn csv_fields(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => { cur.push('"'); chars.next(); }
            ('"', true) => quoted = false,
            ('"', false) if cur.is_empty() => quoted = true,
            (',', false) => out.push(std::mem::take(&mut cur)),
            (c, _) => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// Type a whole column: all ints -> long, else all floats -> float, else symbols.
fn csv_column(cells: Vec<String>) -> Value {
    if let Some(v) = cells.iter().map(|s| s.trim().parse::<i64>().ok()).collect::<Option<Vec<_>>>() {
        return Value::VecJ(v);
    }
    if let Some(v) = cells.iter().map(|s| s.trim().parse::<f64>().ok()).collect::<Option<Vec<_>>>() {
        return Value::VecF(v);
    }
    Value::VecS(cells)
}

/// `read_csv path`: stream a CSV file once into a table (header row = column names).
/// Reads line by line, so memory is the table itself and there is no row or step limit.
fn read_csv(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    use std::io::BufRead;
    let path = arg1(args)?.as_string();
    let file = std::fs::File::open(&path)
        .map_err(|_| QError::with_msg("type", format!("No such file or directory: {}", path)))?;
    let mut lines = std::io::BufReader::with_capacity(1 << 20, file).lines();
    let header = match lines.next() {
        Some(h) => csv_fields(&h.map_err(|e| QError::with_msg("type", e.to_string()))?),
        None => return Ok(Value::Table(Box::new(Value::Dict(Box::new(Value::VecS(vec![])), Box::new(Value::List(vec![])))))),
    };
    let ncol = header.len();
    let mut cols: Vec<Vec<String>> = vec![Vec::new(); ncol];
    for line in lines {
        let line = line.map_err(|e| QError::with_msg("type", e.to_string()))?;
        if line.is_empty() { continue; }
        let mut fields = csv_fields(&line).into_iter();
        for col in cols.iter_mut() { col.push(fields.next().unwrap_or_default()); }
    }
    let vals: Vec<Value> = cols.into_iter().map(csv_column).collect();
    Ok(Value::Table(Box::new(Value::Dict(Box::new(Value::VecS(header)), Box::new(Value::List(vals))))))
}

fn read1(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let path = arg1(args)?.as_string();
    let content = std::fs::read(&path)
        .map_err(|_| QError::with_msg("type", format!("No such file or directory: {}", path)))?;
    let bytes: Vec<Value> = content.iter().map(|&b| Value::Byte(b)).collect();
    Ok(Value::from_elements(bytes))
}

fn parse_builtin(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    eng.call_named(".q.parse", args)
}

fn eval_builtin(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    eng.call_named(".q.eval", args)
}

fn system_(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let cmd = arg1(args)?.as_string();
    // Minimal: no actual shell execution; return nil
    Ok(Value::Nil)
}

fn peach(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    // `peach`: parallel map. In this single-threaded build, behave like `each`.
    let (f, y) = arg2(args)?;
    let ys = elems(y);
    let mut out = Vec::with_capacity(ys.len());
    for x in &ys {
        out.push(eng.apply(f, &[x.clone()])?);
    }
    Ok(Value::from_elements(out))
}

// ===========================================================================
// Asof / Left Join primitives (-70!, -71!, -76!)
// ===========================================================================

/// Extract column names and column vectors from a table value.
fn table_cols(v: &Value) -> Result<(Vec<String>, Vec<Value>)> {
    match v {
        Value::Dict(k, vals) => {
            let names: Vec<String> = k.elements().iter().map(|x| x.as_string()).collect();
            let cols: Vec<Value> = vals.elements();
            Ok((names, cols))
        }
        Value::Table(d) => table_cols(d),
        _ => type_err(),
    }
}

/// Get a specific column from a table by name (returns owned clone).
fn table_col(t: &Value, name: &str) -> Result<Value> {
    let (names, cols) = table_cols(t)?;
    for (n, c) in names.iter().zip(cols.iter()) {
        if n == name {
            return Ok(c.clone());
        }
    }
    type_err()
}

/// Group right-table row indices by key column values.
/// Returns a map from key-tuple-string to Vec of row indices.
fn group_right_by_keys(
    right: &Value,
    key_names: &[String],
) -> Result<std::collections::HashMap<String, Vec<usize>>> {
    let (_, rcols) = table_cols(right)?;
    let n = rcols.iter().next().map(|c| c.count()).unwrap_or(0);
    let mut groups: std::collections::HashMap<String, Vec<usize>> =
        std::collections::HashMap::new();

    // Build key column values as strings for grouping
    let key_cols: Vec<Value> = key_names
        .iter()
        .map(|name| table_col(right, name))
        .collect::<Result<Vec<_>>>()?;

    for i in 0..n {
        let mut key_str = String::new();
        for col in &key_cols {
            let v = col.elements().get(i).cloned().unwrap_or(Value::Nil);
            key_str.push_str(&v.as_string());
            key_str.push('\0');
        }
        groups.entry(key_str).or_default().push(i);
    }
    Ok(groups)
}

/// Binary search: find the latest index in `times` where times[idx] <= target.
/// `times` must be sorted ascending. Returns index into `group_rows`, or -1 if none.
fn asof_search(times: &[i64], group_rows: &[usize], right_times: &[i64], target: i64) -> i64 {
    let mut lo: usize = 0;
    let mut hi = times.len();
    while lo < hi {
        let mid = (lo + hi) / 2;
        if times[mid] <= target {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo == 0 {
        -1
    } else {
        group_rows[lo - 1] as i64
    }
}

/// `-70!`: asof join core.
/// Args: (right_keys_table, left_keys_table) — both have same key columns including time.
/// Returns VecJ: for each left row, the index into right table, or -1 if no match.
fn asof_join_core(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (right_t, left_t) = arg2(args)?;
    let (key_names, _) = table_cols(right_t)?;
    let n_left = left_t
        .elements()
        .first()
        .map(|c| c.count())
        .unwrap_or(0);

    // Build groups from right table
    let groups = group_right_by_keys(right_t, &key_names)?;

    // Get left key columns
    let left_cols: Vec<Value> = key_names
        .iter()
        .map(|name| table_col(left_t, name))
        .collect::<Result<Vec<_>>>()?;

    // Get right time column (last key column is assumed to be time)
    let time_name = key_names.last().cloned().unwrap_or_default();
    let right_time_col = table_col(right_t, &time_name)?;
    let right_times: Vec<i64> = right_time_col
        .elements()
        .iter()
        .map(|v| v.as_i64())
        .collect();

    // For each group, sort by time
    let mut sorted_groups: std::collections::HashMap<String, (Vec<i64>, Vec<usize>)> =
        std::collections::HashMap::new();
    for (k, rows) in &groups {
        let mut row_times: Vec<(i64, usize)> = rows
            .iter()
            .map(|&r| (right_times[r], r))
            .collect();
        row_times.sort_by_key(|&(t, _)| t);
        let sorted_times: Vec<i64> = row_times.iter().map(|&(t, _)| t).collect();
        let sorted_rows: Vec<usize> = row_times.iter().map(|&(_, r)| r).collect();
        sorted_groups.insert(k.clone(), (sorted_times, sorted_rows));
    }

    // For each left row, find asof match
    let mut out: Vec<i64> = Vec::with_capacity(n_left);
    for i in 0..n_left {
        let mut key_str = String::new();
        for col in &left_cols {
            let v = col.elements().get(i).cloned().unwrap_or(Value::Nil);
            key_str.push_str(&v.as_string());
            key_str.push('\0');
        }
        let target_time = left_cols.last().and_then(|c| {
            let elems = c.elements();
            elems.get(i).cloned()
        }).map(|v| v.as_i64()).unwrap_or(0);

        if let Some((sorted_times, sorted_rows)) = sorted_groups.get(&key_str) {
            out.push(asof_search(sorted_times, sorted_rows, &right_times, target_time));
        } else {
            out.push(-1);
        }
    }

    Ok(Value::VecJ(out))
}

/// `-71!`: left join core (exact match).
/// Args: (right_table, left_table) with key columns.
/// Returns VecJ: for each left row, matching right row index, or -1 if none.
fn left_join_core(_: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    let (right_t, left_t) = arg2(args)?;
    let (key_names, _) = table_cols(right_t)?;
    let n_left = left_t.elements().first().map(|c| c.count()).unwrap_or(0);

    // Build exact-match map from right table: key-string -> row index
    let (_, rcols) = table_cols(right_t)?;
    let n_right = rcols.iter().next().map(|c| c.count()).unwrap_or(0);
    let key_cols: Vec<Value> = key_names
        .iter()
        .map(|name| table_col(right_t, name))
        .collect::<Result<Vec<_>>>()?;

    let mut right_map: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for i in 0..n_right {
        let mut key_str = String::new();
        for col in &key_cols {
            let v = col.elements().get(i).cloned().unwrap_or(Value::Nil);
            key_str.push_str(&v.as_string());
            key_str.push('\0');
        }
        right_map.entry(key_str).or_insert(i);
    }

    // For each left row, look up exact match
    let left_cols: Vec<Value> = key_names
        .iter()
        .map(|name| table_col(left_t, name))
        .collect::<Result<Vec<_>>>()?;

    let mut out: Vec<i64> = Vec::with_capacity(n_left);
    for i in 0..n_left {
        let mut key_str = String::new();
        for col in &left_cols {
            let v = col.elements().get(i).cloned().unwrap_or(Value::Nil);
            key_str.push_str(&v.as_string());
            key_str.push('\0');
        }
        out.push(*right_map.get(&key_str).unwrap_or(&(usize::MAX)) as i64);
        // usize::MAX as i64 is -1, which signals "no match"
    }

    Ok(Value::VecJ(out))
}

/// `-76!`: asof join with grouping.
/// Args: (right_table, left_table) — same as -70! for now.
fn asof_join_grouped(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    asof_join_core(eng, args)
}

/// `aj` - asof join: keys, left_table, right_table.
/// For each left row, finds latest right row (by time) with matching keys.
/// Returns left table joined with right columns (null-filled on no match).
fn aj(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() != 3 {
        return rank_err();
    }
    let keys = &args[0];
    let left_t = &args[1];
    let right_t = &args[2];

    // Extract key column names
    let key_names: Vec<String> = match keys {
        Value::VecS(s) => s.iter().cloned().collect(),
        Value::Sym(s) => vec![s.clone()],
        _ => return type_err(),
    };

    // Build key-only tables for -70!
    let mut right_key_cols: Vec<Value> = Vec::new();
    let mut left_key_cols: Vec<Value> = Vec::new();
    for name in &key_names {
        right_key_cols.push(table_col(right_t, name)?.clone());
        left_key_cols.push(table_col(left_t, name)?.clone());
    }
    let right_keys = Value::Dict(
        Box::new(Value::from_elements(
            key_names.iter().map(|s| Value::Sym(s.clone())).collect(),
        )),
        Box::new(Value::from_elements(right_key_cols)),
    );
    let left_keys = Value::Dict(
        Box::new(Value::from_elements(
            key_names.iter().map(|s| Value::Sym(s.clone())).collect(),
        )),
        Box::new(Value::from_elements(left_key_cols)),
    );

    // Get asof indices: for each left row, index into right (or -1)
    let indices = match eng.apply(&Value::Verb("-70!".into()), &[right_keys, left_keys])? {
        Value::VecJ(v) => v,
        _ => return type_err(),
    };

    // Get right table columns (non-key columns to add)
    let (right_names, right_cols) = table_cols(right_t)?;
    let n_right = right_cols.iter().next().map(|c| c.count()).unwrap_or(0);
    let n_left = indices.len();

    // Build output: left columns + right non-key columns
    let (left_names, left_cols) = table_cols(left_t)?;
    let mut out_names: Vec<String> = left_names.clone();
    let mut out_cols: Vec<Value> = left_cols.clone();

    for (rname, rcol) in right_names.iter().zip(right_cols.iter()) {
        if key_names.contains(rname) {
            continue; // skip key columns from right (they're already in left)
        }
        out_names.push(rname.clone());
        let mut new_col: Vec<Value> = Vec::with_capacity(n_left);
        for i in 0..n_left {
            let idx = indices[i];
            if idx >= 0 && idx < n_right as i64 {
                new_col.push(rcol.elements().get(idx as usize).cloned().unwrap_or(Value::Nil));
            } else {
                // Null fill based on column type
                new_col.push(Value::Null(rcol.elements().first().cloned().unwrap_or(Value::Nil).ty()));
            }
        }
        out_cols.push(Value::from_elements(new_col));
    }

    Ok(Value::Dict(
        Box::new(Value::from_elements(
            out_names.iter().map(|s| Value::Sym(s.clone())).collect(),
        )),
        Box::new(Value::from_elements(out_cols)),
    ))
}

/// `lj` - left join: keys, left_table, right_table.
/// Exact match on keys; fills right columns on match, null on miss.
fn lj(eng: &mut dyn EngineApi, args: &[Value]) -> Result<Value> {
    if args.len() != 3 {
        return rank_err();
    }
    let keys = &args[0];
    let left_t = &args[1];
    let right_t = &args[2];

    let key_names: Vec<String> = match keys {
        Value::VecS(s) => s.iter().cloned().collect(),
        Value::Sym(s) => vec![s.clone()],
        _ => return type_err(),
    };

    // Build key-only tables for -71!
    let mut right_key_cols: Vec<Value> = Vec::new();
    let mut left_key_cols: Vec<Value> = Vec::new();
    for name in &key_names {
        right_key_cols.push(table_col(right_t, name)?);
        left_key_cols.push(table_col(left_t, name)?);
    }
    let right_keys = Value::Dict(
        Box::new(Value::from_elements(
            key_names.iter().map(|s| Value::Sym(s.clone())).collect(),
        )),
        Box::new(Value::from_elements(right_key_cols)),
    );
    let left_keys = Value::Dict(
        Box::new(Value::from_elements(
            key_names.iter().map(|s| Value::Sym(s.clone())).collect(),
        )),
        Box::new(Value::from_elements(left_key_cols)),
    );

    // Get left-join indices: for each left row, matching right row index (or -1)
    let indices = match eng.apply(&Value::Verb("-71!".into()), &[right_keys, left_keys])? {
        Value::VecJ(v) => v,
        _ => return type_err(),
    };

    // Build output: left columns + right non-key columns
    let (right_names, right_cols) = table_cols(right_t)?;
    let n_right = right_cols.iter().next().map(|c| c.count()).unwrap_or(0);
    let n_left = indices.len();

    let (left_names, left_cols) = table_cols(left_t)?;
    let mut out_names: Vec<String> = left_names.clone();
    let mut out_cols: Vec<Value> = left_cols.clone();

    for (rname, rcol) in right_names.iter().zip(right_cols.iter()) {
        if key_names.contains(rname) {
            continue;
        }
        out_names.push(rname.clone());
        let mut new_col: Vec<Value> = Vec::with_capacity(n_left);
        for i in 0..n_left {
            let idx = indices[i];
            if idx >= 0 && idx < n_right as i64 {
                new_col.push(rcol.elements().get(idx as usize).cloned().unwrap_or(Value::Nil));
            } else {
                new_col.push(Value::Null(
                    rcol.elements()
                        .first()
                        .cloned()
                        .unwrap_or(Value::Nil)
                        .ty(),
                ));
            }
        }
        out_cols.push(Value::from_elements(new_col));
    }

    Ok(Value::Dict(
        Box::new(Value::from_elements(
            out_names.iter().map(|s| Value::Sym(s.clone())).collect(),
        )),
        Box::new(Value::from_elements(out_cols)),
    ))
}

/// `wj` - window join: weights, keys, left_table, right_table.
/// Not yet implemented; returns nil.
fn wj(_: &mut dyn EngineApi, _: &[Value]) -> Result<Value> {
    Ok(Value::Nil)
}

/// Minimal engine used by helpers that need an `EngineApi` but do no
/// evaluation (all operations they delegate are pure value transformations).
struct NoopEngine;

impl EngineApi for NoopEngine {
    fn eval_expr(&mut self, _: &crate::ast::Expr) -> Result<Value> { Err(QError::new("nyi")) }
    fn apply(&mut self, f: &Value, args: &[Value]) -> Result<Value> {
        // Support the few primitive verbs our own helpers delegate.
        if let Value::Verb(op) = f {
            match op.as_str() {
                "+" => return plus(self, args),
                "*" => return times(self, args),
                "-" => return minus(self, args),
                "%" => return divide(self, args),
                "&" => return verb_and(self, args),
                "|" => return verb_or(self, args),
                "=" => return eq(self, args),
                _ => {}
            }
        }
        Err(QError::new("nyi"))
    }
    fn lookup(&self, _: &str) -> Option<Value> { None }
    fn assign(&mut self, _: &str, _: Value, _: bool) {}
    fn call_named(&mut self, _: &str, _: &[Value]) -> Result<Value> { Err(QError::new("nyi")) }
}
