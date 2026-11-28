//! In-memory HNSW graph (Malkov & Yashunin) over `(EntityId, vector)` pairs.
//!
//! The graph is a cache built from the persisted vectors; `VectorIndex` rebuilds it when the stored
//! version changes. Levels come from a hash of the entity id, so builds are deterministic.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

use dtlv_codec::EntityId;

use crate::{Metric, compute_distance};

const M: usize = 16;
const M_MAX0: usize = 2 * M;
const EF_CONSTRUCTION: usize = 100;

/// Total-order wrapper so distances can live in heaps.
#[derive(Clone, Copy, PartialEq)]
struct Dist(f32);

impl Eq for Dist {}

impl PartialOrd for Dist {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Dist {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.partial_cmp(&other.0).unwrap_or(Ordering::Equal)
    }
}

pub struct Hnsw {
    metric: Metric,
    ids: Vec<EntityId>,
    vecs: Vec<Vec<f32>>,
    /// `links[node][layer]` lists neighbor node indices.
    links: Vec<Vec<Vec<u32>>>,
    entry: Option<u32>,
    max_level: usize,
    /// `alive[node]` is false once the node has been removed or replaced (tombstone).
    alive: Vec<bool>,
    /// The live node for each entity.
    slot: HashMap<EntityId, u32>,
    dead: usize,
}

/// splitmix64 hash, mapped to a level with the usual `floor(-ln(u) / ln(M))` distribution.
fn level_for(eid: EntityId) -> usize {
    let mut z = eid.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    let u = ((z >> 11) as f64 + 1.0) / ((1u64 << 53) as f64 + 1.0);
    let ml = 1.0 / (M as f64).ln();
    (-u.ln() * ml).floor() as usize
}

impl Hnsw {
    /// Builds the graph, inserting entities in id order so the result does not depend on storage order.
    pub fn build(metric: Metric, mut items: Vec<(EntityId, Vec<f32>)>) -> Self {
        items.sort_by_key(|(eid, _)| *eid);
        let mut g = Hnsw {
            metric,
            ids: Vec::new(),
            vecs: Vec::new(),
            links: Vec::new(),
            entry: None,
            max_level: 0,
            alive: Vec::new(),
            slot: HashMap::new(),
            dead: 0,
        };
        for (eid, vec) in items {
            g.upsert(eid, vec);
        }
        g
    }

    /// Inserts or replaces the vector of `eid`. A replaced node stays in the graph as a tombstone.
    pub fn upsert(&mut self, eid: EntityId, vec: Vec<f32>) {
        if let Some(old) = self.slot.get(&eid).copied() {
            self.alive[old as usize] = false;
            self.dead += 1;
        }
        let node = self.ids.len() as u32;
        self.insert(eid, vec);
        self.alive.push(true);
        self.slot.insert(eid, node);
    }

    /// Tombstones the vector of `eid`, if it has one.
    pub fn remove(&mut self, eid: EntityId) {
        if let Some(node) = self.slot.remove(&eid) {
            self.alive[node as usize] = false;
            self.dead += 1;
        }
    }

    pub fn live_len(&self) -> usize {
        self.slot.len()
    }

    /// Tombstones pile up until a rebuild is cheaper than searching past them.
    pub fn needs_compaction(&self) -> bool {
        self.dead > 1000 && self.dead > self.slot.len()
    }

    fn dist(&self, q: &[f32], node: u32) -> f32 {
        compute_distance(self.metric, q, &self.vecs[node as usize])
    }

    fn insert(&mut self, eid: EntityId, vec: Vec<f32>) {
        let level = level_for(eid);
        let node = self.ids.len() as u32;
        self.ids.push(eid);
        self.vecs.push(vec);
        self.links.push(vec![Vec::new(); level + 1]);

        let Some(mut ep) = self.entry else {
            self.entry = Some(node);
            self.max_level = level;
            return;
        };
        let q = self.vecs[node as usize].clone();
        for lc in (level + 1..=self.max_level).rev() {
            ep = self.greedy(&q, ep, lc);
        }
        for lc in (0..=level.min(self.max_level)).rev() {
            let cands = self.search_layer(&q, &[ep], EF_CONSTRUCTION, lc);
            let m_max = if lc == 0 { M_MAX0 } else { M };
            let chosen: Vec<u32> = cands.iter().take(M).map(|&(_, n)| n).collect();
            self.links[node as usize][lc] = chosen.clone();
            for &nb in &chosen {
                self.links[nb as usize][lc].push(node);
                if self.links[nb as usize][lc].len() > m_max {
                    self.prune(nb, lc, m_max);
                }
            }
            if let Some(&(_, best)) = cands.first() {
                ep = best;
            }
        }
        if level > self.max_level {
            self.max_level = level;
            self.entry = Some(node);
        }
    }

    /// Keeps the `m_max` neighbors of `node` closest to it without cloning `vecs`.
    fn prune(&mut self, node: u32, lc: usize, m_max: usize) {
        let base = &self.vecs[node as usize];
        let mut scored: Vec<(Dist, u32)> = self.links[node as usize][lc]
            .iter()
            .map(|&n| {
                (
                    Dist(compute_distance(self.metric, base, &self.vecs[n as usize])),
                    n,
                )
            })
            .collect();
        scored.sort();
        scored.truncate(m_max);
        self.links[node as usize][lc] = scored.into_iter().map(|(_, n)| n).collect();
    }

    fn greedy(&self, q: &[f32], mut ep: u32, lc: usize) -> u32 {
        let mut best = self.dist(q, ep);
        loop {
            let mut moved = false;
            for &nb in &self.links[ep as usize][lc] {
                let d = self.dist(q, nb);
                if d < best {
                    best = d;
                    ep = nb;
                    moved = true;
                }
            }
            if !moved {
                return ep;
            }
        }
    }

    /// Beam search on one layer. Returns `(distance, node)` sorted ascending, at most `ef` long.
    fn search_layer(&self, q: &[f32], entries: &[u32], ef: usize, lc: usize) -> Vec<(f32, u32)> {
        let mut visited: HashSet<u32> = entries.iter().copied().collect();
        // Min-heap of candidates to expand, max-heap of current best results.
        let mut candidates: BinaryHeap<std::cmp::Reverse<(Dist, u32)>> = BinaryHeap::new();
        let mut results: BinaryHeap<(Dist, u32)> = BinaryHeap::new();
        for &e in entries {
            let d = Dist(self.dist(q, e));
            candidates.push(std::cmp::Reverse((d, e)));
            results.push((d, e));
        }
        while let Some(std::cmp::Reverse((d, c))) = candidates.pop() {
            let worst = results.peek().map(|r| r.0).unwrap_or(d);
            if d > worst && results.len() >= ef {
                break;
            }
            for &nb in &self.links[c as usize][lc] {
                if !visited.insert(nb) {
                    continue;
                }
                let nd = Dist(self.dist(q, nb));
                let worst = results.peek().map(|r| r.0).unwrap_or(nd);
                if results.len() < ef || nd < worst {
                    candidates.push(std::cmp::Reverse((nd, nb)));
                    results.push((nd, nb));
                    if results.len() > ef {
                        results.pop();
                    }
                }
            }
        }
        let mut out: Vec<(f32, u32)> = results.into_iter().map(|(d, n)| (d.0, n)).collect();
        out.sort_by(|a, b| {
            a.0.partial_cmp(&b.0)
                .unwrap_or(Ordering::Equal)
                .then(a.1.cmp(&b.1))
        });
        out
    }

    /// Approximate top-`k` `(EntityId, distance)` sorted ascending.
    pub fn search(&self, q: &[f32], k: usize, ef: usize) -> Vec<(EntityId, f32)> {
        let Some(mut ep) = self.entry else {
            return Vec::new();
        };
        for lc in (1..=self.max_level).rev() {
            ep = self.greedy(q, ep, lc);
        }
        // Tombstones take slots in the beam, so widen it by the number of dead nodes.
        let ef = ef.max(k) + self.dead.min(2000);
        self.search_layer(q, &[ep], ef, 0)
            .into_iter()
            .filter(|&(_, n)| self.alive[n as usize])
            .take(k)
            .map(|(d, n)| (self.ids[n as usize], d))
            .collect()
    }
}

const FORMAT: u8 = 1;

fn metric_byte(metric: Metric) -> u8 {
    match metric {
        Metric::Cosine => 0,
        Metric::Euclidean => 1,
        Metric::DotProduct => 2,
    }
}

/// Bounds-checked little-endian reader for `Hnsw::from_bytes`.
struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.b.get(self.at..end)?;
        self.at = end;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|s| s[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
}

impl Hnsw {
    /// Serializes the graph, tombstones included, so `from_bytes` restores it exactly.
    pub fn to_bytes(&self) -> Vec<u8> {
        let dim = self.vecs.first().map_or(0, Vec::len);
        let mut out = vec![FORMAT, metric_byte(self.metric)];
        out.extend_from_slice(&(self.ids.len() as u32).to_le_bytes());
        out.extend_from_slice(&(dim as u32).to_le_bytes());
        out.extend_from_slice(&self.entry.unwrap_or(u32::MAX).to_le_bytes());
        out.extend_from_slice(&(self.max_level as u32).to_le_bytes());
        out.extend_from_slice(&(self.dead as u32).to_le_bytes());
        for i in 0..self.ids.len() {
            out.extend_from_slice(&self.ids[i].to_le_bytes());
            out.push(u8::from(self.alive[i]));
            for f in &self.vecs[i] {
                out.extend_from_slice(&f.to_le_bytes());
            }
            out.extend_from_slice(&(self.links[i].len() as u32).to_le_bytes());
            for layer in &self.links[i] {
                out.extend_from_slice(&(layer.len() as u32).to_le_bytes());
                for n in layer {
                    out.extend_from_slice(&n.to_le_bytes());
                }
            }
        }
        out
    }

    /// Restores a graph written by `to_bytes`. Returns `None` for anything malformed, so callers can rebuild.
    pub fn from_bytes(metric: Metric, b: &[u8]) -> Option<Hnsw> {
        let mut r = Reader { b, at: 0 };
        if r.u8()? != FORMAT || r.u8()? != metric_byte(metric) {
            return None;
        }
        let n = r.u32()? as usize;
        let dim = r.u32()? as usize;
        let entry = match r.u32()? {
            u32::MAX => None,
            e => Some(e),
        };
        if entry.is_some_and(|e| e as usize >= n) {
            return None;
        }
        let max_level = r.u32()? as usize;
        let dead = r.u32()? as usize;
        let mut g = Hnsw {
            metric,
            ids: Vec::new(),
            vecs: Vec::new(),
            links: Vec::new(),
            entry,
            max_level,
            alive: Vec::new(),
            slot: HashMap::new(),
            dead,
        };
        for i in 0..n {
            let eid = r.u64()?;
            let live = match r.u8()? {
                0 => false,
                1 => true,
                _ => return None,
            };
            let mut vec = Vec::new();
            for _ in 0..dim {
                vec.push(r.f32()?);
            }
            let layers = r.u32()? as usize;
            let mut node_links = Vec::new();
            for _ in 0..layers {
                let count = r.u32()? as usize;
                let mut layer = Vec::new();
                for _ in 0..count {
                    let nb = r.u32()?;
                    if nb as usize >= n {
                        return None;
                    }
                    layer.push(nb);
                }
                node_links.push(layer);
            }
            if live && g.slot.insert(eid, i as u32).is_some() {
                return None;
            }
            g.ids.push(eid);
            g.vecs.push(vec);
            g.links.push(node_links);
            g.alive.push(live);
        }
        if r.at != b.len() {
            return None;
        }
        Some(g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Hnsw {
        let items: Vec<(EntityId, Vec<f32>)> = (1..=80u64)
            .map(|e| {
                (
                    e,
                    vec![
                        (e as f32 * 0.37).sin() * 10.0,
                        (e as f32 * 0.11).cos() * 10.0,
                    ],
                )
            })
            .collect();
        let mut g = Hnsw::build(Metric::Euclidean, items);
        g.remove(7);
        g.upsert(9, vec![3.0, 4.0]);
        g
    }

    #[test]
    fn bytes_roundtrip_and_truncation() {
        let g = sample();
        let bytes = g.to_bytes();
        let back = Hnsw::from_bytes(Metric::Euclidean, &bytes).expect("roundtrip");
        for q in [[0.5_f32, 0.5], [-4.0, 9.0], [3.0, 4.0]] {
            assert_eq!(g.search(&q, 5, 32), back.search(&q, 5, 32));
        }
        assert!(Hnsw::from_bytes(Metric::Cosine, &bytes).is_none());
        for len in 0..bytes.len() {
            assert!(
                Hnsw::from_bytes(Metric::Euclidean, &bytes[..len]).is_none(),
                "len {len}"
            );
        }
        let mut long = bytes.clone();
        long.push(0);
        assert!(Hnsw::from_bytes(Metric::Euclidean, &long).is_none());
    }
}
