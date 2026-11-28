//! Pull API and `PreparedPull` execution.

use std::collections::BTreeMap;

use dtlv_codec::{EntityId, Value, decode_value};
use dtlv_kv::ReadTxn;

use crate::{Cardinality, Conn, DatalogError};

#[derive(Debug, Clone)]
pub enum PullSelector {
    All,
    Attr(String),
    Reverse(String),
    Nested(String, Vec<PullSelector>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PullValue {
    Single(Value),
    Many(Vec<Value>),
    Map(BTreeMap<String, PullValue>),
    ManyMaps(Vec<BTreeMap<String, PullValue>>),
}

pub struct PreparedPull<'conn> {
    conn: &'conn Conn,
    selectors: Vec<PullSelector>,
}

impl<'conn> PreparedPull<'conn> {
    pub fn execute(
        &self,
        rtxn: &ReadTxn<'_>,
        eid: EntityId,
    ) -> Result<BTreeMap<String, PullValue>, DatalogError> {
        self.conn.pull_pattern(rtxn, eid, &self.selectors)
    }

    pub fn execute_by_lookup(
        &self,
        rtxn: &ReadTxn<'_>,
        attr: &str,
        val: &Value,
    ) -> Result<Option<BTreeMap<String, PullValue>>, DatalogError> {
        if let Some(eid) = self.conn.lookup_entity_by_av(rtxn, attr, val)? {
            Ok(Some(self.conn.pull_pattern(rtxn, eid, &self.selectors)?))
        } else {
            Ok(None)
        }
    }
}

impl Conn {
    pub fn prepare_pull(&self, selectors: Vec<PullSelector>) -> PreparedPull<'_> {
        PreparedPull {
            conn: self,
            selectors,
        }
    }

    /// Pull a map of requested attributes for an EntityId.
    pub fn pull(
        &self,
        rtxn: &ReadTxn<'_>,
        eid: EntityId,
        attr_names: &[&str],
    ) -> Result<BTreeMap<String, Value>, DatalogError> {
        let mut out = BTreeMap::new();
        for &name in attr_names {
            if let Some(v) = self.get_attr(rtxn, eid, name)? {
                out.insert(name.to_owned(), v);
            }
        }
        Ok(out)
    }

    /// Full Datalevin-style pull supporting `*`, `:db.cardinality/many`, reverse `:_attr`, and nested refs.
    pub fn pull_pattern(
        &self,
        rtxn: &ReadTxn<'_>,
        eid: EntityId,
        selectors: &[PullSelector],
    ) -> Result<BTreeMap<String, PullValue>, DatalogError> {
        let mut out = BTreeMap::new();
        for sel in selectors {
            match sel {
                PullSelector::All => {
                    let prefix = eid.to_be_bytes();
                    let mut grouped: BTreeMap<dtlv_codec::AttrId, Vec<Value>> = BTreeMap::new();
                    for item in self.eav.prefix_iter(rtxn, &prefix)? {
                        let (k, _) = item?;
                        if k.len() < 12 {
                            continue;
                        }
                        let aid = u32::from_be_bytes(k[8..12].try_into().unwrap());
                        let val = decode_value(&k[12..])?;
                        grouped.entry(aid).or_default().push(val);
                    }
                    for (aid, mut vals) in grouped {
                        if let (Some(name), Some(spec)) =
                            (self.aid_names.get(&aid), self.attrs.get(&aid))
                        {
                            if spec.cardinality == Cardinality::Many {
                                out.insert(name.clone(), PullValue::Many(vals));
                            } else if let Some(v) = vals.pop() {
                                out.insert(name.clone(), PullValue::Single(v));
                            }
                        }
                    }
                }
                PullSelector::Attr(name) => {
                    let aid = self.attr_id(name)?;
                    let spec = &self.attrs[&aid];
                    let vals = self.get_attr_many(rtxn, eid, name)?;
                    if !vals.is_empty() {
                        if spec.cardinality == Cardinality::Many {
                            out.insert(name.clone(), PullValue::Many(vals));
                        } else {
                            out.insert(
                                name.clone(),
                                PullValue::Single(vals.into_iter().next().unwrap()),
                            );
                        }
                    }
                }
                PullSelector::Reverse(attr_name) => {
                    let aid = self.attr_id(attr_name)?;
                    let mut pref = [0u8; 12];
                    pref[..8].copy_from_slice(&eid.to_be_bytes());
                    pref[8..12].copy_from_slice(&aid.to_be_bytes());
                    let mut refs = Vec::new();
                    for item in self.vae.prefix_iter(rtxn, &pref)? {
                        let (k, _) = item?;
                        if k.len() == 20 {
                            let src = u64::from_be_bytes(k[12..20].try_into().unwrap());
                            refs.push(Value::Ref(src));
                        }
                    }
                    if !refs.is_empty() {
                        out.insert(
                            format!(":_{}", attr_name.trim_start_matches(':')),
                            PullValue::Many(refs),
                        );
                    }
                }
                PullSelector::Nested(name, sub) => {
                    let aid = self.attr_id(name)?;
                    let spec = &self.attrs[&aid];
                    let vals = self.get_attr_many(rtxn, eid, name)?;
                    let mut maps = Vec::new();
                    for v in vals {
                        if let Value::Ref(child_id) = v {
                            maps.push(self.pull_pattern(rtxn, child_id, sub)?);
                        }
                    }
                    if !maps.is_empty() {
                        if spec.cardinality == Cardinality::Many {
                            out.insert(name.clone(), PullValue::ManyMaps(maps));
                        } else {
                            out.insert(
                                name.clone(),
                                PullValue::Map(maps.into_iter().next().unwrap()),
                            );
                        }
                    }
                }
            }
        }
        Ok(out)
    }
}
