//! Transaction execution, WAL logging, tuple maintenance, listeners, and index retraction helpers.

use std::collections::{BTreeMap, HashMap, HashSet};

use dtlv_codec::{
    AttrId, CodecError, EntityId, Value, decode_value, encode_aev_key, encode_ave_key,
    encode_ea_prefix, encode_eav_key, encode_vae_key,
};
use dtlv_kv::{KvError, WriteTxn};

use crate::idoc::{PatchOp, apply_patch};
use crate::{
    APPLIED_LSN_KEY, AttrSpec, Cardinality, Conn, DatalogError, NEXT_EID_KEY, Unique, fts_key,
};

#[derive(Debug, Clone)]
pub enum EntityRef {
    New,
    Id(EntityId),
    TempId(String),
    LookupRef(String, Value),
}

#[derive(Debug, Clone)]
pub enum TxVal {
    Val(Value),
    TempRef(String),
    LookupRef(String, Value),
}

#[derive(Debug, Clone)]
pub enum TxItem {
    /// Assert a map of (attr_name, Value) pairs. If `:db/id` is omitted, allocates or upserts.
    Assert(Option<EntityId>, Vec<(String, Value)>),
    /// Assert with tempid / lookup-ref resolution for both entity and ref values.
    AssertRef(EntityRef, Vec<(String, TxVal)>),
    Retract(EntityId, String, Value),
    RetractEntity(EntityId),
    /// Atomic compare-and-swap: replace `expected` with `new_val` on `(eid, attr)`.
    Cas(EntityId, String, Value, Value),
    /// Removes every value of `(eid, attr)` (`:db.fn/retractAttribute`).
    RetractAttribute(EntityId, String),
    /// Runs a registered transaction function; its returned items are applied in the same transaction.
    Call(String, Vec<Value>),
    /// `:db.fn/patchIdoc`: applies operations to the current document of a cardinality-one idoc attribute.
    PatchIdoc(EntityId, String, Vec<PatchOp>),
    /// `:db.fn/patchIdoc` on a cardinality-many attribute: `old` identifies which stored document to patch.
    PatchIdocOf(EntityId, String, Value, Vec<PatchOp>),
}

/// Read view handed to a transaction function. Sees the in-progress transaction.
pub struct TxView<'a, 'w> {
    conn: &'a Conn,
    wtxn: &'a WriteTxn<'w>,
}

impl TxView<'_, '_> {
    pub fn get_attr(&self, eid: EntityId, attr: &str) -> Result<Option<Value>, DatalogError> {
        let aid = self.conn.attr_id(attr)?;
        self.conn.get_attr_rw(self.wtxn, eid, aid)
    }

    pub fn lookup(&self, attr: &str, val: &Value) -> Result<Option<EntityId>, DatalogError> {
        let aid = self.conn.attr_id(attr)?;
        let mut buf = Vec::new();
        self.conn.lookup_ave_rw(self.wtxn, aid, val, &mut buf)
    }
}

pub type TxFn = Box<dyn Fn(&TxView<'_, '_>, &[Value]) -> Result<Vec<TxItem>, DatalogError>>;

/// One datom added (`added: true`) or retracted by a committed transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct TxDatum {
    pub eid: EntityId,
    pub attr: String,
    pub value: Value,
    pub added: bool,
}

/// What a committed transaction changed, delivered to listeners.
#[derive(Debug, Clone, PartialEq)]
pub struct TxReport {
    pub tx_data: Vec<TxDatum>,
}

#[derive(Default)]
struct TxState {
    /// Items as applied (calls expanded), kept only when a WAL is attached.
    logged: Option<Vec<TxItem>>,
    changes: Vec<TxDatum>,
    touched: Vec<EntityId>,
    tempids: HashMap<String, EntityId>,
    eav_buf: Vec<u8>,
    ave_buf: Vec<u8>,
}

#[cfg(test)]
thread_local! {
    /// Test-only switch: when set, the next logged transaction's store commit fails.
    pub(crate) static FAIL_NEXT_COMMIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Commits a transaction. In tests, a pending injected failure makes the commit fail instead.
fn commit_txn(wtxn: WriteTxn<'_>) -> Result<(), KvError> {
    #[cfg(test)]
    if FAIL_NEXT_COMMIT.with(|c| c.replace(false)) {
        drop(wtxn);
        return Err(KvError::Unsupported("injected commit failure"));
    }
    wtxn.commit()
}

impl Conn {
    /// Bulk-loads trusted `(entity, attribute, value)` datoms in one transaction; all of them apply or none do.
    /// Datoms are grouped by entity, and the usual schema checks still run.
    pub fn load_datoms(&self, datoms: &[(EntityId, String, Value)]) -> Result<(), DatalogError> {
        let mut by_eid: BTreeMap<EntityId, Vec<(String, Value)>> = BTreeMap::new();
        for (eid, attr, val) in datoms {
            by_eid
                .entry(*eid)
                .or_default()
                .push((attr.clone(), val.clone()));
        }
        let items: Vec<TxItem> = by_eid
            .into_iter()
            .map(|(eid, pairs)| TxItem::Assert(Some(eid), pairs))
            .collect();
        self.transact(&items)?;
        Ok(())
    }

    /// Keeps the fresh-id counter above every explicitly supplied entity id, so later allocations never collide.
    fn bump_next_eid(&self, wtxn: &mut WriteTxn<'_>, eid: EntityId) -> Result<(), DatalogError> {
        let next = match self.meta.get_rw(wtxn, NEXT_EID_KEY)? {
            Some(b) if b.len() == 8 => u64::from_be_bytes(b.as_ref().try_into().unwrap()),
            _ => 1,
        };
        if eid >= next {
            self.meta
                .put(wtxn, NEXT_EID_KEY, &(eid + 1).to_be_bytes())?;
        }
        Ok(())
    }

    fn alloc_eid(&self, wtxn: &mut WriteTxn<'_>) -> Result<EntityId, DatalogError> {
        let next = match self.meta.get_rw(wtxn, NEXT_EID_KEY)? {
            Some(b) if b.len() == 8 => u64::from_be_bytes(b.as_ref().try_into().unwrap()),
            _ => 1,
        };
        self.meta
            .put(wtxn, NEXT_EID_KEY, &(next + 1).to_be_bytes())?;
        Ok(next)
    }

    pub(crate) fn lookup_ave_rw(
        &self,
        wtxn: &WriteTxn<'_>,
        aid: AttrId,
        val: &Value,
        buf: &mut Vec<u8>,
    ) -> Result<Option<EntityId>, DatalogError> {
        dtlv_codec::encode_av_prefix(aid, val, buf);
        if let Some((k, _)) = self.ave.first_by_prefix_rw(wtxn, buf)? {
            return Ok(Some(dtlv_codec::decode_ave_entity(&k)?));
        }
        Ok(None)
    }

    /// Removes all secondary index entries (`aev`, `idoc`, `ave`, `vae`, `fts`) for a retracted datom.
    pub(crate) fn delete_datom_indexes(
        &self,
        wtxn: &mut WriteTxn<'_>,
        eid: EntityId,
        aid: AttrId,
        spec: Option<&AttrSpec>,
        val: &Value,
        buf: &mut Vec<u8>,
    ) -> Result<(), DatalogError> {
        encode_aev_key(aid, eid, val, buf);
        self.aev.delete(wtxn, buf)?;
        if let (Some(s), Value::Doc(text)) = (spec, val)
            && s.idoc
        {
            self.idoc_del(wtxn, aid, eid, text)?;
        }
        if spec.is_some_and(|s| s.index) {
            encode_ave_key(aid, val, eid, buf);
            self.ave.delete(wtxn, buf)?;
        }
        if let Value::Ref(target) = val {
            encode_vae_key(*target, aid, eid, buf);
            self.vae.delete(wtxn, buf)?;
        }
        if spec.is_some_and(|s| s.fulltext) {
            self.fts.remove_entry(wtxn, &fts_key(eid, aid, val))?;
        }
        Ok(())
    }

    fn remove_ea_values(
        &self,
        wtxn: &mut WriteTxn<'_>,
        eid: EntityId,
        aid: AttrId,
        spec: &AttrSpec,
        st: &mut TxState,
    ) -> Result<(), DatalogError> {
        encode_ea_prefix(eid, aid, &mut st.eav_buf);
        let existing: Vec<Vec<u8>> = self
            .eav
            .prefix_iter_rw(wtxn, &st.eav_buf)?
            .map(|r| r.map(|(k, _)| k.to_vec()))
            .collect::<Result<_, _>>()?;
        for old_eav in existing {
            let old_val = decode_value(&old_eav[12..])?;
            self.eav.delete(wtxn, &old_eav)?;
            self.delete_datom_indexes(wtxn, eid, aid, Some(spec), &old_val, &mut st.ave_buf)?;
            st.changes.push(TxDatum {
                eid,
                attr: spec.name.clone(),
                value: old_val,
                added: false,
            });
        }
        Ok(())
    }

    fn retract_entity_recursive(
        &self,
        wtxn: &mut WriteTxn<'_>,
        eid: EntityId,
        st: &mut TxState,
        visited: &mut HashSet<EntityId>,
    ) -> Result<(), DatalogError> {
        if !visited.insert(eid) {
            return Ok(());
        }
        st.touched.push(eid);
        // Remove incoming references to this entity from other entities.
        // vae keys are target(8) | aid(4) | src(8); collect before deleting.
        let vae_prefix = eid.to_be_bytes();
        let mut incoming: Vec<(EntityId, AttrId)> = Vec::new();
        for r in self.vae.prefix_iter_rw(wtxn, &vae_prefix)? {
            let (k, _) = r?;
            if k.len() != 20 {
                return Err(CodecError::UnexpectedEof.into());
            }
            let aid = u32::from_be_bytes(k[8..12].try_into().unwrap());
            let src = u64::from_be_bytes(k[12..20].try_into().unwrap());
            incoming.push((src, aid));
        }
        for (src, aid) in incoming {
            let val = Value::Ref(eid);
            encode_eav_key(src, aid, &val, &mut st.eav_buf);
            self.eav.delete(wtxn, &st.eav_buf)?;
            let spec = self.attrs.get(&aid);
            self.delete_datom_indexes(wtxn, src, aid, spec, &val, &mut st.ave_buf)?;
            st.changes.push(TxDatum {
                eid: src,
                attr: self.aid_names[&aid].clone(),
                value: val,
                added: false,
            });
            st.touched.push(src);
        }

        let prefix = eid.to_be_bytes();
        let entries: Vec<Vec<u8>> = self
            .eav
            .prefix_iter_rw(wtxn, &prefix)?
            .map(|r| r.map(|(k, _)| k.to_vec()))
            .collect::<Result<_, _>>()?;
        let mut component_children = Vec::new();
        for k in entries {
            let aid = u32::from_be_bytes(k[8..12].try_into().unwrap());
            let val = decode_value(&k[12..])?;
            self.eav.delete(wtxn, &k)?;
            let spec = self.attrs.get(&aid);
            self.delete_datom_indexes(wtxn, eid, aid, spec, &val, &mut st.ave_buf)?;
            st.changes.push(TxDatum {
                eid,
                attr: self.aid_names[&aid].clone(),
                value: val.clone(),
                added: false,
            });
            if spec.is_some_and(|s| s.is_component)
                && let Value::Ref(child) = val
            {
                component_children.push(child);
            }
        }
        for child in component_children {
            self.retract_entity_recursive(wtxn, child, st, visited)?;
        }
        Ok(())
    }

    pub fn transact(&self, items: &[TxItem]) -> Result<Vec<EntityId>, DatalogError> {
        self.run_tx(items, None)
    }

    /// Applies one transaction. Live writes are logged to the WAL (when attached) before the LMDB commit;
    /// replayed writes (`replay: Some(lsn)`) are not logged again and record `lsn` as applied.
    pub(crate) fn run_tx(
        &self,
        items: &[TxItem],
        replay: Option<u64>,
    ) -> Result<Vec<EntityId>, DatalogError> {
        let mut wal_guard = if replay.is_none() {
            Some(self.wal.lock().unwrap_or_else(|e| e.into_inner()))
        } else {
            None
        };
        let logging = wal_guard.as_ref().is_some_and(|g| g.is_some());
        let mut wtxn = self.store.write_txn()?;
        let mut st = TxState {
            logged: logging.then(Vec::new),
            ..TxState::default()
        };
        for item in items {
            self.apply_item(&mut wtxn, item, &mut st)?;
        }
        self.recompute_tuples(&mut wtxn, &mut st)?;
        let mut logged_lsn = None;
        if let Some(lsn) = replay {
            self.set_applied_lsn(&mut wtxn, lsn)?;
        } else if let (Some(guard), Some(logged)) = (wal_guard.as_mut(), st.logged.as_deref())
            && let Some(wal) = guard.as_mut()
            && !logged.is_empty()
        {
            let lsn = wal.append(logged)?;
            self.set_applied_lsn(&mut wtxn, lsn)?;
            logged_lsn = Some(lsn);
        }
        if let Err(e) = commit_txn(wtxn) {
            // The record is in the log but the store did not commit it: mark it aborted so replay skips it.
            if let (Some(lsn), Some(guard)) = (logged_lsn, wal_guard.as_mut())
                && let Some(wal) = guard.as_mut()
                && let Err(abort_err) = wal.append_abort(lsn)
            {
                return Err(DatalogError::Wal(format!(
                    "store commit failed ({e}); failed to append WAL abort for lsn {lsn}: {abort_err}"
                )));
            }
            return Err(e.into());
        }
        if !st.changes.is_empty() && !self.listeners.is_empty() {
            let report = TxReport {
                tx_data: std::mem::take(&mut st.changes),
            };
            for (_, f) in &self.listeners {
                f(&report);
            }
        }
        Ok(st.touched)
    }

    fn set_applied_lsn(&self, wtxn: &mut WriteTxn<'_>, lsn: u64) -> Result<(), DatalogError> {
        self.meta.put(wtxn, APPLIED_LSN_KEY, &lsn.to_be_bytes())?;
        Ok(())
    }

    fn reject_tuple_writes<'n>(
        &self,
        names: impl IntoIterator<Item = &'n str>,
    ) -> Result<(), DatalogError> {
        for name in names {
            if let Some(aid) = self.attr_ids.get(name)
                && self.tuple_targets.contains(aid)
            {
                return Err(DatalogError::TupleWrite(name.to_owned()));
            }
        }
        Ok(())
    }

    fn apply_item(
        &self,
        wtxn: &mut WriteTxn<'_>,
        item: &TxItem,
        st: &mut TxState,
    ) -> Result<(), DatalogError> {
        if let Some(log) = st.logged.as_mut()
            && !matches!(item, TxItem::Call(..))
        {
            log.push(item.clone());
        }
        match item {
            TxItem::Assert(explicit_eid, pairs) => {
                self.reject_tuple_writes(pairs.iter().map(|(a, _)| a.as_str()))?;
                let mut resolved_eid = *explicit_eid;
                if resolved_eid.is_none() {
                    for (attr_name, val) in pairs {
                        let aid = self.attr_id(attr_name)?;
                        let spec = &self.attrs[&aid];
                        if spec.unique == Some(Unique::Identity)
                            && let Some(found) =
                                self.lookup_ave_rw(wtxn, aid, val, &mut st.ave_buf)?
                        {
                            resolved_eid = Some(found);
                            break;
                        }
                    }
                }
                let eid = match resolved_eid {
                    Some(id) => id,
                    None => self.alloc_eid(wtxn)?,
                };
                self.bump_next_eid(wtxn, eid)?;
                st.touched.push(eid);

                for (attr_name, val) in pairs {
                    self.assert_datom(wtxn, eid, attr_name, val, st)?;
                }
            }
            TxItem::AssertRef(eref, pairs) => {
                self.reject_tuple_writes(pairs.iter().map(|(a, _)| a.as_str()))?;
                let eid = match eref {
                    EntityRef::Id(id) => {
                        self.bump_next_eid(wtxn, *id)?;
                        *id
                    }
                    EntityRef::TempId(tid) => match st.tempids.get(tid) {
                        Some(&id) => id,
                        None => {
                            let id = self.alloc_eid(wtxn)?;
                            st.tempids.insert(tid.clone(), id);
                            id
                        }
                    },
                    EntityRef::LookupRef(attr_name, val) => {
                        let aid = self.attr_id(attr_name)?;
                        match self.lookup_ave_rw(wtxn, aid, val, &mut st.ave_buf)? {
                            Some(found) => found,
                            None => self.alloc_eid(wtxn)?,
                        }
                    }
                    EntityRef::New => {
                        let mut found_id = None;
                        for (attr_name, txv) in pairs {
                            if let TxVal::Val(val) = txv {
                                let aid = self.attr_id(attr_name)?;
                                if self.attrs[&aid].unique == Some(Unique::Identity)
                                    && let Some(f) =
                                        self.lookup_ave_rw(wtxn, aid, val, &mut st.ave_buf)?
                                {
                                    found_id = Some(f);
                                    break;
                                }
                            }
                        }
                        match found_id {
                            Some(id) => id,
                            None => self.alloc_eid(wtxn)?,
                        }
                    }
                };
                st.touched.push(eid);

                for (attr_name, txv) in pairs {
                    let resolved_val = match txv {
                        TxVal::Val(v) => v.clone(),
                        TxVal::TempRef(tid) => {
                            let target = match st.tempids.get(tid) {
                                Some(&id) => id,
                                None => {
                                    let id = self.alloc_eid(wtxn)?;
                                    st.tempids.insert(tid.clone(), id);
                                    id
                                }
                            };
                            Value::Ref(target)
                        }
                        TxVal::LookupRef(lattr, lval) => {
                            let laid = self.attr_id(lattr)?;
                            let target =
                                match self.lookup_ave_rw(wtxn, laid, lval, &mut st.ave_buf)? {
                                    Some(id) => id,
                                    None => self.alloc_eid(wtxn)?,
                                };
                            Value::Ref(target)
                        }
                    };
                    self.assert_datom(wtxn, eid, attr_name, &resolved_val, st)?;
                }
            }
            TxItem::Retract(eid, attr_name, val) => {
                self.reject_tuple_writes([attr_name.as_str()])?;
                let aid = self.attr_id(attr_name)?;
                let spec = &self.attrs[&aid];
                encode_eav_key(*eid, aid, val, &mut st.eav_buf);
                if self.eav.delete(wtxn, &st.eav_buf)? {
                    self.delete_datom_indexes(wtxn, *eid, aid, Some(spec), val, &mut st.ave_buf)?;
                    st.changes.push(TxDatum {
                        eid: *eid,
                        attr: attr_name.clone(),
                        value: val.clone(),
                        added: false,
                    });
                }
                st.touched.push(*eid);
            }
            TxItem::RetractAttribute(eid, attr_name) => {
                self.reject_tuple_writes([attr_name.as_str()])?;
                let aid = self.attr_id(attr_name)?;
                let spec = self.attrs[&aid].clone();
                self.remove_ea_values(wtxn, *eid, aid, &spec, st)?;
                st.touched.push(*eid);
            }
            TxItem::RetractEntity(eid) => {
                let mut visited = HashSet::new();
                self.retract_entity_recursive(wtxn, *eid, st, &mut visited)?;
            }
            TxItem::Cas(eid, attr_name, expected, new_val) => {
                self.reject_tuple_writes([attr_name.as_str()])?;
                let aid = self.attr_id(attr_name)?;
                let cur = self.get_attr_rw(wtxn, *eid, aid)?;
                if cur.as_ref() != Some(expected) {
                    return Err(DatalogError::CasFailed {
                        eid: *eid,
                        attr: attr_name.clone(),
                    });
                }
                self.assert_datom(wtxn, *eid, attr_name, new_val, st)?;
                st.touched.push(*eid);
            }
            TxItem::PatchIdoc(eid, attr_name, ops) => {
                self.reject_tuple_writes([attr_name.as_str()])?;
                let aid = self.attr_id(attr_name)?;
                if !self
                    .attrs
                    .get(&aid)
                    .is_some_and(|s| s.idoc && s.cardinality == Cardinality::One)
                {
                    return Err(DatalogError::Type(format!(
                        "{attr_name} is not a cardinality-one idoc attribute"
                    )));
                }
                let current = match self.get_attr_rw(wtxn, *eid, aid)? {
                    Some(Value::Doc(text)) => text,
                    _ => {
                        return Err(DatalogError::Type(format!(
                            "entity {eid} has no {attr_name} document"
                        )));
                    }
                };
                let patched = Value::Doc(apply_patch(&current, ops)?);
                // Cardinality one: assert_datom retracts the old document and indexes the new one.
                self.assert_datom(wtxn, *eid, attr_name, &patched, st)?;
                st.touched.push(*eid);
            }
            TxItem::PatchIdocOf(eid, attr_name, old, ops) => {
                self.reject_tuple_writes([attr_name.as_str()])?;
                let aid = self.attr_id(attr_name)?;
                if !self.attrs.get(&aid).is_some_and(|s| s.idoc) {
                    return Err(DatalogError::Type(format!(
                        "{attr_name} is not an idoc attribute"
                    )));
                }
                let Value::Doc(old_text) = old else {
                    return Err(DatalogError::Type(
                        "patchIdoc old value must be a document".into(),
                    ));
                };
                encode_eav_key(*eid, aid, old, &mut st.eav_buf);
                if self.eav.get_rw(wtxn, &st.eav_buf)?.is_none() {
                    return Err(DatalogError::Type(format!(
                        "entity {eid} has no matching {attr_name} document"
                    )));
                }
                let patched = Value::Doc(apply_patch(old_text, ops)?);
                // Retract the old document (and its index entries), then assert the patched one.
                self.eav.delete(wtxn, &st.eav_buf)?;
                let spec = self.attrs.get(&aid);
                self.delete_datom_indexes(wtxn, *eid, aid, spec, old, &mut st.ave_buf)?;
                st.changes.push(TxDatum {
                    eid: *eid,
                    attr: attr_name.clone(),
                    value: old.clone(),
                    added: false,
                });
                self.assert_datom(wtxn, *eid, attr_name, &patched, st)?;
                st.touched.push(*eid);
            }
            TxItem::Call(name, args) => {
                let f = self
                    .tx_fns
                    .get(name)
                    .ok_or_else(|| DatalogError::UnknownTxFn(name.clone()))?;
                let produced = f(&TxView { conn: self, wtxn }, args)?;
                for it in &produced {
                    if matches!(it, TxItem::Call(..)) {
                        return Err(DatalogError::Function(format!(
                            "transaction function {name} returned a call"
                        )));
                    }
                    self.apply_item(wtxn, it, st)?;
                }
            }
        }
        Ok(())
    }

    /// Re-derives every composite tuple attribute of the touched entities from its source attributes.
    fn recompute_tuples(
        &self,
        wtxn: &mut WriteTxn<'_>,
        st: &mut TxState,
    ) -> Result<(), DatalogError> {
        if self.tuple_specs.is_empty() {
            return Ok(());
        }
        let mut eids = std::mem::take(&mut st.touched);
        eids.sort_unstable();
        eids.dedup();
        for &eid in &eids {
            for (name, target, sources) in &self.tuple_specs {
                let mut parts = Vec::with_capacity(sources.len());
                let mut complete = true;
                for &s in sources {
                    match self.get_attr_rw(wtxn, eid, s)? {
                        Some(v) => parts.push(v),
                        None => {
                            complete = false;
                            break;
                        }
                    }
                }
                let old = self.get_attr_rw(wtxn, eid, *target)?;
                let new = complete.then_some(Value::Tuple(parts));
                if old != new {
                    if old.is_some() {
                        let spec = self.attrs[target].clone();
                        self.remove_ea_values(wtxn, eid, *target, &spec, st)?;
                    }
                    if let Some(v) = new {
                        self.assert_datom(wtxn, eid, name, &v, st)?;
                    }
                }
            }
        }
        st.touched = eids;
        Ok(())
    }

    /// Reads the single current value of `(eid, aid)` inside a write transaction.
    pub(crate) fn get_attr_rw(
        &self,
        wtxn: &WriteTxn<'_>,
        eid: EntityId,
        aid: AttrId,
    ) -> Result<Option<Value>, DatalogError> {
        let mut pref = [0u8; 12];
        pref[..8].copy_from_slice(&eid.to_be_bytes());
        pref[8..12].copy_from_slice(&aid.to_be_bytes());
        if let Some((k, _)) = self.eav.first_by_prefix_rw(wtxn, &pref)? {
            return Ok(Some(decode_value(&k[12..])?));
        }
        Ok(None)
    }

    /// Registers a listener that receives a `TxReport` after every committed transaction that changes data.
    /// Re-registering a key replaces the earlier listener.
    pub fn listen<F>(&mut self, key: &str, f: F)
    where
        F: Fn(&TxReport) + 'static,
    {
        self.listeners.retain(|(k, _)| k != key);
        self.listeners.push((key.to_owned(), Box::new(f)));
    }

    /// Removes a listener by key, returning whether one was registered.
    pub fn unlisten(&mut self, key: &str) -> bool {
        let before = self.listeners.len();
        self.listeners.retain(|(k, _)| k != key);
        self.listeners.len() != before
    }

    /// Registers a named transaction function, invoked with `TxItem::Call`.
    pub fn register_tx_fn<F>(&mut self, name: &str, f: F)
    where
        F: Fn(&TxView<'_, '_>, &[Value]) -> Result<Vec<TxItem>, DatalogError> + 'static,
    {
        self.tx_fns.insert(name.to_owned(), Box::new(f));
    }

    fn assert_datom(
        &self,
        wtxn: &mut WriteTxn<'_>,
        eid: EntityId,
        attr_name: &str,
        val: &Value,
        st: &mut TxState,
    ) -> Result<(), DatalogError> {
        let aid = self.attr_id(attr_name)?;
        let spec = self.attrs[&aid].clone();
        if spec.idoc && !matches!(val, Value::Doc(_)) {
            return Err(DatalogError::Type(format!(
                "{attr_name} is an idoc attribute; use idoc_value"
            )));
        }

        if spec.unique.is_some()
            && let Some(existing) = self.lookup_ave_rw(wtxn, aid, val, &mut st.ave_buf)?
            && existing != eid
        {
            // An identity value resolves to its entity before this point, so a different entity here
            // means an explicit id conflicts with the unique value: reject it for both kinds.
            return Err(DatalogError::UniqueViolation {
                attr: attr_name.to_owned(),
                existing,
            });
        }

        if spec.cardinality == Cardinality::One {
            self.remove_ea_values(wtxn, eid, aid, &spec, st)?;
        }

        encode_eav_key(eid, aid, val, &mut st.eav_buf);
        self.eav.put(wtxn, &st.eav_buf, &[])?;
        encode_aev_key(aid, eid, val, &mut st.ave_buf);
        self.aev.put(wtxn, &st.ave_buf, &[])?;
        st.changes.push(TxDatum {
            eid,
            attr: attr_name.to_owned(),
            value: val.clone(),
            added: true,
        });
        if let (true, Value::Doc(text)) = (spec.idoc, val) {
            self.idoc_put(wtxn, aid, eid, text)?;
        }

        if spec.index {
            encode_ave_key(aid, val, eid, &mut st.ave_buf);
            self.ave.put(wtxn, &st.ave_buf, &[])?;
        }
        if let Value::Ref(target) = val {
            encode_vae_key(*target, aid, eid, &mut st.ave_buf);
            self.vae.put(wtxn, &st.ave_buf, &[])?;
        }
        if spec.fulltext
            && let Some(text) = val.as_str()
        {
            self.fts.index_entry(wtxn, &fts_key(eid, aid, val), text)?;
        }
        Ok(())
    }
}
