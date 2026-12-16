//! `flightzen fmt --migrate`: fold `# flattened:` marker runs — emitted by
//! `import --flatten` — back into `[[type]]` records.
//!
//! A marker comment `# flattened: <Type> <path> <span>` precedes each
//! flattened member table. `path` is the `.`-joined member chain of the
//! inlined container with `[i]` for array elements (`.` and `[` never
//! appear in member names — FZ023). A container subtree folds only when
//! every instance agrees and every descendant folds too; anything else
//! stays flat and keeps its markers.

use crate::dict;
use crate::model::{member_bits_in, *};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// What `fmt --migrate` produced: the migrated dictionary plus the
/// `(owner, member)` markers it consumed (the caller drops their comment
/// lines; unconsumed markers stay so the file can be migrated later).
#[derive(Debug)]
pub struct Migration {
    pub dictionary: Dictionary,
    pub consumed: BTreeSet<(String, String)>,
}

/// One `# flattened:` marker found in the source.
#[derive(Debug)]
struct Mark {
    /// Line index of the `# flattened:` comment (0-based).
    line: usize,
    /// `"packet:Name"` / `"command:Name"`.
    owner: String,
    member: String,
    ty: String,
    path: String,
    span: u64,
}

/// Scans TOML source for `# flattened:` markers. Mirrors the emitter: a
/// marker comment applies to the next `[[packet.field]]` or
/// `[[command.arg]]` table's `name`.
fn scan_marks(src: &str) -> Vec<Mark> {
    let mut marks = Vec::new();
    let mut owner = String::new();
    let mut owner_kind = String::new();
    let mut want: Option<&'static str> = None;
    let mut pending: Option<(usize, String, String, u64)> = None;
    for (ln, line) in src.lines().enumerate() {
        let t = line.trim_start();
        if t == "[[packet]]" || t == "[[command]]" {
            want = Some("owner");
            pending = None;
            if let Some(v) = t.strip_prefix("[[").and_then(|r| r.split(']').next()) {
                owner_kind = v.to_string();
            }
        } else if t == "[[packet.field]]" || t == "[[command.arg]]" {
            want = Some("member");
        } else if t.starts_with("[[") {
            want = None;
            pending = None;
        } else if let Some(rest) = t.strip_prefix("# flattened:") {
            let mut it = rest.split_whitespace();
            if let (Some(ty), Some(path)) = (it.next(), it.next()) {
                pending = Some((
                    ln,
                    ty.to_string(),
                    path.to_string(),
                    it.next().and_then(|s| s.parse().ok()).unwrap_or(0),
                ));
            }
        }
        if want == Some("owner") && t.starts_with("name") {
            if let Some(v) = t.split_once('"').and_then(|(_, r)| r.split_once('"')) {
                owner = format!("{owner_kind}:{}", v.0);
            }
            want = None;
        } else if want == Some("member") && t.starts_with("name") {
            if let (Some(p), Some(v)) = (
                pending.take(),
                t.split_once('"').and_then(|(_, r)| r.split_once('"')),
            ) {
                marks.push(Mark {
                    line: p.0,
                    owner: owner.clone(),
                    member: v.0.to_string(),
                    ty: p.1,
                    path: p.2,
                    span: p.3,
                });
            }
            want = None;
        }
    }
    marks
}

/// `a.b[0]` → segments `(name, [indices])`; the normalized path joins
/// segment names with `.`.
type PathSegs = Vec<(String, Vec<u32>)>;

fn parse_path(path: &str) -> Option<(PathSegs, String)> {
    let mut segs = Vec::new();
    for seg in path.split('.') {
        let (name, mut rest) = match seg.find('[') {
            Some(i) => (&seg[..i], &seg[i..]),
            None => (seg, ""),
        };
        if name.is_empty() {
            return None;
        }
        let mut idx = Vec::new();
        while let Some(r) = rest.strip_prefix('[') {
            let end = r.find(']')?;
            idx.push(r[..end].parse().ok()?);
            rest = &r[end + 1..];
        }
        if !rest.is_empty() {
            return None;
        }
        segs.push((name.to_string(), idx));
    }
    if segs.is_empty() {
        return None;
    }
    let norm = segs
        .iter()
        .map(|(n, _)| n.as_str())
        .collect::<Vec<_>>()
        .join(".");
    Some((segs, norm))
}

/// `a.b[0]` → `a_b_0`: the prefix flattened member names carry.
fn underscore(path: &str) -> String {
    path.chars()
        .map(|c| match c {
            '.' | '[' => '_',
            ']' => '\0',
            _ => c,
        })
        .filter(|&c| c != '\0')
        .collect()
}

/// Members a `[[type]]` cannot hold: variable length, presence
/// conditions, expressions, terminators or command defaults.
trait Mem: Clone {
    fn flat_name(&self) -> &str;
    fn offset(&self) -> u32;
    fn unmigratable(&self) -> bool;
    /// This member as a `[[type.field]]` leaf (name/offset rebased).
    fn as_type_field(&self, name: &str, offset: u32) -> Field;
    /// This member as a record reference (`type = "T[N]"`).
    fn as_record(&self, name: &str, offset: u32, ty: &str, count: u16) -> Self;
    /// Wire span in bits (`ty.bits()` — flattened leaves are never records).
    fn wire_bits(&self) -> u64;
}

impl Mem for Field {
    fn flat_name(&self) -> &str {
        &self.name
    }
    fn offset(&self) -> u32 {
        self.offset_bits
    }
    fn unmigratable(&self) -> bool {
        self.length.is_some()
            || self.if_.is_some()
            || self.expr.is_some()
            || self.terminator.is_some()
    }
    fn as_type_field(&self, name: &str, offset: u32) -> Field {
        let mut f = self.clone();
        f.name = name.to_string();
        f.offset_bits = offset;
        f.type_ref = None;
        f
    }
    fn as_record(&self, name: &str, offset: u32, ty: &str, count: u16) -> Self {
        Field {
            name: name.to_string(),
            offset_bits: offset,
            ty: DataType::Record,
            type_ref: Some(TypeRef {
                name: ty.to_string(),
                count,
            }),
            endianness: None,
            length: None,
            terminator: None,
            if_: None,
            expr: None,
            calibration: None,
            unit: None,
            limits: None,
            enumeration: Vec::new(),
            description: None,
        }
    }
    fn wire_bits(&self) -> u64 {
        self.ty.bits() as u64
    }
}

impl Mem for Argument {
    fn flat_name(&self) -> &str {
        &self.name
    }
    fn offset(&self) -> u32 {
        self.offset_bits
    }
    fn unmigratable(&self) -> bool {
        self.length.is_some()
            || self.if_.is_some()
            || self.terminator.is_some()
            || self.default.is_some()
            || self.range.is_some()
    }
    fn as_type_field(&self, name: &str, offset: u32) -> Field {
        Field {
            name: name.to_string(),
            offset_bits: offset,
            ty: self.ty,
            type_ref: None,
            endianness: self.endianness,
            length: self.length.clone(),
            terminator: self.terminator,
            if_: self.if_.clone(),
            expr: None,
            calibration: self.calibration.clone(),
            unit: self.unit.clone(),
            limits: None,
            enumeration: self.enumeration.clone(),
            description: None,
        }
    }
    fn as_record(&self, name: &str, offset: u32, ty: &str, count: u16) -> Self {
        Argument {
            name: name.to_string(),
            offset_bits: offset,
            ty: DataType::Record,
            type_ref: Some(TypeRef {
                name: ty.to_string(),
                count,
            }),
            endianness: None,
            length: None,
            terminator: None,
            if_: None,
            calibration: None,
            unit: None,
            range: None,
            enumeration: Vec::new(),
            default: None,
            description: None,
        }
    }
    fn wire_bits(&self) -> u64 {
        self.ty.bits() as u64
    }
}

/// Provisional type reference: `\u{1}owner\u{1}norm` — replaced by the
/// final `[[type]]` name once all types are named.
fn prov(owner: &str, norm: &str) -> String {
    format!("\u{1}{owner}\u{1}{norm}")
}

/// A parsed marker bound to its member's index in the owner list.
struct PM {
    at: usize,
    leaf: String,
    /// Index key: one `Vec<u32>` per path segment (empty = no index).
    idx: Vec<Vec<u32>>,
}

/// A `[[type]]` planned for one container path, with provisional refs.
struct PlannedType {
    /// `prov(owner, norm)` — the identity refs point at.
    key: String,
    preferred: String,
    span: u64,
    fields: Vec<Field>,
    /// Segment count of the norm (deepest first at finalize).
    depth: usize,
}

/// The result of folding one owner.
struct OwnerFold<T> {
    members: Vec<T>,
    types: Vec<PlannedType>,
    /// `(owner, member)` marks consumed.
    consumed: Vec<(String, String)>,
}

/// Folds one owner's marked members. `marks` must all belong to `owner`.
/// Folds one owner's marked members into record types. `marks` must all
/// belong to `owner`. Returns `None` when nothing folds.
fn fold_owner<T: Mem>(members: &[T], owner: &str, marks: &[Mark]) -> Option<OwnerFold<T>> {
    // Parse marks; one that cannot be placed poisons its container norm
    // (and therefore every ancestor — the subtree would be incomplete).
    let mut bad: BTreeSet<String> = BTreeSet::new();
    // norm -> direct-leaf marks; norm -> (type name, span) when marked.
    let mut leaves: BTreeMap<String, Vec<PM>> = BTreeMap::new();
    let mut meta: BTreeMap<String, (String, u64)> = BTreeMap::new();
    for m in marks {
        let parsed = (|| {
            let (segs, norm) = parse_path(&m.path)?;
            if m.span == 0 {
                return None;
            }
            let prefix = underscore(&m.path);
            let at = members.iter().position(|f| f.flat_name() == m.member)?;
            let leaf = m.member.strip_prefix(&format!("{prefix}_"))?.to_string();
            if members[at].unmigratable() {
                return None;
            }
            Some((norm, segs, at, leaf))
        })();
        let Some((norm, segs, at, leaf)) = parsed else {
            if let Some((_, n)) = parse_path(&m.path) {
                bad.insert(n);
            } else {
                // Unparseable path: cannot tell which group it belongs
                // to — refuse to fold this owner at all.
                return None;
            }
            continue;
        };
        meta.entry(norm.clone())
            .and_modify(|e| {
                if e.0 != m.ty || e.1 != m.span {
                    e.0 = String::new();
                }
            })
            .or_insert((m.ty.clone(), m.span));
        leaves.entry(norm).or_default().push(PM {
            at,
            leaf,
            idx: segs.iter().map(|(_, i)| i.clone()).collect(),
        });
    }
    // Every prefix of a marked norm is a container too — intermediate
    // structs may have no direct leaves and therefore no marks.
    let mut norms: BTreeSet<String> = BTreeSet::new();
    for n in leaves.keys() {
        let mut cur = n.as_str();
        loop {
            norms.insert(cur.to_string());
            match cur.rfind('.') {
                Some(i) => cur = &cur[..i],
                None => break,
            }
        }
    }
    // Instance key of a mark for norm `n`: its index entries on n's
    // segments (n always has <= the mark's segment count).
    let segs_of = |n: &str| n.matches('.').count() + 1;
    // For each norm, group subtree marks by instance key.
    // inst_marks[N][key] = marks in N's subtree belonging to that instance
    // (used for bases); leaf_pm[N][key] = N's own direct leaves.
    let mut inst_marks: BTreeMap<String, BTreeMap<Vec<Vec<u32>>, Vec<PM>>> = BTreeMap::new();
    let mut leaf_pm: BTreeMap<String, BTreeMap<Vec<Vec<u32>>, Vec<PM>>> = BTreeMap::new();
    for (n, pms) in &leaves {
        let k = segs_of(n);
        for pm in pms {
            let key: Vec<Vec<u32>> = pm.idx[..k].to_vec();
            inst_marks
                .entry(n.clone())
                .or_default()
                .entry(key.clone())
                .or_default()
                .push(PM {
                    at: pm.at,
                    leaf: pm.leaf.clone(),
                    idx: pm.idx.clone(),
                });
            leaf_pm
                .entry(n.clone())
                .or_default()
                .entry(key)
                .or_default()
                .push(PM {
                    at: pm.at,
                    leaf: pm.leaf.clone(),
                    idx: pm.idx.clone(),
                });
        }
    }
    // Prefix norms get instances from descendant marks.
    for n in &norms {
        if inst_marks.contains_key(n) {
            continue;
        }
        let k = segs_of(n);
        let mut acc: BTreeMap<Vec<Vec<u32>>, Vec<PM>> = BTreeMap::new();
        for (dn, pms) in &leaves {
            if !(dn == n || dn.starts_with(&format!("{n}."))) {
                continue;
            }
            for pm in pms {
                let key: Vec<Vec<u32>> = pm.idx[..k].to_vec();
                acc.entry(key).or_default().push(PM {
                    at: pm.at,
                    leaf: pm.leaf.clone(),
                    idx: pm.idx.clone(),
                });
            }
        }
        inst_marks.insert(n.clone(), acc);
    }
    // Validity: a norm folds when it is not poisoned, its type/span are
    // consistent, every instance agrees on leaf names and child norms,
    // and no descendant is invalid.
    let mut valid: BTreeSet<String> = BTreeSet::new();
    'norms: for n in &norms {
        // Poisoned norm or poisoned ancestor.
        let mut cur = n.as_str();
        let mut poisoned = false;
        loop {
            if bad.contains(cur) {
                poisoned = true;
                break;
            }
            match cur.rfind('.') {
                Some(i) => cur = &cur[..i],
                None => break,
            }
        }
        if poisoned {
            continue;
        }
        if let Some((ty, _)) = meta.get(n) {
            if ty.is_empty() {
                continue 'norms;
            }
        }
        let insts = &inst_marks[n];
        let mut sig: Option<(BTreeSet<String>, BTreeSet<String>)> = None;
        for (key, subtree) in insts {
            // Direct leaf names of this instance.
            let lnames: BTreeSet<String> = leaf_pm
                .get(n)
                .and_then(|m| m.get(key))
                .map(|v| v.iter().map(|p| p.leaf.clone()).collect())
                .unwrap_or_default();
            if lnames.len()
                != leaf_pm
                    .get(n)
                    .and_then(|m| m.get(key))
                    .map(|v| v.len())
                    .unwrap_or(0)
            {
                continue 'norms; // duplicate leaf names
            }
            // Child norms present in this instance's subtree: a direct
            // child `c` counts when some mark under `c` carries an index
            // key extending this instance's key.
            let cnames: BTreeSet<String> = norms
                .iter()
                .filter(|c| {
                    c.as_str() != n.as_str()
                        && c.starts_with(&format!("{n}."))
                        && !c[n.len() + 1..].contains('.')
                })
                .filter(|c| {
                    let ck = segs_of(c);
                    leaves.iter().any(|(dn, pms)| {
                        dn.as_str() == c.as_str()
                            && pms.iter().any(|pm| {
                                pm.idx.len() >= ck
                                    && ck == key.len() + 1
                                    && pm.idx[..key.len()] == key[..]
                            })
                    })
                })
                .cloned()
                .collect();
            let s = (lnames, cnames);
            match &sig {
                None => sig = Some(s),
                Some(prev) if *prev != s => continue 'norms,
                _ => {}
            }
            let _ = subtree;
        }
        valid.insert(n.clone());
    }
    // Invalidity propagates both ways: a norm with an invalid descendant
    // would dangle a member ref, and a norm under an invalid ancestor
    // cannot attach (the ancestor's members stay flat). Iterate to a
    // fixpoint.
    loop {
        let mut changed = false;
        for n in valid.clone() {
            let bad_rel = norms.iter().any(|o| {
                o != &n
                    && (o.starts_with(&format!("{n}.")) || n.starts_with(&format!("{o}.")))
                    && !valid.contains(o)
            });
            if bad_rel {
                valid.remove(&n);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    if valid.is_empty() {
        return None;
    }
    // Instance bases: min member offset over the instance's subtree;
    // also track the max member end for synthesized spans.
    let mut base_of: BTreeMap<(String, Vec<Vec<u32>>), u32> = BTreeMap::new();
    let mut end_of: BTreeMap<(String, Vec<Vec<u32>>), u32> = BTreeMap::new();
    for n in &valid {
        for (key, subtree) in &inst_marks[n] {
            let mut b = u32::MAX;
            let mut e = 0u32;
            for pm in subtree {
                let off = members[pm.at].offset();
                b = b.min(off);
                let w = u32::try_from(members[pm.at].wire_bits()).unwrap_or(u32::MAX);
                e = e.max(off.saturating_add(w));
            }
            base_of.insert((n.clone(), key.clone()), b);
            end_of.insert((n.clone(), key.clone()), e);
        }
    }
    // Build types for every valid norm, deepest first.
    let mut order: Vec<String> = valid.iter().cloned().collect();
    order.sort_by_key(|n| core::cmp::Reverse(n.matches('.').count()));
    let mut types: Vec<PlannedType> = Vec::new();
    for n in &order {
        let insts = &inst_marks[n];
        let canonical_key = insts.keys().next().expect("nonempty").clone();
        let base = base_of
            .get(&(n.clone(), canonical_key.clone()))
            .copied()
            .unwrap_or(0);
        let (preferred, span) = match meta.get(n) {
            Some((ty, sp)) => (ty.clone(), *sp),
            None => {
                // Synthesized intermediate: name from the path, span from
                // the measured subtree extent.
                let name = sanitize_name(&underscore(n));
                let end = end_of
                    .get(&(n.clone(), canonical_key.clone()))
                    .copied()
                    .unwrap_or(base);
                (name, u64::from(end.saturating_sub(base)))
            }
        };
        let mut fields: Vec<Field> = leaf_pm
            .get(n)
            .and_then(|m| m.get(&canonical_key))
            .map(|v| {
                v.iter()
                    .map(|pm| {
                        members[pm.at].as_type_field(&pm.leaf, members[pm.at].offset() - base)
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Direct child norms → record members.
        for cn in &valid {
            let Some(seg) = cn
                .strip_prefix(&format!("{n}."))
                .filter(|r| !r.contains('.'))
            else {
                continue;
            };
            let mut count = 0u32;
            let mut cbase = u32::MAX;
            let mut seen: BTreeSet<Vec<u32>> = BTreeSet::new();
            if let Some(cinsts) = inst_marks.get(cn) {
                for cidx in cinsts.keys() {
                    if cidx.len() != canonical_key.len() + 1
                        || cidx[..canonical_key.len()] != canonical_key[..]
                    {
                        continue;
                    }
                    if seen.insert(cidx[canonical_key.len()].clone()) {
                        count += 1;
                    }
                    if let Some(b) = base_of.get(&(cn.clone(), cidx.clone())) {
                        cbase = cbase.min(*b);
                    }
                }
            }
            if count == 0 || count > u16::MAX as u32 || cbase == u32::MAX {
                continue;
            }
            fields.push(Field {
                name: seg.to_string(),
                offset_bits: cbase - base,
                ty: DataType::Record,
                type_ref: Some(TypeRef {
                    name: prov(owner, cn),
                    count: count as u16,
                }),
                endianness: None,
                length: None,
                terminator: None,
                if_: None,
                expr: None,
                calibration: None,
                unit: None,
                limits: None,
                enumeration: Vec::new(),
                description: None,
            });
        }
        fields.sort_by_key(|f| f.offset_bits);
        types.push(PlannedType {
            key: prov(owner, n),
            preferred,
            span,
            fields,
            depth: n.matches('.').count(),
        });
    }
    // Rebuild the member list: drop consumed leaves, add record members
    // for single-segment norms.
    let mut folded_at: BTreeSet<usize> = BTreeSet::new();
    for n in &valid {
        if let Some(lm) = leaf_pm.get(n) {
            for inst in lm.values() {
                for pm in inst {
                    folded_at.insert(pm.at);
                }
            }
        }
    }
    let mut out: Vec<T> = members
        .iter()
        .enumerate()
        .filter(|(i, _)| !folded_at.contains(i))
        .map(|(_, m)| m.clone())
        .collect();
    for n in &valid {
        if n.contains('.') {
            continue;
        }
        let insts = &inst_marks[n];
        let mut count = 0u32;
        let mut base = u32::MAX;
        for idx in insts.keys() {
            if let Some(b) = base_of.get(&(n.clone(), idx.clone())) {
                base = base.min(*b);
                count += 1;
            }
        }
        if count == 0 || count > u16::MAX as u32 {
            continue;
        }
        // Anchor on any leaf of the first instance, or synthesize bare.
        let anchor_idx = insts.keys().next().unwrap().clone();
        let anchor_at = leaf_pm
            .get(n)
            .and_then(|m| m.get(&anchor_idx))
            .and_then(|v| v.first())
            .map(|pm| pm.at);
        let seg_name = n.rsplit('.').next().unwrap_or(n);
        let (preferred, _) = match meta.get(n) {
            Some((ty, sp)) => (ty.clone(), *sp),
            None => (sanitize_name(&underscore(n)), 0),
        };
        let tref = prov(owner, n);
        match anchor_at {
            Some(at) => out.push(members[at].as_record(seg_name, base, &tref, count as u16)),
            None => {
                // No direct leaves anywhere: build a bare record member.
                // Use the first descendant leaf as anchor for attributes.
                let at = insts
                    .values()
                    .next()
                    .and_then(|v| v.first())
                    .map(|pm| pm.at)
                    .unwrap_or(0);
                let _ = preferred;
                out.push(members[at].as_record(seg_name, base, &tref, count as u16));
            }
        }
    }
    out.sort_by_key(|m| m.offset());
    let consumed: Vec<(String, String)> = marks
        .iter()
        .filter(|m| {
            parse_path(&m.path)
                .map(|(_, n)| {
                    // Consumed only when the mark's own norm folded.
                    valid.contains(&n)
                })
                .unwrap_or(false)
        })
        .map(|m| (owner.to_string(), m.member.clone()))
        .collect();
    Some(OwnerFold {
        members: out,
        types,
        consumed,
    })
}

fn finalize_types(
    planned: Vec<PlannedType>,
    registry: &mut Vec<NamedType>,
) -> BTreeMap<String, String> {
    let mut final_of: BTreeMap<String, String> = BTreeMap::new();
    let mut order = planned;
    order.sort_by_key(|t| core::cmp::Reverse(t.depth));
    for t in order {
        // Translate provisional refs (children finalized earlier).
        let mut fields = t.fields;
        for f in &mut fields {
            if let Some(r) = &mut f.type_ref {
                if let Some(n) = final_of.get(&r.name) {
                    r.name = n.clone();
                }
            }
        }
        let natural = fields
            .iter()
            .map(|f| {
                f.offset_bits as u64
                    + member_bits_in(registry.as_slice(), f.ty, f.type_ref.as_ref())
            })
            .max()
            .unwrap_or(0);
        let cand = NamedType {
            name: t.preferred.clone(),
            fields,
            description: None,
            size_bits: (t.span > natural).then_some(t.span),
        };
        // Identical type already registered → reuse its name.
        if let Some(existing) = registry.iter().find(|r| r.name == cand.name && **r == cand) {
            final_of.insert(t.key.clone(), existing.name.clone());
            continue;
        }
        // First free name.
        let mut name = cand.name.clone();
        let mut k = 2;
        while registry.iter().any(|r| r.name == name) {
            name = format!("{}_{}", cand.name, k);
            k += 1;
        }
        let mut named = cand;
        named.name = name.clone();
        final_of.insert(t.key.clone(), name.clone());
        registry.push(named);
    }
    final_of
}

/// `(line, owner, member)` of every `# flattened:` marker in `src` —
/// used to drop consumed marker comments after migration.
pub fn mark_lines(src: &str) -> Vec<(usize, String, String)> {
    scan_marks(src)
        .into_iter()
        .map(|m| (m.line, m.owner, m.member))
        .collect()
}

/// Migrates a dictionary TOML document: folds `# flattened:` runs into
/// `[[type]]` records. `Ok(None)` when the source has no markers.
pub fn migrate_marked(src: &str) -> Result<Option<Migration>, dict::DictError> {
    let marks = scan_marks(src);
    if marks.is_empty() {
        return Ok(None);
    }
    let mut d = dict::from_str(src)?;
    // Group marks by owner.
    let mut by_owner: BTreeMap<String, Vec<Mark>> = BTreeMap::new();
    for m in marks {
        by_owner.entry(m.owner.clone()).or_default().push(m);
    }
    let mut planned: Vec<PlannedType> = Vec::new();
    let mut consumed: BTreeSet<(String, String)> = BTreeSet::new();
    for p in &mut d.packets {
        let key = format!("packet:{}", p.name);
        let Some(ms) = by_owner.remove(&key) else {
            continue;
        };
        if let Some(fold) = fold_owner(&p.fields, &key, &ms) {
            p.fields = fold.members;
            planned.extend(fold.types);
            for (o, m) in fold.consumed {
                consumed.insert((o, m));
            }
        }
    }
    for c in &mut d.commands {
        let key = format!("command:{}", c.name);
        let Some(ms) = by_owner.remove(&key) else {
            continue;
        };
        if let Some(fold) = fold_owner(&c.args, &key, &ms) {
            c.args = fold.members;
            planned.extend(fold.types);
            for (o, m) in fold.consumed {
                consumed.insert((o, m));
            }
        }
    }
    if consumed.is_empty() {
        return Ok(None);
    }
    // Finalize types against the existing registry, then rewrite the
    // provisional refs on top-level members.
    let mut registry = core::mem::take(&mut d.types);
    let final_of = finalize_types(planned, &mut registry);
    for p in &mut d.packets {
        for f in &mut p.fields {
            if let Some(r) = &mut f.type_ref {
                if let Some(n) = final_of.get(&r.name) {
                    r.name = n.clone();
                }
            }
        }
    }
    for c in &mut d.commands {
        for a in &mut c.args {
            if let Some(r) = &mut a.type_ref {
                if let Some(n) = final_of.get(&r.name) {
                    r.name = n.clone();
                }
            }
        }
    }
    d.types = registry;
    d.retain_reachable_types();
    Ok(Some(Migration {
        dictionary: d,
        consumed,
    }))
}
