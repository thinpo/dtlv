mod entity;
mod idoc;
mod magic;
mod optimizer;
pub mod parser;
mod pull;
mod query;
mod snapshot;
mod tx;
mod wal;

pub use dtlv_search::{FtsConfig as FulltextConfig, Query as FtsQuery};
pub use entity::Entity;
pub use idoc::{
    JSON_NULL, PatchOp, PathSeg, apply_patch, idoc_get, idoc_value, idoc_value_edn,
    idoc_value_markdown, normalize_header, pattern_predicates,
};
pub use optimizer::{Access, AnalyzeStep, PlanStep};
pub use parser::QueryInput;
pub use pull::{PreparedPull, PullSelector, PullValue};
pub use query::{Pattern, Pred, PreparedQuery, Query, QueryFn, QueryResult, Term, like_match};
pub use tx::{EntityRef, TxDatum, TxFn, TxItem, TxReport, TxVal, TxView};
pub use wal::{Durability, read_records as read_wal_records};

pub(crate) use query::seed_envs;
#[cfg(test)]
use tx::FAIL_NEXT_COMMIT;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use dtlv_codec::{
    AttrId, CodecError, EntityId, Value, decode_ave_entity, decode_value, encode_aev_key,
    encode_av_prefix, encode_eav_key, encode_value,
};
use dtlv_kv::{KvError, KvStore, RawDb, ReadTxn, WriteTxn};
use dtlv_search::{FtsConfig, FullTextIndex, Metric, VectorIndex};
use parser::ParseError;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Cardinality {
    One,
    Many,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Unique {
    Identity,
    Value,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AttrSpec {
    pub name: String,
    pub cardinality: Cardinality,
    pub unique: Option<Unique>,
    pub index: bool,
    pub fulltext: bool,
    pub is_component: bool,
    /// Source attribute names when this is a composite tuple (`:db/tupleAttrs`).
    pub tuple_sources: Option<Vec<String>>,
    /// Indexed-document attribute: values must be `Value::Doc` and are path-indexed.
    pub idoc: bool,
    /// Idoc path selectors to index. `None` indexes every path.
    pub indexed_paths: Option<Vec<Vec<PathSeg>>>,
    /// Idoc path selectors to omit. Excluded paths win over indexed ones.
    pub excluded_paths: Vec<Vec<PathSeg>>,
    /// Named idoc domain whose selectors apply when this attribute sets none of its own.
    pub idoc_domain: Option<String>,
    /// `:db/noindex`: values are kept on the entity (pull and entity reads work) but are not in AVE, so
    /// queries that constrain the value are rejected.
    pub noindex: bool,
    /// Index changes are applied by `Conn::process_idoc_jobs` rather than in the writing transaction.
    pub idoc_async: bool,
}

impl AttrSpec {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            cardinality: Cardinality::One,
            unique: None,
            index: false,
            fulltext: false,
            is_component: false,
            tuple_sources: None,
            idoc: false,
            indexed_paths: None,
            excluded_paths: Vec::new(),
            idoc_domain: None,
            noindex: false,
            idoc_async: false,
        }
    }

    /// Declares an indexed-document attribute (see `idoc_value` for the accepted input).
    pub fn idoc(mut self) -> Self {
        self.idoc = true;
        self
    }

    /// Restricts idoc indexing to paths under these selectors (`:db.idoc/indexedPaths`).
    pub fn idoc_indexed_paths(mut self, paths: Vec<Vec<PathSeg>>) -> Self {
        self.indexed_paths = Some(paths);
        self
    }

    /// Idoc attribute whose index is maintained by background jobs (`process_idoc_jobs`). Source writes commit
    /// immediately; `idoc_match` sees a document once its job has run.
    pub fn idoc_async(mut self) -> Self {
        self.idoc_async = true;
        self
    }

    /// Keeps the attribute out of the value index. Entity and pull reads still see it; value-constrained queries
    /// are rejected rather than scanning.
    /// Unique attributes stay indexed, as in Datalevin.
    pub fn noindex(mut self) -> Self {
        self.noindex = true;
        if self.unique.is_none() {
            self.index = false;
        }
        self
    }

    /// Puts this attribute in a named idoc domain. Its selectors come from `Conn::set_idoc_domain` unless
    /// the attribute sets its own.
    pub fn idoc_domain(mut self, name: &str) -> Self {
        self.idoc_domain = Some(name.to_owned());
        self
    }

    /// Omits paths under these selectors from idoc indexing (`:db.idoc/excludedPaths`).
    pub fn idoc_excluded_paths(mut self, paths: Vec<Vec<PathSeg>>) -> Self {
        self.excluded_paths = paths;
        self
    }

    /// Declares a composite tuple attribute over cardinality-one source attributes.
    pub fn tuple_of(mut self, sources: &[&str]) -> Self {
        self.tuple_sources = Some(sources.iter().map(|s| (*s).to_owned()).collect());
        self
    }

    pub fn unique_identity(mut self) -> Self {
        self.unique = Some(Unique::Identity);
        self.index = true;
        self
    }

    pub fn unique_value(mut self) -> Self {
        self.unique = Some(Unique::Value);
        self.index = true;
        self
    }

    pub fn indexed(mut self) -> Self {
        self.index = true;
        self.noindex = false;
        self
    }

    pub fn fulltext(mut self) -> Self {
        self.fulltext = true;
        self
    }

    pub fn many(mut self) -> Self {
        self.cardinality = Cardinality::Many;
        self
    }

    pub fn component(mut self) -> Self {
        self.is_component = true;
        self
    }
}

#[derive(Debug, Error)]
pub enum DatalogError {
    #[error("kv error: {0}")]
    Kv(#[from] KvError),
    #[error("codec error: {0}")]
    Codec(#[from] CodecError),
    #[error("unknown attribute: {0}")]
    UnknownAttr(String),
    #[error("unique constraint violation on {attr} for entity {existing}")]
    UniqueViolation { attr: String, existing: EntityId },
    #[error("unbound query variable: {0}")]
    UnboundVar(String),
    #[error("parse error: {0}")]
    Parse(#[from] ParseError),
    #[error("unknown rule: {0}")]
    UnknownRule(String),
    #[error("compare-and-swap failed for entity {eid} attr {attr}")]
    CasFailed { eid: EntityId, attr: String },
    #[error("integer overflow in sum aggregate")]
    SumOverflow,
    #[error("query function error: {0}")]
    Function(String),
    #[error("invalid schema: {0}")]
    Schema(String),
    #[error("tuple attribute {0} is derived from its sources and cannot be written directly")]
    TupleWrite(String),
    #[error("unknown transaction function: {0}")]
    UnknownTxFn(String),
    #[error("type error: {0}")]
    Type(String),
    #[error("write-ahead log error: {0}")]
    Wal(String),
}

/// Path selectors of a named idoc domain.
#[derive(Debug, Clone, Default)]
pub struct IdocDomain {
    pub indexed: Option<Vec<Vec<PathSeg>>>,
    pub excluded: Vec<Vec<PathSeg>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexKind {
    Eavt,
    Avet,
    Vaet,
}

pub(crate) const NEXT_EID_KEY: &[u8] = b"__next_eid";
pub(crate) const NEXT_AID_KEY: &[u8] = b"__next_aid";
pub(crate) const APPLIED_LSN_KEY: &[u8] = b"__applied_lsn";

pub(crate) fn attr_spec_key(aid: AttrId) -> [u8; 14] {
    let mut k = [0u8; 14];
    k[..10].copy_from_slice(b"attr_spec:");
    k[10..14].copy_from_slice(&aid.to_be_bytes());
    k
}

pub(crate) fn save_attr_spec(
    meta: &RawDb,
    wtxn: &mut WriteTxn<'_>,
    aid: AttrId,
    spec: &AttrSpec,
) -> Result<(), DatalogError> {
    let bytes = serde_json::to_vec(spec).map_err(|e| DatalogError::Schema(e.to_string()))?;
    meta.put(wtxn, &attr_spec_key(aid), &bytes)?;
    Ok(())
}

/// Full-text document key for one datom: entity id, attribute id, then the encoded value. Each datom is
/// its own document, so an entity's other values and attributes stay indexed when one is removed.
pub(crate) fn fts_key(eid: EntityId, aid: AttrId, val: &Value) -> Vec<u8> {
    let mut key = eid.to_be_bytes().to_vec();
    key.extend_from_slice(&aid.to_be_bytes());
    encode_value(val, &mut key);
    key
}

type ListenerList = Vec<(String, Box<dyn Fn(&TxReport)>)>;

pub struct Conn {
    pub(crate) store: KvStore,
    pub(crate) eav: RawDb,
    pub(crate) aev: RawDb,
    pub(crate) ave: RawDb,
    pub(crate) vae: RawDb,
    pub(crate) meta: RawDb,
    pub(crate) fts: FullTextIndex,
    pub(crate) vec_idx: VectorIndex,
    pub(crate) attr_ids: HashMap<String, AttrId>,
    pub(crate) aid_names: HashMap<AttrId, String>,
    pub(crate) attrs: HashMap<AttrId, AttrSpec>,
    /// `(target name, target attr, source attrs)` for each composite tuple attribute.
    pub(crate) tuple_specs: Vec<(String, AttrId, Vec<AttrId>)>,
    pub(crate) tuple_targets: HashSet<AttrId>,
    pub(crate) tx_fns: HashMap<String, TxFn>,
    pub(crate) idoc_idx: RawDb,
    pub(crate) idoc_jobs: RawDb,
    pub(crate) wal: std::sync::Mutex<Option<wal::Wal>>,
    pub(crate) listeners: ListenerList,
    pub(crate) query_fns: HashMap<String, QueryFn>,
    pub(crate) idoc_domains: HashMap<String, IdocDomain>,
}

impl Conn {
    /// Open or create an LMDB-backed Datalog connection at `path`.
    pub fn open<P: AsRef<Path>>(path: P, schema: Vec<AttrSpec>) -> Result<Self, DatalogError> {
        Self::open_with_options(path, 512 * 1024 * 1024, 32, schema)
    }

    /// Open or create an LMDB-backed Datalog connection with custom `map_size` and `max_dbs`.
    pub fn open_with_options<P: AsRef<Path>>(
        path: P,
        map_size: usize,
        max_dbs: u32,
        schema: Vec<AttrSpec>,
    ) -> Result<Self, DatalogError> {
        let store = KvStore::open(path, map_size, max_dbs)?;
        Self::init_from_store(store, schema)
    }

    /// Wrap an existing `KvStore` as a Datalog connection.
    pub fn from_store(store: KvStore, schema: Vec<AttrSpec>) -> Result<Self, DatalogError> {
        Self::init_from_store(store, schema)
    }

    /// Open or create a single-file SQLite-backed Datalog connection at `path` (WAL mode).
    pub fn open_sqlite<P: AsRef<Path>>(
        path: P,
        schema: Vec<AttrSpec>,
    ) -> Result<Self, DatalogError> {
        let store = KvStore::open_sqlite(path)?;
        Self::init_from_store(store, schema)
    }

    /// Open or create a pure-Rust single-file `redb`-backed Datalog connection at `path`.
    pub fn open_redb<P: AsRef<Path>>(path: P, schema: Vec<AttrSpec>) -> Result<Self, DatalogError> {
        let store = KvStore::open_redb(path)?;
        Self::init_from_store(store, schema)
    }

    /// Create an ephemeral pure-Rust in-memory (`BTreeMap`) Datalog connection.
    pub fn open_mem(schema: Vec<AttrSpec>) -> Result<Self, DatalogError> {
        Self::init_from_store(KvStore::open_mem(), schema)
    }

    fn init_from_store(store: KvStore, schema: Vec<AttrSpec>) -> Result<Self, DatalogError> {
        let mut wtxn = store.write_txn()?;
        let eav = store.open_db(&mut wtxn, "eav")?;
        let aev = store.open_db(&mut wtxn, "aev")?;
        let ave = store.open_db(&mut wtxn, "ave")?;
        let vae = store.open_db(&mut wtxn, "vae")?;
        let meta = store.open_db(&mut wtxn, "meta")?;
        let idoc_idx = store.open_db(&mut wtxn, "idoc_paths")?;
        let idoc_jobs = store.open_db(&mut wtxn, "idoc_jobs")?;
        let fts = FullTextIndex::open(&store, &mut wtxn)?;
        let vec_idx = VectorIndex::open(&store, &mut wtxn, "vec_idx", Metric::Cosine)?;

        if meta.get_rw(&wtxn, NEXT_EID_KEY)?.is_none() {
            meta.put(&mut wtxn, NEXT_EID_KEY, &1u64.to_be_bytes())?;
        }
        let mut next_aid: AttrId = match meta.get_rw(&wtxn, NEXT_AID_KEY)? {
            Some(b) if b.len() == 4 => u32::from_be_bytes(b.as_ref().try_into().unwrap()),
            _ => 1,
        };

        let mut attr_ids = HashMap::new();
        let mut aid_names = HashMap::new();
        let mut persisted_specs: HashMap<AttrId, AttrSpec> = HashMap::new();
        let mut attrs = HashMap::new();

        // Load existing attr_name -> aid mappings from meta ("attr:<name>")
        for item in meta.prefix_iter_rw(&wtxn, b"attr:")? {
            let (k, v) = item?;
            if v.len() == 4 {
                let name = std::str::from_utf8(&k[5..])
                    .map_err(|_| CodecError::InvalidUtf8)?
                    .to_owned();
                let aid = u32::from_be_bytes(v.as_ref().try_into().unwrap());
                attr_ids.insert(name.clone(), aid);
                aid_names.insert(aid, name);
            }
        }
        // Load persisted AttrSpecs ("attr_spec:<aid>")
        for item in meta.prefix_iter_rw(&wtxn, b"attr_spec:")? {
            let (k, v) = item?;
            if k.len() == 14 {
                let aid = u32::from_be_bytes(k[10..14].try_into().unwrap());
                if let Ok(spec) = serde_json::from_slice::<AttrSpec>(&v) {
                    persisted_specs.insert(aid, spec);
                }
            }
        }

        for spec in schema {
            let (aid, resolved_spec) = if let Some(&existing) = attr_ids.get(&spec.name) {
                if let Some(persisted) = persisted_specs.remove(&existing) {
                    (existing, persisted)
                } else {
                    save_attr_spec(&meta, &mut wtxn, existing, &spec)?;
                    (existing, spec)
                }
            } else {
                let aid = next_aid;
                next_aid += 1;
                let mut key = Vec::with_capacity(5 + spec.name.len());
                key.extend_from_slice(b"attr:");
                key.extend_from_slice(spec.name.as_bytes());
                meta.put(&mut wtxn, &key, &aid.to_be_bytes())?;
                save_attr_spec(&meta, &mut wtxn, aid, &spec)?;
                attr_ids.insert(spec.name.clone(), aid);
                aid_names.insert(aid, spec.name.clone());
                (aid, spec)
            };
            attrs.insert(aid, resolved_spec);
        }
        meta.put(&mut wtxn, NEXT_AID_KEY, &next_aid.to_be_bytes())?;
        for (name, &aid) in &attr_ids {
            if let std::collections::hash_map::Entry::Vacant(e) = attrs.entry(aid) {
                let mut spec = persisted_specs
                    .remove(&aid)
                    .unwrap_or_else(|| AttrSpec::new(name.clone()));
                spec.name = name.clone();
                save_attr_spec(&meta, &mut wtxn, aid, &spec)?;
                e.insert(spec);
            }
        }
        if aev.iter_rw(&wtxn)?.is_empty() {
            let mut rows = Vec::new();
            for (k, _) in eav.iter_rw(&wtxn)? {
                if k.len() >= 12 {
                    let eid = u64::from_be_bytes(k[0..8].try_into().unwrap());
                    let aid = u32::from_be_bytes(k[8..12].try_into().unwrap());
                    let val = decode_value(&k[12..])?;
                    rows.push((aid, eid, val));
                }
            }
            let mut aev_buf = Vec::with_capacity(64);
            for (aid, eid, val) in rows {
                encode_aev_key(aid, eid, &val, &mut aev_buf);
                aev.put(&mut wtxn, &aev_buf, &[])?;
            }
        }
        wtxn.commit()?;

        let mut tuple_specs = Vec::new();
        let mut tuple_targets = HashSet::new();
        for (&aid, spec) in &attrs {
            let Some(sources) = &spec.tuple_sources else {
                continue;
            };
            let mut src_ids = Vec::with_capacity(sources.len());
            for name in sources {
                let sid = *attr_ids.get(name).ok_or_else(|| {
                    DatalogError::Schema(format!(
                        "tuple source {name} of {} is not in the schema",
                        spec.name
                    ))
                })?;
                let src = attrs.get(&sid).ok_or_else(|| {
                    DatalogError::Schema(format!(
                        "tuple source {name} of {} is not in the schema",
                        spec.name
                    ))
                })?;
                if src.cardinality == Cardinality::Many || src.tuple_sources.is_some() {
                    return Err(DatalogError::Schema(format!(
                        "tuple source {name} of {} must be a cardinality-one, non-tuple attribute",
                        spec.name
                    )));
                }
                src_ids.push(sid);
            }
            tuple_targets.insert(aid);
            tuple_specs.push((spec.name.clone(), aid, src_ids));
        }

        Ok(Self {
            store,
            eav,
            aev,
            ave,
            vae,
            meta,
            fts,
            vec_idx,
            attr_ids,
            aid_names,
            attrs,
            tuple_specs,
            tuple_targets,
            tx_fns: HashMap::new(),
            idoc_idx,
            idoc_jobs,
            wal: std::sync::Mutex::new(None),
            listeners: Vec::new(),
            query_fns: HashMap::new(),
            idoc_domains: HashMap::new(),
        })
    }

    #[inline]
    pub fn read_txn(&self) -> Result<ReadTxn<'_>, DatalogError> {
        Ok(self.store.read_txn()?)
    }

    #[inline]
    pub fn attr_id(&self, name: &str) -> Result<AttrId, DatalogError> {
        self.attr_ids
            .get(name)
            .copied()
            .ok_or_else(|| DatalogError::UnknownAttr(name.to_owned()))
    }

    /// Zero-allocation fast lookup of EntityId by (attr, value) via AVE index.
    #[inline]
    pub fn lookup_entity_by_av(
        &self,
        rtxn: &ReadTxn<'_>,
        attr: &str,
        val: &Value,
    ) -> Result<Option<EntityId>, DatalogError> {
        thread_local! {
            static PREF_BUF: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(Vec::with_capacity(64));
        }
        let aid = self.attr_id(attr)?;
        PREF_BUF.with(|cell| {
            let mut pref = cell.borrow_mut();
            encode_av_prefix(aid, val, &mut pref);
            if let Some((k, _)) = self.ave.first_by_prefix(rtxn, &pref)? {
                return Ok(Some(decode_ave_entity(&k)?));
            }
            Ok(None)
        })
    }

    /// Direct EAV attribute read for a known EntityId.
    #[inline]
    pub fn get_attr(
        &self,
        rtxn: &ReadTxn<'_>,
        eid: EntityId,
        attr: &str,
    ) -> Result<Option<Value>, DatalogError> {
        let aid = self.attr_id(attr)?;
        let mut pref = [0u8; 12];
        pref[..8].copy_from_slice(&eid.to_be_bytes());
        pref[8..12].copy_from_slice(&aid.to_be_bytes());
        if let Some((k, _)) = self.eav.first_by_prefix(rtxn, &pref)? {
            return Ok(Some(decode_value(&k[12..])?));
        }
        Ok(None)
    }

    /// Alias for `lookup_entity_by_av` (matches Datalevin `d/entid`).
    #[inline]
    pub fn entid(
        &self,
        rtxn: &ReadTxn<'_>,
        attr: &str,
        val: &Value,
    ) -> Result<Option<EntityId>, DatalogError> {
        self.lookup_entity_by_av(rtxn, attr, val)
    }

    pub fn sync(&self) -> Result<(), DatalogError> {
        Ok(self.store.sync()?)
    }

    /// Return all datoms `(eid, attr_name, value)` from the specified index.
    pub fn datoms(
        &self,
        rtxn: &ReadTxn<'_>,
        index: IndexKind,
    ) -> Result<Vec<(EntityId, String, Value)>, DatalogError> {
        let mut out = Vec::new();
        match index {
            IndexKind::Eavt => {
                for item in self.eav.iter(rtxn)? {
                    let (k, _) = item?;
                    if k.len() < 12 {
                        continue;
                    }
                    let eid = u64::from_be_bytes(k[0..8].try_into().unwrap());
                    let aid = u32::from_be_bytes(k[8..12].try_into().unwrap());
                    let val = decode_value(&k[12..])?;
                    if let Some(name) = self.aid_names.get(&aid) {
                        out.push((eid, name.clone(), val));
                    }
                }
            }
            IndexKind::Avet => {
                for item in self.ave.iter(rtxn)? {
                    let (k, _) = item?;
                    if k.len() < 14 {
                        continue;
                    }
                    let aid = u32::from_be_bytes(k[0..4].try_into().unwrap());
                    let eid = decode_ave_entity(&k)?;
                    let (raw_val, _) = dtlv_codec::decode_escaped_bytes(&k[4..k.len() - 8])?;
                    let val = decode_value(&raw_val)?;
                    if let Some(name) = self.aid_names.get(&aid) {
                        out.push((eid, name.clone(), val));
                    }
                }
            }
            IndexKind::Vaet => {
                for item in self.vae.iter(rtxn)? {
                    let (k, _) = item?;
                    if k.len() != 20 {
                        continue;
                    }
                    let target = u64::from_be_bytes(k[0..8].try_into().unwrap());
                    let aid = u32::from_be_bytes(k[8..12].try_into().unwrap());
                    let src = u64::from_be_bytes(k[12..20].try_into().unwrap());
                    if let Some(name) = self.aid_names.get(&aid) {
                        out.push((src, name.clone(), Value::Ref(target)));
                    }
                }
            }
        }
        Ok(out)
    }

    /// Bounded AVE range scan `[start..=end]` for an indexed attribute.
    pub fn index_range(
        &self,
        rtxn: &ReadTxn<'_>,
        attr: &str,
        start: &Value,
        end: &Value,
    ) -> Result<Vec<(EntityId, String, Value)>, DatalogError> {
        let aid = self.attr_id(attr)?;
        let mut s_key = Vec::with_capacity(32);
        let mut e_key = Vec::with_capacity(32);
        encode_av_prefix(aid, start, &mut s_key);
        encode_av_prefix(aid, end, &mut e_key);
        e_key.extend_from_slice(&u64::MAX.to_be_bytes());
        let mut out = Vec::new();
        for item in self.ave.range(
            rtxn,
            &(
                std::ops::Bound::Included(s_key.as_slice()),
                std::ops::Bound::Included(e_key.as_slice()),
            ),
        )? {
            let (k, _) = item?;
            let eid = decode_ave_entity(&k)?;
            let (raw_val, _) = dtlv_codec::decode_escaped_bytes(&k[4..k.len() - 8])?;
            let val = decode_value(&raw_val)?;
            out.push((eid, attr.to_owned(), val));
        }
        Ok(out)
    }

    /// Seek AVE datoms for `attr` starting at `>= start`.
    pub fn seek_datoms(
        &self,
        rtxn: &ReadTxn<'_>,
        attr: &str,
        start: &Value,
    ) -> Result<Vec<(EntityId, String, Value)>, DatalogError> {
        let aid = self.attr_id(attr)?;
        let mut s_key = Vec::with_capacity(32);
        encode_av_prefix(aid, start, &mut s_key);
        let mut out = Vec::new();
        for item in self.ave.range(
            rtxn,
            &(
                std::ops::Bound::Included(s_key.as_slice()),
                std::ops::Bound::Unbounded,
            ),
        )? {
            let (k, _) = item?;
            if k.len() < 14 || u32::from_be_bytes(k[0..4].try_into().unwrap()) != aid {
                break;
            }
            let eid = decode_ave_entity(&k)?;
            let (raw_val, _) = dtlv_codec::decode_escaped_bytes(&k[4..k.len() - 8])?;
            let val = decode_value(&raw_val)?;
            out.push((eid, attr.to_owned(), val));
        }
        Ok(out)
    }

    /// Count entities matching `(attr, val)` via AVE index.
    pub fn count_datoms(
        &self,
        rtxn: &ReadTxn<'_>,
        attr: &str,
        val: &Value,
    ) -> Result<u64, DatalogError> {
        let aid = self.attr_id(attr)?;
        let mut pref = Vec::with_capacity(32);
        encode_av_prefix(aid, val, &mut pref);
        let mut cnt = 0u64;
        for item in self.ave.prefix_iter(rtxn, &pref)? {
            let _ = item?;
            cnt += 1;
        }
        Ok(cnt)
    }

    pub fn add_vec(&self, eid: EntityId, vec: &[f32]) -> Result<(), DatalogError> {
        let mut wtxn = self.store.write_txn()?;
        self.vec_idx.add_vec(&mut wtxn, eid, vec)?;
        wtxn.commit()?;
        Ok(())
    }

    pub fn remove_vec(&self, eid: EntityId) -> Result<(), DatalogError> {
        let mut wtxn = self.store.write_txn()?;
        self.vec_idx.remove_vec(&mut wtxn, eid)?;
        wtxn.commit()?;
        Ok(())
    }

    pub fn search_vec(
        &self,
        rtxn: &ReadTxn<'_>,
        query: &[f32],
        k: usize,
    ) -> Result<Vec<(EntityId, f32)>, DatalogError> {
        Ok(self.vec_idx.search_vec(rtxn, query, k)?)
    }

    /// Get all values for `(eid, attr)` (useful for `:db.cardinality/many`).
    pub fn get_attr_many(
        &self,
        rtxn: &ReadTxn<'_>,
        eid: EntityId,
        attr: &str,
    ) -> Result<Vec<Value>, DatalogError> {
        let aid = self.attr_id(attr)?;
        let mut pref = [0u8; 12];
        pref[..8].copy_from_slice(&eid.to_be_bytes());
        pref[8..12].copy_from_slice(&aid.to_be_bytes());
        let mut out = Vec::new();
        for res in self.eav.prefix_iter(rtxn, &pref)? {
            let (k, _) = res?;
            out.push(decode_value(&k[12..])?);
        }
        Ok(out)
    }

    /// Last WAL record applied to the store (0 if none).
    pub fn applied_lsn(&self) -> Result<u64, DatalogError> {
        let rtxn = self.store.read_txn()?;
        Ok(match self.meta.get(&rtxn, APPLIED_LSN_KEY)? {
            Some(b) if b.len() == 8 => u64::from_be_bytes(b.as_ref().try_into().unwrap()),
            _ => 0,
        })
    }

    /// Opens an LMDB-backed connection with a write-ahead log in directory `dir`. Records the store has not
    /// applied are replayed before the connection is returned, so a crash after a log append loses nothing.
    pub fn open_wal<P: AsRef<Path>, Q: AsRef<Path>>(
        path: P,
        dir: Q,
        schema: Vec<AttrSpec>,
        durability: Durability,
    ) -> Result<Self, DatalogError> {
        let store = KvStore::open(path, 512 * 1024 * 1024, 32)?;
        Self::open_wal_from_store(store, dir, schema, durability)
    }

    /// Opens a `KvStore`-backed connection with a write-ahead log in directory `dir`, replaying any
    /// unapplied records.
    pub fn open_wal_from_store<Q: AsRef<Path>>(
        store: KvStore,
        dir: Q,
        schema: Vec<AttrSpec>,
        durability: Durability,
    ) -> Result<Self, DatalogError> {
        std::fs::create_dir_all(dir.as_ref()).map_err(KvError::from)?;
        let conn = Self::init_from_store(store, schema)?;
        let applied = conn.applied_lsn()?;
        let (log, records) = wal::Wal::open(&dir.as_ref().join("wal.log"), durability, applied)?;
        for (lsn, items) in records {
            if lsn > applied {
                conn.run_tx(&items, Some(lsn))?;
            }
        }
        *conn.wal.lock().unwrap_or_else(|e| e.into_inner()) = Some(log);
        Ok(conn)
    }

    /// Forces logged transactions to disk. Only meaningful for the relaxed profile.
    pub fn sync_wal(&self) -> Result<(), DatalogError> {
        if let Some(log) = self.wal.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            log.sync()?;
        }
        Ok(())
    }

    /// Makes the store durable, then drops the log, which is no longer needed for recovery. Also saves the
    /// vector graph so a restart does not rebuild it.
    pub fn checkpoint(&self) -> Result<(), DatalogError> {
        if let Some(log) = self.wal.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            self.store.sync()?;
            log.truncate()?;
        }
        let mut wtxn = self.store.write_txn()?;
        if self.vec_idx.persist_graph(&mut wtxn)? {
            wtxn.commit()?;
        }
        Ok(())
    }

    /// Sets the path selectors of a named idoc domain (`indexed` is `None` to index every path). Domains are
    /// not persisted: re-apply them on open, as with the schema. Refused once documents are indexed, since the
    /// index would no longer match the selectors.
    pub fn set_idoc_domain(
        &mut self,
        name: &str,
        indexed: Option<Vec<Vec<PathSeg>>>,
        excluded: Vec<Vec<PathSeg>>,
    ) -> Result<(), DatalogError> {
        let rtxn = self.store.read_txn()?;
        if !self.idoc_idx.is_empty(&rtxn)? {
            return Err(DatalogError::Type(
                "idoc domains must be set before documents are indexed".into(),
            ));
        }
        drop(rtxn);
        self.idoc_domains
            .insert(name.to_owned(), IdocDomain { indexed, excluded });
        Ok(())
    }

    /// Analysis settings of the connection's full-text index.
    pub fn fulltext_config(&self) -> FtsConfig {
        self.fts.config()
    }

    /// Changes the full-text analysis settings. Only allowed before any document is indexed.
    pub fn set_fulltext_config(&mut self, cfg: FtsConfig) -> Result<(), DatalogError> {
        let mut wtxn = self.store.write_txn()?;
        self.fts.set_config(&mut wtxn, cfg)?;
        wtxn.commit()?;
        Ok(())
    }

    /// Replaces the full-text analyzer (`None` restores the default). The analyzer is not persisted: register
    /// the same analyzer after every open, before indexing or searching. Changing it after documents are
    /// indexed makes old and new terms disagree (re-index to fix).
    pub fn set_fulltext_analyzer(&mut self, a: Option<dtlv_search::Analyzer>) {
        self.fts.set_analyzer(a);
    }

    /// Evaluates a boolean/phrase full-text query tree, returning `(entity, score)` pairs.
    pub fn fulltext_query(
        &self,
        rtxn: &ReadTxn<'_>,
        query: &FtsQuery,
        limit: usize,
    ) -> Result<Vec<(EntityId, f64)>, DatalogError> {
        Ok(self.fts.search_query(rtxn, query, limit)?)
    }

    pub fn fulltext_search(
        &self,
        rtxn: &ReadTxn<'_>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<(EntityId, f64)>, DatalogError> {
        Ok(self.fts.search(rtxn, query, limit)?)
    }

    /// Largest entity id allocated so far (0 when none).
    pub fn max_eid(&self, rtxn: &ReadTxn<'_>) -> Result<EntityId, DatalogError> {
        Ok(match self.meta.get(rtxn, NEXT_EID_KEY)? {
            Some(b) if b.len() == 8 => {
                u64::from_be_bytes(b.as_ref().try_into().unwrap()).saturating_sub(1)
            }
            _ => 0,
        })
    }

    /// Number of distinct values stored for `attr`.
    pub fn cardinality(&self, rtxn: &ReadTxn<'_>, attr: &str) -> Result<u64, DatalogError> {
        let aid = self.attr_id(attr)?;
        let mut seen: HashSet<Vec<u8>> = HashSet::new();
        for item in self.aev.prefix_iter(rtxn, &aid.to_be_bytes())? {
            let (k, _) = item?;
            if k.len() >= 12 {
                seen.insert(k[12..].to_vec());
            }
        }
        Ok(seen.len() as u64)
    }

    /// Datoms for an indexed `attr` with value `<= start`, in descending value order.
    pub fn rseek_datoms(
        &self,
        rtxn: &ReadTxn<'_>,
        attr: &str,
        start: &Value,
    ) -> Result<Vec<(EntityId, String, Value)>, DatalogError> {
        let aid = self.attr_id(attr)?;
        let mut hi = Vec::with_capacity(32);
        encode_av_prefix(aid, start, &mut hi);
        hi.extend_from_slice(&[0xff; 8]);
        let lo = aid.to_be_bytes();
        let mut out = Vec::new();
        for item in self.ave.range(
            rtxn,
            &(
                std::ops::Bound::Included(&lo[..]),
                std::ops::Bound::Included(hi.as_slice()),
            ),
        )? {
            let (k, _) = item?;
            let eid = decode_ave_entity(&k)?;
            let (raw_val, _) = dtlv_codec::decode_escaped_bytes(&k[4..k.len() - 8])?;
            out.push((eid, attr.to_owned(), decode_value(&raw_val)?));
        }
        out.reverse();
        Ok(out)
    }

    /// Datoms matching the given components; `None` is a wildcard. Uses EAV for a bound entity,
    /// AVE for an indexed `(attr, value)`, and a full EAV scan otherwise.
    pub fn search_datoms(
        &self,
        rtxn: &ReadTxn<'_>,
        e: Option<EntityId>,
        a: Option<&str>,
        v: Option<&Value>,
    ) -> Result<Vec<(EntityId, String, Value)>, DatalogError> {
        let aid = match a {
            Some(name) => Some(self.attr_id(name)?),
            None => None,
        };
        let mut out = Vec::new();
        if let Some(eid) = e {
            let mut pref = eid.to_be_bytes().to_vec();
            if let Some(aid) = aid {
                pref.extend_from_slice(&aid.to_be_bytes());
            }
            for item in self.eav.prefix_iter(rtxn, &pref)? {
                let (k, _) = item?;
                let kaid = u32::from_be_bytes(k[8..12].try_into().unwrap());
                let val = decode_value(&k[12..])?;
                if v.is_none_or(|x| *x == val)
                    && let Some(name) = self.aid_names.get(&kaid)
                {
                    out.push((eid, name.clone(), val));
                }
            }
            return Ok(out);
        }
        let indexed_av = match (aid, v) {
            (Some(aid), Some(val)) if self.attrs.get(&aid).is_some_and(|s| s.index) => {
                Some((aid, val))
            }
            _ => None,
        };
        if let Some((aid, val)) = indexed_av {
            let mut pref = Vec::with_capacity(32);
            encode_av_prefix(aid, val, &mut pref);
            for item in self.ave.prefix_iter(rtxn, &pref)? {
                let (k, _) = item?;
                out.push((
                    decode_ave_entity(&k)?,
                    a.unwrap_or_default().to_owned(),
                    val.clone(),
                ));
            }
            return Ok(out);
        }
        for (eid, name, val) in self.datoms(rtxn, IndexKind::Eavt)? {
            if a.is_none_or(|x| x == name) && v.is_none_or(|x| *x == val) {
                out.push((eid, name, val));
            }
        }
        Ok(out)
    }

    /// Datoms of fulltext-indexed attributes for the entities that match `query`, best match first.
    pub fn fulltext_datoms(
        &self,
        rtxn: &ReadTxn<'_>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<(EntityId, String, Value)>, DatalogError> {
        let mut out = Vec::new();
        for (doc, _) in self.fts.search_docs(rtxn, query, limit)? {
            let eid = dtlv_search::fulltext::doc_entity(&doc);
            let aid = u32::from_be_bytes(doc[8..12].try_into().unwrap());
            let val = decode_value(&doc[12..])?;
            if let Some(name) = self.aid_names.get(&aid) {
                out.push((eid, name.clone(), val));
            }
        }
        Ok(out)
    }

    /// Every `(eid, value, raw EAV key)` stored under `aid`, read inside a write transaction.
    fn scan_attr_rw(
        &self,
        wtxn: &WriteTxn<'_>,
        aid: AttrId,
    ) -> Result<Vec<(EntityId, Value, Vec<u8>)>, DatalogError> {
        let mut out = Vec::new();
        let mut eav_buf = Vec::new();
        for res in self.aev.prefix_iter_rw(wtxn, &aid.to_be_bytes())? {
            let (k, _) = res?;
            if k.len() >= 12 {
                let eid = u64::from_be_bytes(k[4..12].try_into().unwrap());
                let val = decode_value(&k[12..])?;
                encode_eav_key(eid, aid, &val, &mut eav_buf);
                out.push((eid, val, eav_buf.clone()));
            }
        }
        Ok(out)
    }

    /// Adds attributes, deletes attributes (with their datoms), and renames attributes.
    ///
    /// Adding a name that already exists is a no-op when the spec is identical. An existing attribute
    /// may only gain `index` or `fulltext`, which backfills existing datoms. Other property changes are
    /// rejected. Renames keep the internal attribute id, so no datoms are rewritten. Validation runs
    /// before any write, and in-memory state changes only after the commit succeeds.
    pub fn update_schema(
        &mut self,
        add: Vec<AttrSpec>,
        del: &[&str],
        rename: &[(&str, &str)],
    ) -> Result<(), DatalogError> {
        for name in del {
            let aid = self.attr_id(name)?;
            if self
                .tuple_specs
                .iter()
                .any(|(_, _, srcs)| srcs.contains(&aid))
            {
                return Err(DatalogError::Schema(format!(
                    "{name} is a source of a tuple attribute"
                )));
            }
        }
        for (old, new) in rename {
            self.attr_id(old)?;
            let clashes = self.attr_ids.contains_key(*new)
                || add.iter().any(|s| s.name == *new)
                || rename.iter().filter(|(_, n)| n == new).count() > 1;
            if clashes || del.contains(old) {
                return Err(DatalogError::Schema(format!(
                    "cannot rename {old} to {new}"
                )));
            }
        }
        // Each add: (spec, existing aid if the attribute already exists and needs an index/fulltext backfill)
        let mut plan: Vec<(AttrSpec, Option<AttrId>)> = Vec::new();
        for spec in add {
            if spec.tuple_sources.is_some() {
                return Err(DatalogError::Schema(format!(
                    "tuple attribute {} must be declared when the connection is opened",
                    spec.name
                )));
            }
            match self.attr_ids.get(&spec.name).copied() {
                None => plan.push((spec, None)),
                Some(aid) => {
                    let old = self
                        .attrs
                        .get(&aid)
                        .cloned()
                        .unwrap_or_else(|| AttrSpec::new(spec.name.clone()));
                    let same_immutable = old.cardinality == spec.cardinality
                        && old.unique == spec.unique
                        && old.is_component == spec.is_component
                        && old.tuple_sources == spec.tuple_sources
                        && old.idoc == spec.idoc
                        && old.indexed_paths == spec.indexed_paths
                        && old.excluded_paths == spec.excluded_paths
                        && old.idoc_domain == spec.idoc_domain
                        && old.idoc_async == spec.idoc_async;
                    let valid_upgrade = same_immutable
                        && (!old.index || spec.index)
                        && (!old.fulltext || spec.fulltext)
                        && (old.noindex || !spec.noindex);
                    if !valid_upgrade {
                        return Err(DatalogError::Schema(format!(
                            "cannot change the properties of existing attribute {}",
                            spec.name
                        )));
                    }
                    if old.index != spec.index
                        || old.fulltext != spec.fulltext
                        || old.noindex != spec.noindex
                    {
                        plan.push((spec, Some(aid)));
                    }
                }
            }
        }

        let mut wtxn = self.store.write_txn()?;
        let mut next_aid = match self.meta.get_rw(&wtxn, NEXT_AID_KEY)? {
            Some(b) if b.len() == 4 => u32::from_be_bytes(b.as_ref().try_into().unwrap()),
            _ => 1,
        };
        let mut ave_buf = Vec::new();

        // Deletes: drop every datom of the attribute, then its schema entry.
        for name in del {
            let aid = self.attr_ids[*name];
            let spec = self.attrs.get(&aid).cloned();
            for (eid, val, key) in self.scan_attr_rw(&wtxn, aid)? {
                self.eav.delete(&mut wtxn, &key)?;
                self.delete_datom_indexes(&mut wtxn, eid, aid, spec.as_ref(), &val, &mut ave_buf)?;
            }
            let mut key = b"attr:".to_vec();
            key.extend_from_slice(name.as_bytes());
            self.meta.delete(&mut wtxn, &key)?;
            self.meta.delete(&mut wtxn, &attr_spec_key(aid))?;
        }

        // Renames: move the name mapping; the id and datoms stay put.
        for (old, new) in rename {
            let aid = self.attr_ids[*old];
            let mut old_key = b"attr:".to_vec();
            old_key.extend_from_slice(old.as_bytes());
            self.meta.delete(&mut wtxn, &old_key)?;
            let mut new_key = b"attr:".to_vec();
            new_key.extend_from_slice(new.as_bytes());
            self.meta.put(&mut wtxn, &new_key, &aid.to_be_bytes())?;
            if let Some(mut spec) = self.attrs.get(&aid).cloned() {
                spec.name = (*new).to_owned();
                save_attr_spec(&self.meta, &mut wtxn, aid, &spec)?;
            }
        }

        // Adds: new attributes get fresh ids; upgrades backfill their index or fulltext entries.
        let mut new_entries: Vec<(AttrId, AttrSpec)> = Vec::new();
        for (spec, existing) in &plan {
            let aid = match existing {
                Some(aid) => *aid,
                None => {
                    let aid = next_aid;
                    next_aid += 1;
                    let mut key = b"attr:".to_vec();
                    key.extend_from_slice(spec.name.as_bytes());
                    self.meta.put(&mut wtxn, &key, &aid.to_be_bytes())?;
                    aid
                }
            };
            if let Some(old_aid) = existing {
                let old_spec = self.attrs.get(old_aid);
                let need_ave = spec.index && !old_spec.is_some_and(|s| s.index);
                let need_fts = spec.fulltext && !old_spec.is_some_and(|s| s.fulltext);
                if need_ave || need_fts {
                    for (eid, val, _) in self.scan_attr_rw(&wtxn, aid)? {
                        if need_ave {
                            dtlv_codec::encode_ave_key(aid, &val, eid, &mut ave_buf);
                            self.ave.put(&mut wtxn, &ave_buf, &[])?;
                        }
                        if need_fts && let Some(text) = val.as_str() {
                            self.fts
                                .index_entry(&mut wtxn, &fts_key(eid, aid, &val), text)?;
                        }
                    }
                }
            }
            save_attr_spec(&self.meta, &mut wtxn, aid, spec)?;
            new_entries.push((aid, spec.clone()));
        }
        self.meta
            .put(&mut wtxn, NEXT_AID_KEY, &next_aid.to_be_bytes())?;
        wtxn.commit()?;

        // Commit succeeded: mirror the change in memory.
        for name in del {
            let aid = self.attr_ids.remove(*name).expect("validated above");
            self.aid_names.remove(&aid);
            self.attrs.remove(&aid);
            self.tuple_specs.retain(|(_, t, _)| *t != aid);
            self.tuple_targets.remove(&aid);
        }
        for (old, new) in rename {
            let aid = self.attr_ids.remove(*old).expect("validated above");
            self.attr_ids.insert((*new).to_owned(), aid);
            self.aid_names.insert(aid, (*new).to_owned());
            if let Some(spec) = self.attrs.get_mut(&aid) {
                spec.name = (*new).to_owned();
            }
            for entry in &mut self.tuple_specs {
                if entry.1 == aid {
                    entry.0 = (*new).to_owned();
                }
            }
        }
        for (aid, spec) in new_entries {
            self.attr_ids.insert(spec.name.clone(), aid);
            self.aid_names.insert(aid, spec.name.clone());
            self.attrs.insert(aid, spec);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn test_schema() -> Vec<AttrSpec> {
        vec![
            AttrSpec::new(":sec/id").unique_identity(),
            AttrSpec::new(":sec/ticker").unique_identity(),
            AttrSpec::new(":sec/isin").indexed(),
            AttrSpec::new(":sec/name").fulltext(),
            AttrSpec::new(":sec/lot-size"),
            AttrSpec::new(":sec/split-factor"),
        ]
    }

    #[test]
    fn crud_upsert_query_and_reopen() {
        let dir = tempdir().unwrap();
        {
            let conn = Conn::open(dir.path(), test_schema()).unwrap();
            conn.transact(&[TxItem::Assert(
                None,
                vec![
                    (":sec/id".into(), Value::Str("SEC-00000".into())),
                    (":sec/ticker".into(), Value::Str("AAPL".into())),
                    (":sec/isin".into(), Value::Str("US0378331005".into())),
                    (":sec/name".into(), Value::Str("Apple Inc.".into())),
                    (":sec/lot-size".into(), Value::I64(100)),
                    (":sec/split-factor".into(), Value::F64(1.0)),
                ],
            )])
            .unwrap();

            // Upsert via :sec/ticker unique identity
            conn.transact(&[TxItem::Assert(
                None,
                vec![
                    (":sec/ticker".into(), Value::Str("AAPL".into())),
                    (":sec/split-factor".into(), Value::F64(4.0)),
                ],
            )])
            .unwrap();

            let rtxn = conn.read_txn().unwrap();
            let q = Query {
                find: vec!["?isin".into(), "?sf".into()],
                patterns: vec![
                    Pattern::Datom(
                        Term::Var("?e".into()),
                        ":sec/ticker".into(),
                        Term::Val(Value::Str("AAPL".into())),
                    ),
                    Pattern::Datom(
                        Term::Var("?e".into()),
                        ":sec/isin".into(),
                        Term::Var("?isin".into()),
                    ),
                    Pattern::Datom(
                        Term::Var("?e".into()),
                        ":sec/split-factor".into(),
                        Term::Var("?sf".into()),
                    ),
                ],
                preds: vec![],
            };
            let rows = conn.q(&rtxn, &q).unwrap();
            assert_eq!(
                rows,
                vec![vec![Value::Str("US0378331005".into()), Value::F64(4.0)]]
            );

            // Fulltext search via Datalog
            let fts_q = Query {
                find: vec!["?t".into()],
                patterns: vec![
                    Pattern::Fulltext("apple".into(), "?e".into()),
                    Pattern::Datom(
                        Term::Var("?e".into()),
                        ":sec/ticker".into(),
                        Term::Var("?t".into()),
                    ),
                ],
                preds: vec![],
            };
            let fts_rows = conn.q(&rtxn, &fts_q).unwrap();
            assert_eq!(fts_rows, vec![vec![Value::Str("AAPL".into())]]);
        }

        // Reopen from disk and verify persistence
        let conn2 = Conn::open(dir.path(), test_schema()).unwrap();
        let rtxn2 = conn2.read_txn().unwrap();
        let eid = conn2
            .lookup_entity_by_av(&rtxn2, ":sec/ticker", &Value::Str("AAPL".into()))
            .unwrap()
            .unwrap();
        assert_eq!(
            conn2.get_attr(&rtxn2, eid, ":sec/split-factor").unwrap(),
            Some(Value::F64(4.0))
        );
    }

    #[test]
    fn edn_parser_or_not_aggregates_and_recursive_rules() {
        let dir = tempdir().unwrap();
        let mut schema = test_schema();
        schema.push(AttrSpec::new(":sec/exchange").indexed());
        schema.push(AttrSpec::new(":sec/status"));
        schema.push(AttrSpec::new(":corp/parent").indexed());

        let conn = Conn::open(dir.path(), schema).unwrap();
        let ids = conn
            .transact(&[
                TxItem::Assert(
                    None,
                    vec![
                        (":sec/id".into(), Value::Str("SEC-1".into())),
                        (":sec/ticker".into(), Value::Str("AAPL".into())),
                        (":sec/isin".into(), Value::Str("US0378331005".into())),
                        (":sec/name".into(), Value::Str("Apple Inc.".into())),
                        (":sec/exchange".into(), Value::Str("XNAS".into())),
                        (":sec/lot-size".into(), Value::I64(100)),
                        (":sec/status".into(), Value::Str("ACTIVE".into())),
                    ],
                ),
                TxItem::Assert(
                    None,
                    vec![
                        (":sec/id".into(), Value::Str("SEC-2".into())),
                        (":sec/ticker".into(), Value::Str("IBM".into())),
                        (":sec/isin".into(), Value::Str("US4592001014".into())),
                        (":sec/name".into(), Value::Str("IBM Corp".into())),
                        (":sec/exchange".into(), Value::Str("XNYS".into())),
                        (":sec/lot-size".into(), Value::I64(50)),
                        (":sec/status".into(), Value::Str("ACTIVE".into())),
                    ],
                ),
                TxItem::Assert(
                    None,
                    vec![
                        (":sec/id".into(), Value::Str("SEC-3".into())),
                        (":sec/ticker".into(), Value::Str("HALT".into())),
                        (":sec/isin".into(), Value::Str("US0000000003".into())),
                        (":sec/name".into(), Value::Str("Halted Co".into())),
                        (":sec/exchange".into(), Value::Str("XNYS".into())),
                        (":sec/lot-size".into(), Value::I64(10)),
                        (":sec/status".into(), Value::Str("HALTED".into())),
                    ],
                ),
                TxItem::Assert(
                    None,
                    vec![
                        (":sec/id".into(), Value::Str("SEC-4".into())),
                        (":sec/ticker".into(), Value::Str("VOD".into())),
                        (":sec/isin".into(), Value::Str("GB00BH4HKS39".into())),
                        (":sec/name".into(), Value::Str("Vodafone Group".into())),
                        (":sec/exchange".into(), Value::Str("XLON".into())),
                        (":sec/lot-size".into(), Value::I64(1000)),
                        (":sec/status".into(), Value::Str("ACTIVE".into())),
                    ],
                ),
            ])
            .unwrap();

        // Corporate hierarchy: SEC-1 -> SEC-2 -> SEC-3 (parent chain)
        conn.transact(&[
            TxItem::Assert(
                Some(ids[1]),
                vec![(":corp/parent".into(), Value::Ref(ids[0]))],
            ),
            TxItem::Assert(
                Some(ids[2]),
                vec![(":corp/parent".into(), Value::Ref(ids[1]))],
            ),
        ])
        .unwrap();

        let rtxn = conn.read_txn().unwrap();

        // 1. Scalar :find with :in
        let res = conn
            .q_str(
                &rtxn,
                r#"[:find ?isin . :in $ ?t :where [?e :sec/ticker ?t] [?e :sec/isin ?isin]]"#,
                &[Value::Str("AAPL".into())],
            )
            .unwrap();
        assert_eq!(
            res,
            QueryResult::Scalar(Some(Value::Str("US0378331005".into())))
        );

        // 2. `or` + `not` + collection :find
        let res = conn
            .q_str(
                &rtxn,
                r#"[:find [?t ...]
                    :where
                    (or [?e :sec/exchange "XNAS"]
                        [?e :sec/exchange "XNYS"])
                    (not [?e :sec/status "HALTED"])
                    [?e :sec/ticker ?t]]"#,
                &[],
            )
            .unwrap();
        if let QueryResult::Coll(mut tickers) = res {
            tickers.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
            assert_eq!(
                tickers,
                vec![Value::Str("AAPL".into()), Value::Str("IBM".into())]
            );
        } else {
            panic!("expected Coll");
        }

        // 3. Aggregates: count and sum(lot-size) by exchange
        let res = conn
            .q_str(
                &rtxn,
                r#"[:find ?ex (count ?e) (sum ?lot)
                    :where
                    [?e :sec/exchange ?ex]
                    [?e :sec/lot-size ?lot]]"#,
                &[],
            )
            .unwrap();
        if let QueryResult::Rel(rows) = res {
            assert!(rows.contains(&vec![
                Value::Str("XNAS".into()),
                Value::I64(1),
                Value::I64(100)
            ]));
            assert!(rows.contains(&vec![
                Value::Str("XNYS".into()),
                Value::I64(2),
                Value::I64(60)
            ]));
            assert!(rows.contains(&vec![
                Value::Str("XLON".into()),
                Value::I64(1),
                Value::I64(1000)
            ]));
        } else {
            panic!("expected Rel");
        }

        // 4. Recursive rules: transitive corporate ownership (ancestor ?anc ?sub)
        let rules = r#"[
            [(ancestor ?anc ?sub)
             [?sub :corp/parent ?anc]]
            [(ancestor ?anc ?sub)
             [?mid :corp/parent ?anc]
             (ancestor ?mid ?sub)]
        ]"#;
        let res = conn
            .q_str_with_rules(
                &rtxn,
                r#"[:find [?t ...]
                    :in $ ?root-ticker
                    :where
                    [?root :sec/ticker ?root-ticker]
                    (ancestor ?root ?sub)
                    [?sub :sec/ticker ?t]]"#,
                &[Value::Str("AAPL".into())],
                rules,
            )
            .unwrap();
        if let QueryResult::Coll(mut subs) = res {
            subs.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
            assert_eq!(
                subs,
                vec![Value::Str("HALT".into()), Value::Str("IBM".into())]
            );
        } else {
            panic!("expected Coll");
        }

        // 5. Fulltext via EDN string
        let res = conn
            .q_str(
                &rtxn,
                r#"[:find ?t . :where [(fulltext $ "apple") [[?e _ _]]] [?e :sec/ticker ?t]]"#,
                &[],
            )
            .unwrap();
        assert_eq!(res, QueryResult::Scalar(Some(Value::Str("AAPL".into()))));
    }

    #[test]
    fn completeness_pull_tempids_components_and_vector_test() {
        let dir = tempdir().unwrap();
        let mut schema = test_schema();
        schema.push(AttrSpec::new(":sec/tag").many().indexed());
        schema.push(AttrSpec::new(":sec/venue").component());
        schema.push(AttrSpec::new(":venue/mic").unique_value());
        schema.push(AttrSpec::new(":venue/country"));

        let conn = Conn::open(dir.path(), schema).unwrap();

        // 1. Tempid + component + cardinality/many
        let ids = conn
            .transact(&[
                TxItem::AssertRef(
                    EntityRef::TempId("v1".into()),
                    vec![
                        (":venue/mic".into(), TxVal::Val(Value::Str("XNAS".into()))),
                        (":venue/country".into(), TxVal::Val(Value::Str("US".into()))),
                    ],
                ),
                TxItem::AssertRef(
                    EntityRef::TempId("s1".into()),
                    vec![
                        (":sec/id".into(), TxVal::Val(Value::Str("SEC-1".into()))),
                        (":sec/ticker".into(), TxVal::Val(Value::Str("AAPL".into()))),
                        (
                            ":sec/isin".into(),
                            TxVal::Val(Value::Str("US0378331005".into())),
                        ),
                        (
                            ":sec/name".into(),
                            TxVal::Val(Value::Str("Apple Inc.".into())),
                        ),
                        (":sec/tag".into(), TxVal::Val(Value::Str("TECH".into()))),
                        (":sec/tag".into(), TxVal::Val(Value::Str("SP500".into()))),
                        (":sec/venue".into(), TxVal::TempRef("v1".into())),
                    ],
                ),
            ])
            .unwrap();
        let venue_eid = ids[0];
        let sec_eid = ids[1];

        // 2. Unique::Value conflict check
        let dup_err = conn.transact(&[TxItem::Assert(
            None,
            vec![(":venue/mic".into(), Value::Str("XNAS".into()))],
        )]);
        assert!(matches!(dup_err, Err(DatalogError::UniqueViolation { .. })));

        // 3. Full pull_pattern: nested, cardinality/many, reverse :_sec/venue
        {
            let rtxn = conn.read_txn().unwrap();
            let pulled = conn
                .pull_pattern(
                    &rtxn,
                    sec_eid,
                    &[
                        PullSelector::Attr(":sec/ticker".into()),
                        PullSelector::Attr(":sec/tag".into()),
                        PullSelector::Nested(":sec/venue".into(), vec![PullSelector::All]),
                    ],
                )
                .unwrap();
            assert_eq!(
                pulled.get(":sec/ticker"),
                Some(&PullValue::Single(Value::Str("AAPL".into())))
            );
            assert_eq!(
                pulled.get(":sec/tag"),
                Some(&PullValue::Many(vec![
                    Value::Str("SP500".into()),
                    Value::Str("TECH".into()),
                ]))
            );
            assert!(matches!(pulled.get(":sec/venue"), Some(PullValue::Map(_))));

            // Reverse pull on venue_eid
            let rev = conn
                .pull_pattern(
                    &rtxn,
                    venue_eid,
                    &[PullSelector::Reverse(":sec/venue".into())],
                )
                .unwrap();
            assert_eq!(
                rev.get(":_sec/venue"),
                Some(&PullValue::Many(vec![Value::Ref(sec_eid)]))
            );

            // or-join & not-join
            let oj = conn
                .q_str(
                    &rtxn,
                    r#"[:find ?t . :where (or-join [?e ?t] [?e :sec/ticker ?t]) (not-join [?e] [?e :sec/ticker "MSFT"])]"#,
                    &[],
                )
                .unwrap();
            assert_eq!(oj, QueryResult::Scalar(Some(Value::Str("AAPL".into()))));

            // datoms(Eavt)
            assert!(!conn.datoms(&rtxn, IndexKind::Eavt).unwrap().is_empty());
        }

        // 4. Vector search integration
        conn.add_vec(sec_eid, &[1.0, 0.0, 0.0]).unwrap();
        {
            let rtxn = conn.read_txn().unwrap();
            let vhits = conn.search_vec(&rtxn, &[0.95, 0.05, 0.0], 1).unwrap();
            assert_eq!(vhits.len(), 1);
            assert_eq!(vhits[0].0, sec_eid);
        }

        // 5. Component cascade delete: retracting sec_eid also retracts venue_eid & FTS
        conn.transact(&[TxItem::RetractEntity(sec_eid)]).unwrap();
        let rtxn2 = conn.read_txn().unwrap();
        assert_eq!(
            conn.get_attr(&rtxn2, venue_eid, ":venue/mic").unwrap(),
            None
        );
        assert!(conn.fulltext_search(&rtxn2, "apple", 5).unwrap().is_empty());
    }
}

#[cfg(test)]
mod wal_abort_tests {
    use super::*;
    use tempfile::tempdir;

    fn schema() -> Vec<AttrSpec> {
        vec![AttrSpec::new(":w/name").unique_identity()]
    }

    fn name(n: &str) -> TxItem {
        TxItem::Assert(None, vec![(":w/name".into(), Value::Str(n.into()))])
    }

    #[test]
    fn a_failed_store_commit_after_logging_is_marked_aborted_and_never_replayed() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("db");
        let conn = Conn::open_wal(&db, dir.path(), schema(), Durability::Strict).unwrap();
        conn.transact(&[name("kept")]).unwrap();

        // The next store commit fails after its record is appended.
        FAIL_NEXT_COMMIT.with(|c| c.set(true));
        let err = conn.transact(&[name("lost")]);
        assert!(matches!(err, Err(DatalogError::Kv(_))), "got {err:?}");

        // The failed transaction is not visible, and the log now holds an abort marker for it.
        let rtxn = conn.read_txn().unwrap();
        assert_eq!(
            conn.lookup_entity_by_av(&rtxn, ":w/name", &Value::Str("lost".into()))
                .unwrap(),
            None
        );
        drop(rtxn);
        let records = read_wal_records(&dir.path().join("wal.log")).unwrap();
        assert_eq!(
            records.len(),
            1,
            "only the committed transaction is replayable"
        );

        // The connection keeps working after the failure.
        conn.transact(&[name("after")]).unwrap();
        drop(conn);

        // After a restart, replay applies the committed records and skips the aborted one.
        let conn = Conn::open_wal(&db, dir.path(), schema(), Durability::Strict).unwrap();
        let rtxn = conn.read_txn().unwrap();
        let has = |n: &str| {
            conn.lookup_entity_by_av(&rtxn, ":w/name", &Value::Str(n.into()))
                .unwrap()
                .is_some()
        };
        assert!(has("kept"));
        assert!(has("after"));
        assert!(
            !has("lost"),
            "aborted transaction was replayed after restart"
        );
    }

    #[test]
    fn a_failed_wal_abort_after_failed_commit_returns_wal_error() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("db");
        let conn = Conn::open_wal(&db, dir.path(), schema(), Durability::Strict).unwrap();
        FAIL_NEXT_COMMIT.with(|c| c.set(true));
        wal::FAIL_NEXT_ABORT.with(|c| c.set(true));
        let err = conn.transact(&[name("lost")]);
        assert!(matches!(err, Err(DatalogError::Wal(_))), "got {err:?}");
    }
}
