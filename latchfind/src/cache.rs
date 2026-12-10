//! CCC result cache.
//!
//! A CCC's truth table and edge pattern depend only on its *shape*: device
//! kinds, polarities, sizes and how terminals connect (local nets, rails,
//! inputs by position). Every instance of the same cell has the same shape, so
//! the expensive switch-level enumeration runs once per unique shape.
//!
//! The cache can be saved to disk and loaded on the next run: unchanged cells
//! hit, a changed cell produces a new shape and is the only thing evaluated
//! again (incremental update). Entries are keyed by the full signature bytes,
//! so there are no hash collisions. Format: `LFC2`, then entries; any format or
//! evaluator change bumps `VERSION`, which invalidates old files.

use crate::circuit::{Pol, Table, Val};
use crate::fx::FxHashMap as HashMap;
use std::io::{Read, Write};
use std::sync::Arc;

const MAGIC: &[u8; 4] = b"LFC2";
/// Bump when the evaluator or the signature encoding changes.
pub const VERSION: u32 = 6; // 3: sizes not used; 4: a resistor conducts like a MOS, a fight is X; 5: X-device influence edges; 6: inputs that are CCC nets in the signature

#[derive(Debug, Clone)]
pub struct Shape {
    /// None = opaque (too many inputs to tabulate)
    pub table: Option<Arc<Table>>,
    /// (input index, output index, polarity, weak)
    pub edges: Vec<(u16, u16, Pol, bool)>,
    /// output indices that can float (Z)
    pub z_outs: Vec<u16>,
    /// output indices that depend on themselves (diode-connected)
    pub self_outs: Vec<u16>,
}

#[derive(Default)]
pub struct CccCache {
    map: HashMap<Vec<u8>, Arc<Shape>>,
    pub hits: usize,
    pub misses: usize,
    pub loaded: usize,
}

impl CccCache {
    pub fn get(&mut self, sig: &[u8]) -> Option<Arc<Shape>> {
        let r = self.map.get(sig).cloned();
        if r.is_some() {
            self.hits += 1;
        } else {
            self.misses += 1;
        }
        r
    }
    pub fn insert(&mut self, sig: Vec<u8>, s: Arc<Shape>) {
        self.map.insert(sig, s);
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn save(&self, path: &str) -> std::io::Result<()> {
        let mut w = std::io::BufWriter::new(std::fs::File::create(path)?);
        w.write_all(MAGIC)?;
        w.write_all(&VERSION.to_le_bytes())?;
        w.write_all(&(self.map.len() as u64).to_le_bytes())?;
        for (sig, s) in &self.map {
            put_bytes(&mut w, sig)?;
            match &s.table {
                None => w.write_all(&[0])?,
                Some(t) => {
                    w.write_all(&[1])?;
                    let v: Vec<u8> = t.vals.iter().map(|x| val_u8(*x)).collect();
                    put_bytes(&mut w, &v)?;
                }
            }
            w.write_all(&(s.edges.len() as u32).to_le_bytes())?;
            for &(i, o, p, wk) in &s.edges {
                w.write_all(&i.to_le_bytes())?;
                w.write_all(&o.to_le_bytes())?;
                w.write_all(&[pol_u8(p), wk as u8])?;
            }
            for list in [&s.z_outs, &s.self_outs] {
                w.write_all(&(list.len() as u32).to_le_bytes())?;
                for x in list {
                    w.write_all(&x.to_le_bytes())?;
                }
            }
        }
        w.flush()
    }

    /// Missing file = empty cache. Wrong magic/version = empty cache (stale).
    pub fn load(path: &str) -> std::io::Result<CccCache> {
        let mut c = CccCache::default();
        let mut buf = vec![];
        match std::fs::File::open(path) {
            Ok(mut f) => f.read_to_end(&mut buf)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(c),
            Err(e) => return Err(e),
        };
        let mut r = Reader { b: &buf, p: 0 };
        if r.take(4).ok() != Some(&MAGIC[..]) || r.u32().ok() != Some(VERSION) {
            return Ok(c);
        }
        let parse = |r: &mut Reader, c: &mut CccCache| -> Result<(), ()> {
            let n = r.u64()?;
            for _ in 0..n {
                let sig = r.bytes()?.to_vec();
                let table = match r.take(1)?[0] {
                    0 => None,
                    _ => Some(Arc::new(Table { vals: r.bytes()?.iter().map(|&x| u8_val(x)).collect() })),
                };
                let ne = r.u32()?;
                let mut edges = Vec::with_capacity(ne as usize);
                for _ in 0..ne {
                    let i = r.u16()?;
                    let o = r.u16()?;
                    let pw = r.take(2)?;
                    edges.push((i, o, u8_pol(pw[0]), pw[1] != 0));
                }
                let mut lists = [vec![], vec![]];
                for l in lists.iter_mut() {
                    let n = r.u32()?;
                    for _ in 0..n {
                        l.push(r.u16()?);
                    }
                }
                let [z_outs, self_outs] = lists;
                c.map.insert(sig, Arc::new(Shape { table, edges, z_outs, self_outs }));
            }
            Ok(())
        };
        if parse(&mut r, &mut c).is_err() {
            return Ok(CccCache::default()); // truncated/corrupt: start fresh
        }
        c.loaded = c.map.len();
        Ok(c)
    }
}

pub(crate) fn put_bytes(w: &mut impl Write, b: &[u8]) -> std::io::Result<()> {
    w.write_all(&(b.len() as u32).to_le_bytes())?;
    w.write_all(b)
}

pub(crate) struct Reader<'a> {
    pub(crate) b: &'a [u8],
    pub(crate) p: usize,
}
impl<'a> Reader<'a> {
    pub(crate) fn take(&mut self, n: usize) -> Result<&'a [u8], ()> {
        let s = self.b.get(self.p..self.p + n).ok_or(())?;
        self.p += n;
        Ok(s)
    }
    pub(crate) fn u16(&mut self) -> Result<u16, ()> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    pub(crate) fn u32(&mut self) -> Result<u32, ()> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    pub(crate) fn u64(&mut self) -> Result<u64, ()> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    pub(crate) fn bytes(&mut self) -> Result<&'a [u8], ()> {
        let n = self.u32()? as usize;
        self.take(n)
    }
}

fn val_u8(v: Val) -> u8 {
    match v {
        Val::Zero => 0,
        Val::One => 1,
        Val::Z => 2,
        Val::X => 3,
    }
}
fn u8_val(x: u8) -> Val {
    match x {
        0 => Val::Zero,
        1 => Val::One,
        2 => Val::Z,
        _ => Val::X,
    }
}
fn pol_u8(p: Pol) -> u8 {
    match p {
        Pol::Pos => 0,
        Pol::Neg => 1,
        Pol::Bin => 2,
        Pol::Unk => 3,
    }
}
fn u8_pol(x: u8) -> Pol {
    match x {
        0 => Pol::Pos,
        1 => Pol::Neg,
        2 => Pol::Bin,
        _ => Pol::Unk,
    }
}
