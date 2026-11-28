//! Datalog query execution, semi-naive rule evaluation, aggregation, built-ins, and `PreparedQuery`.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

use dtlv_codec::{
    EntityId, Value, decode_ave_entity, decode_value, encode_av_prefix, encode_ea_prefix,
    encode_eav_key,
};
use dtlv_kv::ReadTxn;
use dtlv_search::Query as FtsQuery;

use crate::magic;
use crate::parser::{
    self, AggOp, Clause, CmpOp, ExprTerm, FindElem, FindSpec, FnOut, FtsArg, InBinding, OrderKey,
    ParseError, ParsedQuery, QueryInput, RuleDef, parse_query_inputs, parse_query_template,
    parse_rules,
};
use crate::{Conn, DatalogError, PullSelector, PullValue};

pub type QueryFn = Box<dyn Fn(&[Value]) -> Result<Option<Value>, DatalogError>>;

#[derive(Debug, Clone, PartialEq)]
pub enum QueryResult {
    Rel(Vec<Vec<Value>>),
    Scalar(Option<Value>),
    Coll(Vec<Value>),
    Tuple(Option<Vec<Value>>),
    Maps(Vec<BTreeMap<String, Value>>),
    PulledColl(Vec<BTreeMap<String, PullValue>>),
}

#[derive(Debug, Clone)]
pub enum Term {
    Var(String),
    Val(Value),
    Entity(EntityId),
}

#[derive(Debug, Clone)]
pub enum Pattern {
    Datom(Term, String, Term),
    Fulltext(String, String), // (query_text, entity_var)
}

#[derive(Debug, Clone)]
pub enum Pred {
    Le(String, String),
    Lt(String, String),
    Ge(String, String),
    Gt(String, String),
}

#[derive(Debug, Clone)]
pub struct Query {
    pub find: Vec<String>,
    pub patterns: Vec<Pattern>,
    pub preds: Vec<Pred>,
}

pub struct PreparedQuery<'conn> {
    conn: &'conn Conn,
    parsed: ParsedQuery,
    rule_map: HashMap<String, Vec<RuleDef>>,
}

impl<'conn> PreparedQuery<'conn> {
    pub fn execute(
        &self,
        rtxn: &ReadTxn<'_>,
        inputs: &[Value],
    ) -> Result<QueryResult, DatalogError> {
        let typed: Vec<QueryInput> = inputs.iter().cloned().map(QueryInput::Scalar).collect();
        self.execute_inputs(rtxn, &typed)
    }

    pub fn execute_inputs(
        &self,
        rtxn: &ReadTxn<'_>,
        inputs: &[QueryInput],
    ) -> Result<QueryResult, DatalogError> {
        let seed = seed_envs(&self.parsed.in_bindings, inputs)?;
        let (rule_tables, clauses) = if self.rule_map.is_empty() {
            (HashMap::new(), Cow::Borrowed(&self.parsed.clauses[..]))
        } else {
            // Scalar :in values become constants in top-level rule calls, so the magic-set rewrite can apply.
            // shortcut: rewrites per execution (no per-adornment cache); rewriting is linear in rules, cache if profiling shows it.
            let consts: HashMap<&str, &Value> = self
                .parsed
                .in_bindings
                .iter()
                .zip(inputs)
                .filter_map(|(b, i)| match (b, i) {
                    (InBinding::Scalar(v), QueryInput::Scalar(x)) => Some((v.as_str(), x)),
                    _ => None,
                })
                .collect();
            let mut rewritten = self.parsed.clauses.clone();
            for clause in rewritten.iter_mut() {
                if let Clause::RuleCall(_, args) = clause {
                    for arg in args.iter_mut() {
                        let ExprTerm::Var(v) = arg else { continue };
                        if let Some(x) = consts.get(v.as_str()) {
                            *arg = ExprTerm::Val((*x).clone());
                        }
                    }
                }
            }
            let (eval_rules, clauses) = self.conn.demand_rules(&self.rule_map, rewritten);
            let rule_tables = if eval_rules.is_empty() {
                HashMap::new()
            } else {
                self.conn.eval_all_rules(rtxn, &eval_rules)?
            };
            (rule_tables, Cow::Owned(clauses))
        };
        let envs = self.conn.eval_clauses(rtxn, &clauses, seed, &rule_tables)?;
        self.conn.finalize_query_result(rtxn, &self.parsed, envs)
    }
}

impl Conn {
    pub fn prepare_query(
        &self,
        query_str: &str,
        rules_str: &str,
    ) -> Result<PreparedQuery<'_>, DatalogError> {
        // Parse template with dummy placeholders for :in args and plan clause order statically
        // (avoids opening a nested LMDB ReadTxn if the caller already holds one).
        let mut parsed_tmp = parse_query_template(query_str)?;
        let bound: HashSet<String> = parsed_tmp.in_vars.iter().cloned().collect();
        parsed_tmp.clauses =
            self.plan_clauses_static(&bound, std::mem::take(&mut parsed_tmp.clauses))?;
        let rules = parse_rules(rules_str)?;
        let mut rule_map: HashMap<String, Vec<RuleDef>> = HashMap::new();
        for r in rules {
            rule_map.entry(r.name.clone()).or_default().push(r);
        }
        Ok(PreparedQuery {
            conn: self,
            parsed: parsed_tmp,
            rule_map,
        })
    }

    /// Registers a function callable from query clauses by name, e.g. `[(double ?n) ?d]`.
    /// Unknown names are reported when the clause is evaluated, since the parser does not see the registry.
    pub fn register_query_fn<F>(&mut self, name: &str, f: F)
    where
        F: Fn(&[Value]) -> Result<Option<Value>, DatalogError> + 'static,
    {
        self.query_fns.insert(name.to_owned(), Box::new(f));
    }

    /// Execute a structured Datalog `Query` using the cost-based planner and `eval_clauses` engine.
    pub fn q(&self, rtxn: &ReadTxn<'_>, query: &Query) -> Result<Vec<Vec<Value>>, DatalogError> {
        let mut clauses = Vec::with_capacity(query.patterns.len() + query.preds.len());
        let to_expr = |t: &Term| match t {
            Term::Var(v) => ExprTerm::Var(v.clone()),
            Term::Val(v) => ExprTerm::Val(v.clone()),
            Term::Entity(id) => ExprTerm::Val(Value::Ref(*id)),
        };
        for pat in &query.patterns {
            match pat {
                Pattern::Datom(e, attr, v) => {
                    clauses.push(Clause::Datom(to_expr(e), attr.clone(), to_expr(v)))
                }
                Pattern::Fulltext(q_str, e_var) => {
                    clauses.push(Clause::Fulltext(
                        FtsArg::Static(FtsQuery::Text(q_str.clone())),
                        e_var.clone(),
                    ));
                }
            }
        }
        for pred in &query.preds {
            let (op, a, b) = match pred {
                Pred::Le(a, b) => (CmpOp::Le, a, b),
                Pred::Lt(a, b) => (CmpOp::Lt, a, b),
                Pred::Ge(a, b) => (CmpOp::Ge, a, b),
                Pred::Gt(a, b) => (CmpOp::Gt, a, b),
            };
            clauses.push(Clause::Pred(
                op,
                ExprTerm::Var(a.clone()),
                ExprTerm::Var(b.clone()),
            ));
        }
        let planned = self.plan_clauses(rtxn, &HashSet::new(), clauses)?;
        let envs = self.eval_clauses(rtxn, &planned, vec![HashMap::new()], &HashMap::new())?;

        let mut rows = Vec::with_capacity(envs.len());
        for env in envs {
            let mut row = Vec::with_capacity(query.find.len());
            for var in &query.find {
                let v = env
                    .get(var)
                    .ok_or_else(|| DatalogError::UnboundVar(var.clone()))?
                    .clone();
                row.push(v);
            }
            rows.push(row);
        }
        Ok(rows)
    }

    /// Execute an EDN Datalog query string (e.g. `"[:find ?isin :in $ ?t :where [?e :sec/ticker ?t] [?e :sec/isin ?isin]]"`).
    pub fn q_str(
        &self,
        rtxn: &ReadTxn<'_>,
        query_str: &str,
        inputs: &[Value],
    ) -> Result<QueryResult, DatalogError> {
        self.q_str_with_rules(rtxn, query_str, inputs, "[]")
    }

    /// Execute an EDN Datalog query string with EDN rule definitions (supports recursive rules, `or`, `not`, aggregates).
    pub fn q_str_with_rules(
        &self,
        rtxn: &ReadTxn<'_>,
        query_str: &str,
        inputs: &[Value],
        rules_str: &str,
    ) -> Result<QueryResult, DatalogError> {
        let typed: Vec<QueryInput> = inputs.iter().cloned().map(QueryInput::Scalar).collect();
        self.q_str_inputs(rtxn, query_str, &typed, rules_str)
    }

    /// Like `q_str_with_rules`, but each `:in` input may be a scalar, collection, tuple, or relation.
    pub fn q_str_inputs(
        &self,
        rtxn: &ReadTxn<'_>,
        query_str: &str,
        inputs: &[QueryInput],
        rules_str: &str,
    ) -> Result<QueryResult, DatalogError> {
        let mut parsed = parse_query_inputs(query_str, inputs)?;
        let seed = seed_envs(&parsed.in_bindings, inputs)?;
        let bound: HashSet<String> = parsed.in_vars.iter().cloned().collect();
        parsed.clauses = self.plan_clauses(rtxn, &bound, std::mem::take(&mut parsed.clauses))?;
        let rules = parse_rules(rules_str)?;
        let mut rule_map: HashMap<String, Vec<RuleDef>> = HashMap::new();
        for r in rules {
            rule_map.entry(r.name.clone()).or_default().push(r);
        }
        let (eval_rules, clauses) =
            self.demand_rules(&rule_map, std::mem::take(&mut parsed.clauses));
        parsed.clauses = clauses;
        let rule_tables = if eval_rules.is_empty() {
            HashMap::new()
        } else {
            self.eval_all_rules(rtxn, &eval_rules)?
        };

        let envs = self.eval_clauses(rtxn, &parsed.clauses, seed, &rule_tables)?;
        self.finalize_query_result(rtxn, &parsed, envs)
    }

    /// Magic-set rewriting of the query's rule calls. Each call with a constant argument is replaced by a call to
    /// its rewritten, demand-driven rules. Returns the rules to evaluate (rewritten rules plus the original rules
    /// the remaining calls reach) and the rewritten clauses.
    fn demand_rules(
        &self,
        rule_map: &HashMap<String, Vec<RuleDef>>,
        clauses: Vec<Clause>,
    ) -> (HashMap<String, Vec<RuleDef>>, Vec<Clause>) {
        if rule_map.is_empty() {
            return (HashMap::new(), clauses);
        }
        let mut rewritten_rules: HashMap<String, Vec<RuleDef>> = HashMap::new();
        let mut clauses = clauses;
        let mut remaining: HashSet<String> = HashSet::new();
        for clause in clauses.iter_mut() {
            if let Clause::RuleCall(p, args) = clause {
                match magic::rewrite(rule_map, p, args) {
                    Some(rw) => {
                        for (name, defs) in rw.rules {
                            rewritten_rules.entry(name).or_default().extend(defs);
                        }
                        *p = rw.goal;
                    }
                    None => {
                        remaining.insert(p.clone());
                    }
                }
            } else {
                magic::called_rules(std::slice::from_ref(&*clause), &mut remaining);
            }
        }
        // Original rules are needed only when a call was not rewritten, or when a rewritten rule still calls one
        // (rewriting declined for it). Rewritten bodies name adorned rules, so they add no originals of their own.
        let mut needed = magic::reachable(rule_map, remaining);
        let mut eval: HashMap<String, Vec<RuleDef>> = HashMap::new();
        for name in needed.drain() {
            if let Some(defs) = rule_map.get(&name) {
                eval.insert(name, defs.clone());
            }
        }
        for (name, defs) in rewritten_rules {
            eval.insert(name, defs);
        }
        (eval, clauses)
    }

    /// Runs a nested query on its own bindings and returns its rows.
    fn run_nested(
        &self,
        rtxn: &ReadTxn<'_>,
        query: &ParsedQuery,
        inputs: Vec<QueryInput>,
        rule_tables: &HashMap<String, Vec<Vec<Value>>>,
    ) -> Result<Vec<Vec<Value>>, DatalogError> {
        let seed = seed_envs(&query.in_bindings, &inputs)?;
        let bound: HashSet<String> = query.in_vars.iter().cloned().collect();
        let planned = self.plan_clauses(rtxn, &bound, query.clauses.clone())?;
        let envs = self.eval_clauses(rtxn, &planned, seed, rule_tables)?;
        Ok(match self.finalize_query_result(rtxn, query, envs)? {
            QueryResult::Rel(rows) => rows,
            QueryResult::Coll(vals) => vals.into_iter().map(|v| vec![v]).collect(),
            QueryResult::Scalar(v) => v.into_iter().map(|v| vec![v]).collect(),
            QueryResult::Tuple(t) => t.into_iter().collect(),
            QueryResult::Maps(_) | QueryResult::PulledColl(_) => {
                return Err(DatalogError::Function(
                    "nested queries must return plain values".into(),
                ));
            }
        })
    }

    fn finalize_query_result(
        &self,
        rtxn: &ReadTxn<'_>,
        parsed: &ParsedQuery,
        mut envs: Vec<HashMap<String, Value>>,
    ) -> Result<QueryResult, DatalogError> {
        let has_agg = parsed.find.iter().any(|e| matches!(e, FindElem::Agg(_, _)));

        if has_agg {
            // Set semantics: aggregate over the distinct bindings of the find and :with variables, so
            // duplicate derivations (e.g. through `or`) do not inflate counts.
            let proj: Vec<&str> = parsed
                .find
                .iter()
                .map(|e| match e {
                    FindElem::Var(v) | FindElem::Pull(v, _) | FindElem::Agg(_, v) => v.as_str(),
                })
                .chain(parsed.with_vars.iter().map(|v| v.as_str()))
                .collect();
            let mut seen: HashSet<Vec<Option<Vec<u8>>>> = HashSet::new();
            let distinct: Vec<HashMap<String, Value>> = envs
                .into_iter()
                .filter(|env| {
                    let key = proj
                        .iter()
                        .map(|v| env.get(*v).map(encoded_value_key))
                        .collect();
                    seen.insert(key)
                })
                .collect();

            let mut rows = aggregate_envs(&distinct, &parsed.find)?;

            // :order-by names a find variable or a column index; the aggregated rows are sorted by it.
            if !parsed.order_by.is_empty() {
                let keys: Vec<(usize, bool)> = parsed
                    .order_by
                    .iter()
                    .filter_map(|spec| {
                        let col = match &spec.key {
                            OrderKey::Col(i) => Some(*i),
                            OrderKey::Var(v) => parsed
                                .find
                                .iter()
                                .position(|e| matches!(e, FindElem::Var(x) | FindElem::Pull(x, _) if x == v))
                                .or_else(|| {
                                    parsed
                                        .find
                                        .iter()
                                        .position(|e| matches!(e, FindElem::Agg(_, x) if x == v))
                                }),
                        };
                        col.filter(|c| *c < parsed.find.len()).map(|c| (c, spec.desc))
                    })
                    .collect();
                rows.sort_by(|a, b| {
                    for &(c, desc) in &keys {
                        if let (Some(va), Some(vb)) = (a.get(c), b.get(c))
                            && let Some(ord) = cmp_vals(va, vb)
                            && ord != std::cmp::Ordering::Equal
                        {
                            return if desc { ord.reverse() } else { ord };
                        }
                    }
                    std::cmp::Ordering::Equal
                });
            }
            let start = parsed.offset.unwrap_or(0).max(0) as usize;
            let rows: Vec<Vec<Value>> = match parsed.limit {
                Some(lim) if lim >= 0 => rows.into_iter().skip(start).take(lim as usize).collect(),
                _ => rows.into_iter().skip(start).collect(),
            };
            // :keys shapes aggregate rows the same way as plain rows.
            if let Some(keys) = &parsed.return_keys {
                let maps = rows
                    .into_iter()
                    .map(|r| keys.iter().cloned().zip(r).collect::<BTreeMap<_, _>>())
                    .collect();
                return Ok(QueryResult::Maps(maps));
            }
            return Ok(match parsed.find_spec {
                FindSpec::Rel => QueryResult::Rel(rows),
                FindSpec::Scalar => {
                    QueryResult::Scalar(rows.into_iter().next().and_then(|r| r.into_iter().next()))
                }
                FindSpec::Coll => QueryResult::Coll(
                    rows.into_iter()
                        .filter_map(|r| r.into_iter().next())
                        .collect(),
                ),
                FindSpec::Tuple => QueryResult::Tuple(rows.into_iter().next()),
            });
        }

        // Apply :order-by before :offset/:limit and projection (upstream order_test parity)
        if !parsed.order_by.is_empty() {
            envs.sort_by(|a, b| {
                for spec in &parsed.order_by {
                    let var_name = match &spec.key {
                        OrderKey::Var(v) => Some(v.as_str()),
                        OrderKey::Col(idx) => parsed.find.get(*idx).map(|fe| match fe {
                            FindElem::Var(v) => v.as_str(),
                            FindElem::Pull(v, _) => v.as_str(),
                            FindElem::Agg(_, v) => v.as_str(),
                        }),
                    };
                    if let Some(vn) = var_name
                        && let (Some(va), Some(vb)) = (a.get(vn), b.get(vn))
                        && let Some(ord) = cmp_vals(va, vb)
                        && ord != std::cmp::Ordering::Equal
                    {
                        return if spec.desc { ord.reverse() } else { ord };
                    }
                }
                std::cmp::Ordering::Equal
            });
        }

        // Set semantics on the projected key, applied after :order-by so the sort order of
        // the first occurrence is kept. Offset and limit count distinct rows, and the scan
        // stops once the page is full, so a limited query does not format every match.
        // Pull elements key on their entity var so each pulled entity stays distinct.
        let start = parsed.offset.unwrap_or(0).max(0) as usize;
        let limit = match parsed.limit {
            Some(lim) if lim >= 0 => Some(lim as usize),
            _ => None,
        };
        let mut seen: HashSet<Vec<Option<Vec<u8>>>> = HashSet::new();
        let mut envs_slice: Vec<HashMap<String, Value>> = Vec::new();
        for env in envs {
            let key: Vec<Option<Vec<u8>>> = parsed
                .find
                .iter()
                .map(|elem| match elem {
                    FindElem::Var(v) | FindElem::Pull(v, _) => env.get(v).map(encoded_value_key),
                    FindElem::Agg(_, _) => None,
                })
                .collect();
            if !seen.insert(key) {
                continue;
            }
            if seen.len() <= start {
                continue;
            }
            if limit.is_some_and(|lim| envs_slice.len() >= lim) {
                break;
            }
            envs_slice.push(env);
        }

        // Handle (pull ?e [...]) inside :find [[(pull ?e [...]) ...]]
        if parsed.find.len() == 1
            && let FindElem::Pull(var, attrs) = &parsed.find[0]
        {
            let selectors: Vec<PullSelector> = attrs
                .iter()
                .map(|a| {
                    if a == "*" {
                        PullSelector::All
                    } else {
                        PullSelector::Attr(a.clone())
                    }
                })
                .collect();
            let mut pulled = Vec::with_capacity(envs_slice.len());
            for env in &envs_slice {
                let eid = env
                    .get(var)
                    .and_then(|v| v.as_ref())
                    .ok_or_else(|| DatalogError::UnboundVar(var.clone()))?;
                pulled.push(self.pull_pattern(rtxn, eid, &selectors)?);
            }
            return Ok(QueryResult::PulledColl(pulled));
        }

        let mut rows = Vec::with_capacity(envs_slice.len());
        for env in &envs_slice {
            let mut row = Vec::with_capacity(parsed.find.len());
            for elem in &parsed.find {
                if let FindElem::Var(v) = elem {
                    let val = env
                        .get(v)
                        .ok_or_else(|| DatalogError::UnboundVar(v.clone()))?
                        .clone();
                    row.push(val);
                }
            }
            rows.push(row);
        }

        if let Some(keys) = &parsed.return_keys {
            let maps = rows
                .into_iter()
                .map(|r| keys.iter().cloned().zip(r).collect::<BTreeMap<_, _>>())
                .collect();
            return Ok(QueryResult::Maps(maps));
        }

        Ok(match parsed.find_spec {
            FindSpec::Rel => QueryResult::Rel(rows),
            FindSpec::Scalar => {
                QueryResult::Scalar(rows.into_iter().next().and_then(|r| r.into_iter().next()))
            }
            FindSpec::Coll => QueryResult::Coll(
                rows.into_iter()
                    .filter_map(|r| r.into_iter().next())
                    .collect(),
            ),
            FindSpec::Tuple => QueryResult::Tuple(rows.into_iter().next()),
        })
    }

    fn eval_all_rules(
        &self,
        rtxn: &ReadTxn<'_>,
        rule_map: &HashMap<String, Vec<RuleDef>>,
    ) -> Result<HashMap<String, Vec<Vec<Value>>>, DatalogError> {
        // Semi-naive evaluation. `tables[name]` holds every tuple derived so far; `tables[delta_key(name)]` holds
        // the tuples new in the previous round. A recursive rule is re-derived once per recursive call, with that
        // call reading the delta, so each round only produces tuples that use something new.
        let delta_key = |n: &str| format!("\u{1}delta:{n}");
        let mut tables: HashMap<String, Vec<Vec<Value>>> = HashMap::new();
        let mut seen: HashMap<String, HashSet<Vec<u8>>> = HashMap::new();
        for name in rule_map.keys() {
            tables.insert(name.clone(), Vec::new());
            tables.insert(delta_key(name), Vec::new());
            seen.insert(name.clone(), HashSet::new());
        }
        let recursive_calls = |body: &[Clause]| -> Vec<usize> {
            body.iter()
                .enumerate()
                .filter_map(|(i, c)| match c {
                    Clause::RuleCall(n, _) if rule_map.contains_key(n) => Some(i),
                    _ => None,
                })
                .collect()
        };
        fn mentions_rule(c: &Clause, rule_map: &HashMap<String, Vec<RuleDef>>) -> bool {
            match c {
                Clause::RuleCall(n, _) => rule_map.contains_key(n),
                Clause::Or(bs) | Clause::OrJoin(_, bs) => {
                    bs.iter().flatten().any(|c| mentions_rule(c, rule_map))
                }
                Clause::Not(inner) | Clause::NotJoin(_, inner) => {
                    inner.iter().any(|c| mentions_rule(c, rule_map))
                }
                _ => false,
            }
        }
        // Plan each rule body once before the fixpoint loop.
        let empty_bound = HashSet::new();
        let mut planned_rules: HashMap<&str, Vec<(&RuleDef, Vec<Clause>)>> = HashMap::new();
        for (name, defs) in rule_map {
            let mut list = Vec::with_capacity(defs.len());
            for def in defs {
                let body = self.plan_clauses(rtxn, &empty_bound, def.body.clone())?;
                list.push((def, body));
            }
            planned_rules.insert(name.as_str(), list);
        }

        let mut first = true;
        loop {
            let mut produced: HashMap<String, Vec<Vec<Value>>> = HashMap::new();
            for (&name, defs) in &planned_rules {
                for (def, planned_body) in defs {
                    let calls = recursive_calls(planned_body);
                    let variants: Vec<Vec<Clause>> = if first {
                        vec![planned_body.clone()]
                    } else if !calls.is_empty() {
                        calls
                            .iter()
                            .map(|&j| {
                                let mut body = planned_body.clone();
                                if let Clause::RuleCall(n, args) = &body[j] {
                                    body[j] = Clause::RuleCall(delta_key(n), args.clone());
                                }
                                body
                            })
                            .collect()
                    } else if planned_body.iter().any(|c| mentions_rule(c, rule_map)) {
                        // Recursion hidden inside `or`/`not` cannot be redirected to the delta; re-derive in full.
                        vec![planned_body.clone()]
                    } else {
                        continue;
                    };
                    for body in variants {
                        let envs = self.eval_clauses(rtxn, &body, vec![HashMap::new()], &tables)?;
                        for env in envs {
                            let mut tuple = Vec::with_capacity(def.params.len());
                            let mut ok = true;
                            for p in &def.params {
                                match env.get(p) {
                                    Some(v) => tuple.push(v.clone()),
                                    None => {
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                            if ok
                                && seen
                                    .get_mut(name)
                                    .unwrap()
                                    .insert(encoded_values_key(&tuple))
                            {
                                produced.entry(name.to_owned()).or_default().push(tuple);
                            }
                        }
                    }
                }
            }
            let mut any = false;
            for name in rule_map.keys() {
                let new = produced.remove(name).unwrap_or_default();
                any |= !new.is_empty();
                tables.get_mut(name).unwrap().extend(new.iter().cloned());
                tables.insert(delta_key(name), new);
            }
            if !any {
                break;
            }
            first = false;
        }
        for name in rule_map.keys() {
            tables.remove(&delta_key(name));
        }
        Ok(tables)
    }

    pub(crate) fn eval_clauses(
        &self,
        rtxn: &ReadTxn<'_>,
        clauses: &[Clause],
        mut envs: Vec<HashMap<String, Value>>,
        rule_tables: &HashMap<String, Vec<Vec<Value>>>,
    ) -> Result<Vec<HashMap<String, Value>>, DatalogError> {
        let mut buf = Vec::with_capacity(64);
        for clause in clauses {
            let mut next_envs = Vec::new();
            match clause {
                Clause::Datom(e_term, attr_name, v_term) => {
                    let aid = self.attr_id(attr_name)?;
                    let spec = &self.attrs[&aid];
                    // The unconstrained scan of this attribute is shared by every binding, so it runs at most once.
                    let mut attr_rows: Option<Vec<(EntityId, Value)>> = None;
                    // Index scans are memoized per clause by their bound key: bindings that share a key share a scan.
                    let mut ea_memo: HashMap<EntityId, Vec<Value>> = HashMap::new();
                    let mut ave_memo: HashMap<Vec<u8>, Vec<EntityId>> = HashMap::new();
                    let mut attr_hash: Option<HashMap<Vec<u8>, Vec<EntityId>>> = None;
                    for env in &envs {
                        let bound_e: Option<EntityId> = match e_term {
                            ExprTerm::Val(v) => v.as_ref(),
                            ExprTerm::Var(var) => env.get(var).and_then(|v| v.as_ref()),
                            ExprTerm::Wildcard => None,
                        };
                        let bound_v: Option<&Value> = match v_term {
                            ExprTerm::Val(v) => Some(v),
                            ExprTerm::Var(var) => env.get(var),
                            ExprTerm::Wildcard => None,
                        };
                        match (bound_e, bound_v) {
                            (Some(eid), Some(val)) => {
                                if !contains_nan(val) {
                                    encode_eav_key(eid, aid, val, &mut buf);
                                    if self.eav.get(rtxn, &buf)?.is_some() {
                                        next_envs.push(env.clone());
                                    }
                                }
                            }
                            (Some(eid), None) => {
                                if let std::collections::hash_map::Entry::Vacant(entry) =
                                    ea_memo.entry(eid)
                                {
                                    encode_ea_prefix(eid, aid, &mut buf);
                                    let mut vals = Vec::new();
                                    for item in self.eav.prefix_iter(rtxn, &buf)? {
                                        let (k, _) = item?;
                                        vals.push(decode_value(&k[12..])?);
                                    }
                                    entry.insert(vals);
                                }
                                for val in &ea_memo[&eid] {
                                    let val = val.clone();
                                    let mut e2 = env.clone();
                                    if let ExprTerm::Var(vname) = v_term {
                                        if let Some(existing) = e2.get(vname) {
                                            if existing != &val {
                                                continue;
                                            }
                                        } else {
                                            e2.insert(vname.clone(), val.clone());
                                        }
                                    }
                                    next_envs.push(e2);
                                }
                            }
                            (None, Some(val)) if spec.index => {
                                if !contains_nan(val) {
                                    encode_av_prefix(aid, val, &mut buf);
                                    if !ave_memo.contains_key(buf.as_slice()) {
                                        let mut eids = Vec::new();
                                        for item in self.ave.prefix_iter(rtxn, &buf)? {
                                            let (k, _) = item?;
                                            eids.push(decode_ave_entity(&k)?);
                                        }
                                        ave_memo.insert(buf.clone(), eids);
                                    }
                                    for &eid in &ave_memo[buf.as_slice()] {
                                        let mut e2 = env.clone();
                                        if let ExprTerm::Var(ename) = e_term {
                                            if let Some(existing) = e2.get(ename) {
                                                if existing != &Value::Ref(eid) {
                                                    continue;
                                                }
                                            } else {
                                                e2.insert(ename.clone(), Value::Ref(eid));
                                            }
                                        }
                                        next_envs.push(e2);
                                    }
                                }
                            }
                            (None, _) => {
                                // Selecting entities by value needs the value index. A value that is only bound
                                // here (a literal, an input, or an earlier clause's binding) cannot use it.
                                if spec.noindex && bound_v.is_some() {
                                    return Err(DatalogError::Type(format!(
                                        "{attr_name} is :db/noindex; entities cannot be selected by its value"
                                    )));
                                }
                                if attr_rows.is_none() {
                                    let mut rows = Vec::new();
                                    for item in self.aev.prefix_iter(rtxn, &aid.to_be_bytes())? {
                                        let (k, _) = item?;
                                        if k.len() < 12 {
                                            continue;
                                        }
                                        let eid = u64::from_be_bytes(k[4..12].try_into().unwrap());
                                        rows.push((eid, decode_value(&k[12..])?));
                                    }
                                    attr_rows = Some(rows);
                                }
                                if let Some(bv) = bound_v {
                                    // Hash join on the bound value: index the attribute by value once per clause,
                                    // then each binding probes the index instead of scanning the attribute.
                                    if attr_hash.is_none() {
                                        let mut map: HashMap<Vec<u8>, Vec<EntityId>> =
                                            HashMap::new();
                                        for (eid, val) in attr_rows.as_deref().unwrap_or_default() {
                                            if let Some(key) = probe_key(val) {
                                                map.entry(key).or_default().push(*eid);
                                            }
                                        }
                                        attr_hash = Some(map);
                                    }
                                    let eids: Vec<EntityId> = match probe_key(bv) {
                                        Some(key) => attr_hash
                                            .as_ref()
                                            .and_then(|m| m.get(&key).cloned())
                                            .unwrap_or_default(),
                                        None => Vec::new(),
                                    };
                                    for eid in eids {
                                        if let Some(e2) = bind_datom(env, e_term, v_term, eid, bv) {
                                            next_envs.push(e2);
                                        }
                                    }
                                } else {
                                    for (eid, val) in attr_rows.as_deref().unwrap_or_default() {
                                        if let Some(e2) = bind_datom(env, e_term, v_term, *eid, val)
                                        {
                                            next_envs.push(e2);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Clause::Fulltext(arg, e_var) => {
                    for env in &envs {
                        let query = match arg {
                            FtsArg::Static(q) => q.clone(),
                            FtsArg::Var(v) => match env.get(v).and_then(|val| val.as_str()) {
                                Some(text) => FtsQuery::Text(text.to_owned()),
                                None => continue,
                            },
                        };
                        // No cap: a Datalog clause must return every match, not just the top results.
                        let hits = self.fts.search_query(rtxn, &query, usize::MAX)?;
                        for &(eid, _) in &hits {
                            let mut e2 = env.clone();
                            if bind_var(&mut e2, e_var, Value::Ref(eid)) {
                                next_envs.push(e2);
                            }
                        }
                    }
                }
                Clause::Nested(query, args, out) => {
                    // Uncorrelated (constant) arguments run the nested query once, not once per environment.
                    let uncorrelated = args.iter().all(|a| matches!(a, ExprTerm::Val(_)));
                    let mut shared: Option<Vec<Vec<Value>>> = None;
                    for env in &envs {
                        let rows = match (&shared, uncorrelated) {
                            (Some(rows), true) => rows.clone(),
                            _ => {
                                let mut inputs = Vec::with_capacity(args.len());
                                for a in args {
                                    match resolve_term(env, a) {
                                        Some(v) => inputs.push(QueryInput::Scalar(v.clone())),
                                        None => {
                                            return Err(DatalogError::UnboundVar(format!("{a:?}")));
                                        }
                                    }
                                }
                                let rows = self.run_nested(rtxn, query, inputs, rule_tables)?;
                                if uncorrelated {
                                    shared = Some(rows.clone());
                                }
                                rows
                            }
                        };
                        for row in rows {
                            let mut e2 = env.clone();
                            let ok = out.iter().zip(row).all(|(var, val)| match var {
                                Some(v) => bind_var(&mut e2, v, val),
                                None => true,
                            });
                            if ok {
                                next_envs.push(e2);
                            }
                        }
                    }
                }
                Clause::IdocMatch(attr, preds, out) => {
                    for env in &envs {
                        let mut resolved = Vec::with_capacity(preds.len());
                        for (path, term) in preds {
                            match resolve_term(env, term) {
                                Some(v) => resolved.push((path.clone(), v.clone())),
                                None => return Err(DatalogError::UnboundVar(format!("{term:?}"))),
                            }
                        }
                        for (eid, name, doc) in self.idoc_match(rtxn, attr.as_deref(), &resolved)? {
                            let mut e2 = env.clone();
                            let bindings = [
                                (out[0].as_ref(), Value::Ref(eid)),
                                (out[1].as_ref(), Value::Keyword(name.clone())),
                                (out[2].as_ref(), doc),
                            ];
                            let ok = bindings.into_iter().all(|(var, val)| match var {
                                Some(v) => bind_var(&mut e2, v, val),
                                None => true,
                            });
                            if ok {
                                next_envs.push(e2);
                            }
                        }
                    }
                }
                Clause::Pred(op, lhs, rhs) => {
                    let precompiled_like = match (op, rhs) {
                        (
                            CmpOp::Like(esc) | CmpOp::NotLike(esc),
                            ExprTerm::Val(Value::Str(pat)),
                        ) => Some(like_compile(pat, *esc).ok_or_else(|| {
                            DatalogError::Function(format!("invalid like pattern: {pat}"))
                        })?),
                        _ => None,
                    };
                    let mut like_bufs = LikeBufs::default();
                    for mut env in envs {
                        let lv = resolve_term(&env, lhs).cloned();
                        let rv = resolve_term(&env, rhs).cloned();
                        match (op, lv, rv) {
                            (CmpOp::Eq, Some(a), None) => {
                                if let ExprTerm::Var(v) = rhs {
                                    env.insert(v.clone(), a);
                                    next_envs.push(env);
                                }
                            }
                            (CmpOp::Eq, None, Some(b)) => {
                                if let ExprTerm::Var(v) = lhs {
                                    env.insert(v.clone(), b);
                                    next_envs.push(env);
                                }
                            }
                            (_, Some(ref a), Some(ref b)) => {
                                let pass = match op {
                                    CmpOp::Eq => a == b,
                                    CmpOp::Ne => a != b,
                                    CmpOp::Le => cmp_vals(a, b)
                                        .is_some_and(|o| o != std::cmp::Ordering::Greater),
                                    CmpOp::Lt => cmp_vals(a, b)
                                        .is_some_and(|o| o == std::cmp::Ordering::Less),
                                    CmpOp::Ge => cmp_vals(a, b)
                                        .is_some_and(|o| o != std::cmp::Ordering::Less),
                                    CmpOp::Gt => cmp_vals(a, b)
                                        .is_some_and(|o| o == std::cmp::Ordering::Greater),
                                    CmpOp::Like(esc) | CmpOp::NotLike(esc) => {
                                        match (a.as_str(), b.as_str()) {
                                            (Some(text), Some(pat)) => {
                                                let hit = if let Some(ref toks) = precompiled_like {
                                                    like_bufs.run(text, toks)
                                                } else {
                                                    let toks = like_compile(pat, *esc).ok_or_else(
                                                        || {
                                                            DatalogError::Function(format!(
                                                                "invalid like pattern: {pat}"
                                                            ))
                                                        },
                                                    )?;
                                                    like_bufs.run(text, &toks)
                                                };
                                                if matches!(op, CmpOp::NotLike(_)) {
                                                    !hit
                                                } else {
                                                    hit
                                                }
                                            }
                                            _ => false,
                                        }
                                    }
                                };
                                if pass {
                                    next_envs.push(env);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Clause::Fn(name, args, out) => {
                    for mut env in envs {
                        let mut vals = Vec::with_capacity(args.len());
                        for a in args {
                            match resolve_term(&env, a) {
                                Some(v) => vals.push(v.clone()),
                                None => return Err(DatalogError::UnboundVar(format!("{a:?}"))),
                            }
                        }
                        let result = self.call_fn(rtxn, name, &vals)?;
                        match (out, result) {
                            (FnOut::None, Some(v)) => {
                                if v != Value::Bool(false) {
                                    next_envs.push(env);
                                }
                            }
                            (FnOut::None, None) => {}
                            (FnOut::Var(x), Some(v)) => {
                                if bind_var(&mut env, x, v) {
                                    next_envs.push(env);
                                }
                            }
                            (FnOut::Var(_), None) => {}
                            (FnOut::Tuple(xs), Some(Value::Tuple(vs))) => {
                                if vs.len() != xs.len() {
                                    return Err(DatalogError::Function(format!(
                                        "{name} returned {} values for {} bindings",
                                        vs.len(),
                                        xs.len()
                                    )));
                                }
                                // Ignored (`_`) positions bind nothing, so they never constrain other values.
                                if xs.iter().zip(vs).all(|(x, v)| match x {
                                    Some(var) => bind_var(&mut env, var, v),
                                    None => true,
                                }) {
                                    next_envs.push(env);
                                }
                            }
                            (FnOut::Tuple(_), None) => {}
                            (FnOut::Tuple(_), Some(_)) => {
                                return Err(DatalogError::Function(format!(
                                    "{name} must return a tuple"
                                )));
                            }
                        }
                    }
                }
                Clause::Or(branches) => {
                    for branch in branches {
                        let branch_envs =
                            self.eval_clauses(rtxn, branch, envs.clone(), rule_tables)?;
                        next_envs.extend(branch_envs);
                    }
                }
                Clause::OrJoin(join, branches) => {
                    // Only the outer variables and the join variables survive a branch; the rest are branch-local.
                    let outer: HashSet<String> =
                        envs.iter().flat_map(|e| e.keys().cloned()).collect();
                    for branch in branches {
                        for mut be in self.eval_clauses(rtxn, branch, envs.clone(), rule_tables)? {
                            be.retain(|k, _| outer.contains(k) || join.contains(k));
                            next_envs.push(be);
                        }
                    }
                }
                Clause::NotJoin(join, inner) => {
                    for env in envs {
                        let scoped: HashMap<String, Value> = env
                            .iter()
                            .filter(|(k, _)| join.contains(k))
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect();
                        if self
                            .eval_clauses(rtxn, inner, vec![scoped], rule_tables)?
                            .is_empty()
                        {
                            next_envs.push(env);
                        }
                    }
                }
                Clause::Not(inner) => {
                    for env in envs {
                        let matches =
                            self.eval_clauses(rtxn, inner, vec![env.clone()], rule_tables)?;
                        if matches.is_empty() {
                            next_envs.push(env);
                        }
                    }
                }
                Clause::RuleCall(name, args) => {
                    let tuples = rule_tables
                        .get(name)
                        .ok_or_else(|| DatalogError::UnknownRule(name.clone()))?;
                    for env in &envs {
                        for tup in tuples {
                            if tup.len() != args.len() {
                                continue;
                            }
                            let mut e2 = env.clone();
                            let mut matched = true;
                            for (arg, val) in args.iter().zip(tup.iter()) {
                                match arg {
                                    ExprTerm::Wildcard => {}
                                    ExprTerm::Val(v) => {
                                        if v != val {
                                            matched = false;
                                            break;
                                        }
                                    }
                                    ExprTerm::Var(var) => {
                                        if let Some(existing) = e2.get(var) {
                                            if existing != val {
                                                matched = false;
                                                break;
                                            }
                                        } else {
                                            e2.insert(var.clone(), val.clone());
                                        }
                                    }
                                }
                            }
                            if matched {
                                next_envs.push(e2);
                            }
                        }
                    }
                }
            }
            envs = next_envs;
        }
        Ok(envs)
    }

    /// Resolves an entity argument: an entity id, or a `[attr value]` lookup ref. `None` if absent.
    fn entity_arg(&self, rtxn: &ReadTxn<'_>, v: &Value) -> Result<Option<EntityId>, DatalogError> {
        match v {
            Value::Ref(e) => Ok(Some(*e)),
            Value::I64(e) if *e >= 0 => Ok(Some(*e as EntityId)),
            Value::Tuple(lr) if lr.len() == 2 => match &lr[0] {
                Value::Keyword(a) => self.lookup_entity_by_av(rtxn, a, &lr[1]),
                _ => Err(DatalogError::Function(
                    "lookup ref must start with an attribute keyword".into(),
                )),
            },
            _ => Err(DatalogError::Function(format!("not an entity: {v:?}"))),
        }
    }

    fn attr_arg(v: &Value) -> Result<&str, DatalogError> {
        match v {
            Value::Keyword(a) => Ok(a.as_str()),
            _ => Err(DatalogError::Function(format!(
                "expected an attribute keyword, got {v:?}"
            ))),
        }
    }

    /// Evaluates a built-in query function. `None` means nil (the binding or filter fails).
    fn call_fn(
        &self,
        rtxn: &ReadTxn<'_>,
        name: &str,
        args: &[Value],
    ) -> Result<Option<Value>, DatalogError> {
        Ok(match name {
            "get-else" => {
                check_arity(name, args, 3)?;
                let v = match self.entity_arg(rtxn, &args[0])? {
                    Some(e) => self.get_attr(rtxn, e, Self::attr_arg(&args[1])?)?,
                    None => None,
                };
                Some(v.unwrap_or_else(|| args[2].clone()))
            }
            "get-some" => {
                if args.len() < 2 {
                    return Err(DatalogError::Function(
                        "get-some takes an entity and attributes".into(),
                    ));
                }
                let mut found = None;
                if let Some(e) = self.entity_arg(rtxn, &args[0])? {
                    for a in &args[1..] {
                        let attr = Self::attr_arg(a)?;
                        if let Some(v) = self.get_attr(rtxn, e, attr)? {
                            found = Some(Value::Tuple(vec![Value::Keyword(attr.to_owned()), v]));
                            break;
                        }
                    }
                }
                found
            }
            // Total variant of get-some: `[nil else]` when no attribute is present. Datalevin's nil is
            // represented by the keyword `:nil`, since a `Value` cannot be nil.
            "get-some-else" => {
                if args.len() < 3 {
                    return Err(DatalogError::Function(
                        "get-some-else takes an entity, a default, and attributes".into(),
                    ));
                }
                let mut found = None;
                if let Some(e) = self.entity_arg(rtxn, &args[0])? {
                    for a in &args[2..] {
                        let attr = Self::attr_arg(a)?;
                        if let Some(v) = self.get_attr(rtxn, e, attr)? {
                            found = Some(Value::Tuple(vec![Value::Keyword(attr.to_owned()), v]));
                            break;
                        }
                    }
                }
                Some(found.unwrap_or_else(|| {
                    Value::Tuple(vec![Value::Keyword(":nil".into()), args[1].clone()])
                }))
            }
            "missing?" => {
                check_arity(name, args, 2)?;
                let has = match self.entity_arg(rtxn, &args[0])? {
                    Some(e) => self.get_attr(rtxn, e, Self::attr_arg(&args[1])?)?.is_some(),
                    None => false,
                };
                Some(Value::Bool(!has))
            }
            "ground" => {
                check_arity(name, args, 1)?;
                Some(args[0].clone())
            }
            "tuple" => Some(Value::Tuple(args.to_vec())),
            "untuple" => {
                check_arity(name, args, 1)?;
                match &args[0] {
                    t @ Value::Tuple(_) => Some(t.clone()),
                    _ => return Err(DatalogError::Function("untuple expects a tuple".into())),
                }
            }
            "in" | "not-in" => {
                check_arity(name, args, 2)?;
                let coll = match &args[1] {
                    Value::Tuple(c) => c,
                    _ => {
                        return Err(DatalogError::Function(format!(
                            "{name} expects a collection"
                        )));
                    }
                };
                let hit = coll.contains(&args[0]);
                Some(Value::Bool(if name == "in" { hit } else { !hit }))
            }
            "inc" | "dec" => {
                check_arity(name, args, 1)?;
                let op = if name == "inc" { "+" } else { "-" };
                Some(num_op(op, &args[0], &Value::I64(1))?)
            }
            "+" | "-" | "*" | "/" | "quot" | "rem" | "mod" => {
                check_arity(name, args, 2)?;
                Some(num_op(name, &args[0], &args[1])?)
            }
            other => match self.query_fns.get(other) {
                Some(f) => return f(args),
                None => return Err(DatalogError::Function(format!("unknown function: {other}"))),
            },
        })
    }
}

fn encoded_value_key(v: &Value) -> Vec<u8> {
    let mut key = Vec::new();
    dtlv_codec::encode_value_indexed(v, &mut key);
    key
}

fn encoded_values_key(vals: &[Value]) -> Vec<u8> {
    let mut key = Vec::new();
    let mut elem = Vec::new();
    for v in vals {
        elem.clear();
        dtlv_codec::encode_value_indexed(v, &mut elem);
        dtlv_codec::encode_escaped_bytes(&elem, &mut key);
    }
    key
}

fn contains_nan(v: &Value) -> bool {
    match v {
        Value::F64(x) => x.is_nan(),
        Value::Tuple(elems) => elems.iter().any(contains_nan),
        _ => false,
    }
}

/// Hash key for a value under `Value` equality. `-0.0` and `0.0` are equal (even inside tuples),
/// so they share a key; `NaN` equals nothing, so any value containing `NaN` has no key.
fn probe_key(v: &Value) -> Option<Vec<u8>> {
    if contains_nan(v) {
        return None;
    }
    Some(encoded_value_key(v))
}

/// Extends `env` with one matching datom `(eid, val)` for the pattern `[e_term a v_term]`, or `None` if the
/// datom conflicts with a binding `env` already has.
fn bind_datom(
    env: &HashMap<String, Value>,
    e_term: &ExprTerm,
    v_term: &ExprTerm,
    eid: EntityId,
    val: &Value,
) -> Option<HashMap<String, Value>> {
    let mut e2 = env.clone();
    if let ExprTerm::Var(ename) = e_term {
        match e2.get(ename) {
            Some(existing) if existing != &Value::Ref(eid) => return None,
            Some(_) => {}
            None => {
                e2.insert(ename.clone(), Value::Ref(eid));
            }
        }
    }
    if let ExprTerm::Var(vname) = v_term {
        match e2.get(vname) {
            Some(existing) if existing != val => return None,
            Some(_) => {}
            None => {
                e2.insert(vname.clone(), val.clone());
            }
        }
    }
    Some(e2)
}

/// Binds `var` to `val`, or checks equality if it is already bound. Returns false on conflict.
fn bind_var(env: &mut HashMap<String, Value>, var: &str, val: Value) -> bool {
    match env.get(var) {
        Some(existing) => *existing == val,
        None => {
            env.insert(var.to_owned(), val);
            true
        }
    }
}

/// Expands `:in` inputs into starting environments. Collections and relations multiply out,
/// and a variable repeated across bindings must agree.
pub(crate) fn seed_envs(
    bindings: &[InBinding],
    inputs: &[QueryInput],
) -> Result<Vec<HashMap<String, Value>>, DatalogError> {
    let mismatch = || {
        DatalogError::Parse(ParseError::InvalidQuery(
            ":in input does not match its binding shape".into(),
        ))
    };
    if bindings.len() != inputs.len() {
        return Err(DatalogError::Parse(ParseError::InvalidQuery(format!(
            "expected {} :in arguments, got {}",
            bindings.len(),
            inputs.len()
        ))));
    }
    let mut envs = vec![HashMap::new()];
    for (b, inp) in bindings.iter().zip(inputs) {
        let parts: Vec<Vec<(String, Value)>> = match (b, inp) {
            (InBinding::Scalar(v), QueryInput::Scalar(x)) => vec![vec![(v.clone(), x.clone())]],
            (InBinding::Coll(v), QueryInput::Coll(xs)) => {
                xs.iter().map(|x| vec![(v.clone(), x.clone())]).collect()
            }
            (InBinding::Tuple(vs), QueryInput::Tuple(xs)) if vs.len() == xs.len() => {
                vec![vs.iter().cloned().zip(xs.iter().cloned()).collect()]
            }
            (InBinding::Rel(vs), QueryInput::Rel(rows)) => {
                let mut parts = Vec::with_capacity(rows.len());
                for r in rows {
                    if r.len() != vs.len() {
                        return Err(mismatch());
                    }
                    parts.push(vs.iter().cloned().zip(r.iter().cloned()).collect());
                }
                parts
            }
            _ => return Err(mismatch()),
        };
        let mut next = Vec::with_capacity(envs.len() * parts.len());
        for env in &envs {
            'part: for part in &parts {
                let mut e2 = env.clone();
                for (k, v) in part {
                    if !bind_var(&mut e2, k, v.clone()) {
                        continue 'part;
                    }
                }
                next.push(e2);
            }
        }
        envs = next;
    }
    Ok(envs)
}

fn checked_num(r: Option<i64>, op: &str) -> Result<Value, DatalogError> {
    r.map(Value::I64)
        .ok_or_else(|| DatalogError::Function(format!("integer overflow in {op}")))
}

/// Arithmetic over `I64` and `F64` (mixed operands promote to `F64`). Integer `/` stays integral when exact.
fn num_op(op: &str, a: &Value, b: &Value) -> Result<Value, DatalogError> {
    let bad = || DatalogError::Function(format!("{op} expects numbers"));
    match (a, b) {
        (Value::I64(x), Value::I64(y)) => {
            let (x, y) = (*x, *y);
            if matches!(op, "quot" | "rem" | "mod" | "/") && y == 0 {
                return Err(DatalogError::Function("division by zero".into()));
            }
            match op {
                "+" => checked_num(x.checked_add(y), op),
                "-" => checked_num(x.checked_sub(y), op),
                "*" => checked_num(x.checked_mul(y), op),
                "/" if x == i64::MIN && y == -1 => checked_num(None, op),
                "/" if x.checked_rem(y) == Some(0) => checked_num(x.checked_div(y), op),
                "/" => Ok(Value::F64(x as f64 / y as f64)),
                "quot" => checked_num(x.checked_div(y), op),
                "rem" => checked_num(x.checked_rem(y), op),
                "mod" => checked_num(
                    x.checked_rem(y).map(|r| {
                        if r != 0 && (r < 0) != (y < 0) {
                            r + y
                        } else {
                            r
                        }
                    }),
                    op,
                ),
                _ => Err(bad()),
            }
        }
        _ => {
            let (x, y) = match (value_as_f64(a), value_as_f64(b)) {
                (Some(x), Some(y)) => (x, y),
                _ => return Err(bad()),
            };
            Ok(Value::F64(match op {
                "+" => x + y,
                "-" => x - y,
                "*" => x * y,
                "/" => x / y,
                "quot" => (x / y).trunc(),
                "rem" => x % y,
                "mod" => x - y * (x / y).floor(),
                _ => return Err(bad()),
            }))
        }
    }
}

fn check_arity(name: &str, args: &[Value], n: usize) -> Result<(), DatalogError> {
    if args.len() != n {
        return Err(DatalogError::Function(format!(
            "{name} takes {n} arguments, got {}",
            args.len()
        )));
    }
    Ok(())
}

fn resolve_term<'a>(env: &'a HashMap<String, Value>, term: &'a ExprTerm) -> Option<&'a Value> {
    match term {
        ExprTerm::Val(v) => Some(v),
        ExprTerm::Var(var) => env.get(var),
        ExprTerm::Wildcard => None,
    }
}

fn cmp_vals(va: &Value, vb: &Value) -> Option<std::cmp::Ordering> {
    match (va, vb) {
        (Value::I64(x), Value::I64(y))
        | (Value::Instant(x), Value::Instant(y))
        | (Value::I64(x), Value::Instant(y))
        | (Value::Instant(x), Value::I64(y)) => Some(x.cmp(y)),
        (Value::F64(x), Value::F64(y)) => x.partial_cmp(y),
        (Value::Str(x), Value::Str(y)) | (Value::Keyword(x), Value::Keyword(y)) => Some(x.cmp(y)),
        (Value::Ref(x), Value::Ref(y)) => Some(x.cmp(y)),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum LikeTok {
    Lit(char),
    AnyRun,
    AnyOne,
}

/// Compiles a LIKE pattern: `%` any run, `_` one char, and an escape character that makes the next
/// `%`, `_`, or escape literal. A trailing escape adds nothing. Other escapes are invalid (`None`).
fn like_compile(pattern: &str, escape: char) -> Option<Vec<LikeTok>> {
    let mut out = Vec::new();
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        out.push(if c == escape {
            match chars.next() {
                None => continue,
                Some(n) if n == '%' || n == '_' || n == escape => LikeTok::Lit(n),
                Some(_) => return None,
            }
        } else {
            match c {
                '%' => LikeTok::AnyRun,
                '_' => LikeTok::AnyOne,
                other => LikeTok::Lit(other),
            }
        });
    }
    Some(out)
}

#[derive(Default)]
struct LikeBufs {
    dp: Vec<bool>,
    next: Vec<bool>,
}

impl LikeBufs {
    fn run(&mut self, text: &str, p: &[LikeTok]) -> bool {
        let m = p.len();
        self.dp.clear();
        self.dp.resize(m + 1, false);
        self.next.resize(m + 1, false);
        self.dp[0] = true;
        for j in 1..=m {
            if p[j - 1] == LikeTok::AnyRun {
                self.dp[j] = self.dp[j - 1];
            }
        }
        for ch in text.chars() {
            self.next.fill(false);
            for j in 1..=m {
                self.next[j] = match p[j - 1] {
                    LikeTok::AnyRun => self.next[j - 1] || self.dp[j],
                    LikeTok::AnyOne => self.dp[j - 1],
                    LikeTok::Lit(c) => c == ch && self.dp[j - 1],
                };
            }
            std::mem::swap(&mut self.dp, &mut self.next);
        }
        self.dp[m]
    }
}

/// SQL-style `LIKE` with the default `!` escape (Datalevin's default).
pub fn like_match(text: &str, pattern: &str) -> bool {
    like_compile(pattern, parser::DEFAULT_ESCAPE).is_some_and(|t| LikeBufs::default().run(text, &t))
}

fn value_as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::I64(x) | Value::Instant(x) => Some(*x as f64),
        Value::F64(x) => Some(*x),
        _ => None,
    }
}

fn aggregate_envs(
    envs: &[HashMap<String, Value>],
    find: &[FindElem],
) -> Result<Vec<Vec<Value>>, DatalogError> {
    if envs.is_empty() {
        return Ok(Vec::new());
    }
    let group_vars: Vec<String> = find
        .iter()
        .filter_map(|e| match e {
            FindElem::Var(v) => Some(v.clone()),
            _ => None,
        })
        .collect();

    let mut groups: BTreeMap<Vec<u8>, Vec<&HashMap<String, Value>>> = BTreeMap::new();
    let mut group_keys_vals: HashMap<Vec<u8>, Vec<Value>> = HashMap::new();

    for env in envs {
        let mut gvals = Vec::with_capacity(group_vars.len());
        for gv in &group_vars {
            let v = env
                .get(gv)
                .ok_or_else(|| DatalogError::UnboundVar(gv.clone()))?
                .clone();
            gvals.push(v);
        }
        let gkey = encoded_values_key(&gvals);
        group_keys_vals.entry(gkey.clone()).or_insert(gvals);
        groups.entry(gkey).or_default().push(env);
    }

    let mut rows = Vec::with_capacity(groups.len());
    for (gkey, group_envs) in groups {
        let gvals = &group_keys_vals[&gkey];
        let mut g_idx = 0;
        let mut row = Vec::with_capacity(find.len());
        for elem in find {
            match elem {
                FindElem::Var(_) => {
                    row.push(gvals[g_idx].clone());
                    g_idx += 1;
                }
                FindElem::Agg(op, var) => {
                    let vals: Vec<&Value> = group_envs.iter().filter_map(|e| e.get(var)).collect();
                    let agg_val = match op {
                        AggOp::Count => Value::I64(vals.len() as i64),
                        AggOp::Sum => {
                            if vals.iter().all(|v| matches!(v, Value::I64(_))) {
                                let mut s: i64 = 0;
                                for v in &vals {
                                    if let Some(x) = v.as_i64() {
                                        s = s.checked_add(x).ok_or(DatalogError::SumOverflow)?;
                                    }
                                }
                                Value::I64(s)
                            } else {
                                let mut s = 0.0_f64;
                                for v in &vals {
                                    let x = value_as_f64(v).ok_or_else(|| {
                                        DatalogError::Function(format!(
                                            "sum expects numbers, got {v:?}"
                                        ))
                                    })?;
                                    s += x;
                                }
                                Value::F64(s)
                            }
                        }
                        AggOp::Avg => {
                            let mut s = 0.0_f64;
                            for v in &vals {
                                let x = value_as_f64(v).ok_or_else(|| {
                                    DatalogError::Function(format!(
                                        "avg expects numbers, got {v:?}"
                                    ))
                                })?;
                                s += x;
                            }
                            Value::F64(s / (vals.len().max(1) as f64))
                        }
                        AggOp::Min | AggOp::Max => {
                            let is_max = matches!(op, AggOp::Max);
                            let mut best: Option<&Value> = None;
                            for &v in &vals {
                                if matches!(v, Value::F64(f) if f.is_nan()) {
                                    return Err(DatalogError::Function(
                                        "cannot aggregate NaN in min/max".into(),
                                    ));
                                }
                                match best {
                                    None => best = Some(v),
                                    Some(cur) => {
                                        let ord = cmp_vals(v, cur).ok_or_else(|| {
                                            DatalogError::Function(format!(
                                                "incomparable values in min/max: {cur:?} and {v:?}"
                                            ))
                                        })?;
                                        if (is_max && ord == std::cmp::Ordering::Greater)
                                            || (!is_max && ord == std::cmp::Ordering::Less)
                                        {
                                            best = Some(v);
                                        }
                                    }
                                }
                            }
                            best.cloned().unwrap_or(Value::I64(0))
                        }
                    };
                    row.push(agg_val);
                }
                FindElem::Pull(_, _) => {}
            }
        }
        rows.push(row);
    }
    Ok(rows)
}
