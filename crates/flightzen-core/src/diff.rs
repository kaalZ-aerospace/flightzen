//! Semantic diff between two dictionary versions, classified like semver.
//!
//! The rule is about what existing telemetry and existing ground tools see:
//!
//! | Class | Meaning | Examples |
//! | :--- | :--- | :--- |
//! | `Breaking` | The same bytes now decode differently, or something stops decoding or validating | field moved / retyped / removed, calibration or unit changed, enum label changed, packet length changed, APID changed, argument range narrowed |
//! | `Minor` | Something new can be decoded or sent; old output is unchanged | packet / field / command / enum value added, limits changed, range widened |
//! | `Patch` | Documentation only | descriptions, rates, unused calibrations |
//!
//! [`DiffReport::version_ok`] checks that the dictionary `version` was bumped
//! enough for the changes (for `0.y.z`, a minor bump may carry breaking changes).

use crate::model::*;
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

/// Severity class of one change, ordered `Patch < Minor < Breaking`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    Patch,
    Minor,
    Breaking,
}

impl Class {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Patch => "PATCH",
            Self::Minor => "MINOR",
            Self::Breaking => "BREAKING",
        }
    }
}

impl fmt::Display for Class {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One classified change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub class: Class,
    pub path: String,
    pub message: String,
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:<8} {}: {}",
            self.class.as_str(),
            self.path,
            self.message
        )
    }
}

/// The result of comparing two dictionaries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffReport {
    /// Changes, sorted breaking-first then by path.
    pub changes: Vec<Change>,
    pub old_version: Version,
    pub new_version: Version,
}

/// What a version change declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bump {
    None,
    Patch,
    Minor,
    Major,
    /// The new version is lower than the old one.
    Downgrade,
}

impl DiffReport {
    /// The highest class among the changes, or `None` if nothing changed.
    pub fn class(&self) -> Option<Class> {
        self.changes.iter().map(|c| c.class).max()
    }

    pub fn count(&self, class: Class) -> usize {
        self.changes.iter().filter(|c| c.class == class).count()
    }

    /// The version bump the dictionary declares.
    pub fn bump(&self) -> Bump {
        let (o, n) = (&self.old_version, &self.new_version);
        let key = |v: &Version| (v.major, v.minor, v.patch);
        if key(n) < key(o) {
            Bump::Downgrade
        } else if n.major > o.major {
            Bump::Major
        } else if n.minor > o.minor {
            Bump::Minor
        } else if n.patch > o.patch || n.suffix != o.suffix {
            Bump::Patch
        } else {
            Bump::None
        }
    }

    /// The smallest bump that covers the changes (semver; under `0.y.z` a
    /// minor bump may carry breaking changes).
    pub fn required_bump(&self) -> Bump {
        match self.class() {
            None => Bump::None,
            Some(Class::Patch) => Bump::Patch,
            Some(Class::Minor) => Bump::Minor,
            Some(Class::Breaking) if self.old_version.major == 0 => Bump::Minor,
            Some(Class::Breaking) => Bump::Major,
        }
    }

    /// True when the declared version bump covers the changes.
    pub fn version_ok(&self) -> bool {
        let rank = |b: Bump| match b {
            Bump::Downgrade => -1,
            Bump::None => 0,
            Bump::Patch => 1,
            Bump::Minor => 2,
            Bump::Major => 3,
        };
        let declared = self.bump();
        declared != Bump::Downgrade && rank(declared) >= rank(self.required_bump())
    }
}

struct Cx<'a> {
    old: &'a Dictionary,
    new: &'a Dictionary,
    out: Vec<Change>,
}

impl Cx<'_> {
    fn push(&mut self, class: Class, path: &str, message: String) {
        self.out.push(Change {
            class,
            path: path.into(),
            message,
        });
    }
}

fn opt<T: fmt::Display>(v: &Option<T>) -> String {
    v.as_ref()
        .map_or_else(|| "none".into(), ToString::to_string)
}

fn cal_text(d: &Dictionary, c: &Option<CalibrationRef>) -> String {
    // `c + 0.0` folds -0.0 to 0.0: the two are numerically equal, and XTCE
    // export drops zero terms so -0.0 re-imports as 0.0. Trailing zeros never
    // contribute to the polynomial either, so they are trimmed the same way.
    match c {
        None => "none".into(),
        Some(r) => match d.resolve(r) {
            Some(Calibration::Poly { coeffs }) => format!(
                "poly {:?}",
                coeffs[..coeffs.iter().rposition(|c| *c != 0.0).map_or(0, |i| i + 1)]
                    .iter()
                    .map(|c| c + 0.0)
                    .collect::<Vec<_>>()
            ),
            Some(Calibration::Table { points }) => format!(
                "table {:?}",
                points
                    .iter()
                    .map(|p| [p[0] + 0.0, p[1] + 0.0])
                    .collect::<Vec<_>>()
            ),
            None => format!(
                "unknown `{}`",
                match r {
                    CalibrationRef::Named(n) => n.as_str(),
                    CalibrationRef::Inline(_) => "inline",
                }
            ),
        },
    }
}

/// `ty` spelled with its `[[type]]` reference (`Vec3`, `Vec3[4]`).
fn type_text(ty: DataType, tref: Option<&TypeRef>) -> String {
    match (ty, tref) {
        (DataType::Record, Some(t)) => t.to_string(),
        _ => ty.to_string(),
    }
}

fn pair_text(p: &Option<[f64; 2]>) -> String {
    p.map_or_else(|| "none".into(), |[a, b]| format!("[{a}, {b}]"))
}

/// Compares two dictionaries.
pub fn diff(old: &Dictionary, new: &Dictionary) -> DiffReport {
    let mut cx = Cx {
        old,
        new,
        out: Vec::new(),
    };
    mission(&mut cx);
    calibrations(&mut cx);
    types(&mut cx);
    packets(&mut cx);
    commands(&mut cx);
    cx.out
        .sort_by(|a, b| (b.class, &a.path, &a.message).cmp(&(a.class, &b.path, &b.message)));
    DiffReport {
        changes: cx.out,
        old_version: old.mission.version.clone(),
        new_version: new.mission.version.clone(),
    }
}

fn mission(cx: &mut Cx<'_>) {
    let (o, n) = (&cx.old.mission, &cx.new.mission);
    let p = "mission";
    if o.name != n.name {
        cx.push(
            Class::Breaking,
            p,
            format!("name `{}` -> `{}`", o.name, n.name),
        );
    }
    if o.endianness != n.endianness {
        cx.push(
            Class::Breaking,
            p,
            format!(
                "default endianness {} -> {}",
                o.endianness.as_str(),
                n.endianness.as_str()
            ),
        );
    }
    if o.time_code != n.time_code {
        cx.push(Class::Breaking, p, "time_code changed".into());
    }
    if o.frame != n.frame {
        cx.push(Class::Breaking, p, "frame layout changed".into());
    }
    if o.spacecraft_id != n.spacecraft_id {
        cx.push(
            Class::Breaking,
            p,
            format!(
                "spacecraft_id {} -> {}",
                opt(&o.spacecraft_id),
                opt(&n.spacecraft_id)
            ),
        );
    }
    if o.description != n.description {
        cx.push(Class::Patch, p, "description changed".into());
    }
}

fn calibrations(cx: &mut Cx<'_>) {
    // Changes that affect fields are reported on the fields themselves; here
    // only unused calibrations and documentation are reported.
    let (old, new) = (cx.old, cx.new);
    for c in &old.calibrations {
        let path = format!("calibration[{}]", c.name);
        match new.calibrations.iter().find(|x| x.name == c.name) {
            None => cx.push(Class::Patch, &path, "removed".into()),
            Some(x) => {
                if x.calibration != c.calibration {
                    cx.push(
                        Class::Patch,
                        &path,
                        "curve changed (affected fields are listed separately)".into(),
                    );
                }
                if x.description != c.description {
                    cx.push(Class::Patch, &path, "description changed".into());
                }
            }
        }
    }
    for c in &new.calibrations {
        if !old.calibrations.iter().any(|x| x.name == c.name) {
            cx.push(
                Class::Patch,
                &format!("calibration[{}]", c.name),
                "added".into(),
            );
        }
    }
}

/// A member's decode-relevant attributes, packed for `value_changes`.
type MemberAttrs<'a> = (
    u32,
    DataType,
    Option<&'a TypeRef>,
    Endianness,
    &'a Option<LenSource>,
    &'a Option<Cond>,
    Option<&'a Expr>,
    String,
    &'a Option<String>,
    &'a [EnumEntry],
);

#[allow(clippy::too_many_arguments)]
fn value_changes(cx: &mut Cx<'_>, path: &str, o: MemberAttrs<'_>, n: MemberAttrs<'_>) {
    let (oo, ot, otr, oe, ol, oi, ox, oc, ou, oen) = o;
    let (no, nt, ntr, ne, nl, ni, nx, nc, nu, nen) = n;
    if oo != no {
        cx.push(Class::Breaking, path, format!("offset_bits {oo} -> {no}"));
    }
    if ot != nt || otr != ntr {
        cx.push(
            Class::Breaking,
            path,
            format!("type {} -> {}", type_text(ot, otr), type_text(nt, ntr)),
        );
    }
    if ol != nl {
        let show = |l: &Option<LenSource>| match l {
            Some(LenSource::Member(n)) => format!("length `{n}`"),
            Some(LenSource::RestOfPacket) => "length `packet`".into(),
            None => "fixed length".into(),
        };
        cx.push(
            Class::Breaking,
            path,
            format!("{} -> {}", show(ol), show(nl)),
        );
    }
    if oi != ni {
        let show = |c: &Option<Cond>| match c {
            Some(c) => format!("if `{c}`"),
            None => "always present".into(),
        };
        cx.push(
            Class::Breaking,
            path,
            format!("{} -> {}", show(oi), show(ni)),
        );
    }
    if ox != nx {
        let show = |e: Option<&Expr>| match e {
            Some(e) => format!("expr `{e}`"),
            None => "on the wire".into(),
        };
        cx.push(
            Class::Breaking,
            path,
            format!("{} -> {}", show(ox), show(nx)),
        );
    }
    if oe != ne {
        cx.push(
            Class::Breaking,
            path,
            format!("endianness {} -> {}", oe.as_str(), ne.as_str()),
        );
    }
    if oc != nc {
        cx.push(Class::Breaking, path, format!("calibration {oc} -> {nc}"));
    }
    if ou != nu {
        cx.push(
            Class::Breaking,
            path,
            format!("unit {} -> {}", opt(ou), opt(nu)),
        );
    }
    for e in oen {
        match nen.iter().find(|x| x.raw == e.raw) {
            None => cx.push(
                Class::Breaking,
                path,
                format!("enum value {} (`{}`) removed", e.raw, e.label),
            ),
            Some(x) if x.label != e.label => cx.push(
                Class::Breaking,
                path,
                format!(
                    "enum value {} renamed `{}` -> `{}`",
                    e.raw, e.label, x.label
                ),
            ),
            Some(_) => {}
        }
    }
    for e in nen {
        if !oen.iter().any(|x| x.raw == e.raw) {
            cx.push(
                Class::Minor,
                path,
                format!("enum value {} (`{}`) added", e.raw, e.label),
            );
        }
    }
}

/// Every packet and command whose members reference `names` or a type
/// that (transitively) references them — the blast radius of a `[[type]]`
/// change. Sorted for stable output.
fn type_users(d: &Dictionary, names: &BTreeSet<String>) -> Vec<String> {
    let mut affected = names.clone();
    loop {
        let mut grew = false;
        for t in &d.types {
            if affected.contains(&t.name) {
                continue;
            }
            if t.fields.iter().any(|f| {
                f.type_ref
                    .as_ref()
                    .is_some_and(|r| affected.contains(&r.name))
            }) {
                affected.insert(t.name.clone());
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    let mut users = Vec::new();
    for p in &d.packets {
        if p.fields.iter().any(|f| {
            f.type_ref
                .as_ref()
                .is_some_and(|r| affected.contains(&r.name))
        }) {
            users.push(format!("packet[{}]", p.name));
        }
    }
    for c in &d.commands {
        if c.args.iter().any(|a| {
            a.type_ref
                .as_ref()
                .is_some_and(|r| affected.contains(&r.name))
        }) {
            users.push(format!("command[{}]", c.name));
        }
    }
    users.sort();
    users
}

/// `[[type]]` records. A change to a *used* type is breaking and names
/// its blast radius — every packet and command that references it,
/// directly or through another type. Unused types report like unused
/// calibrations: additions and removals are minor/patch.
fn types(cx: &mut Cx<'_>) {
    let (old, new) = (cx.old, cx.new);
    for ot in &old.types {
        let path = format!("type[{}]", ot.name);
        let Some(nt) = new.types.iter().find(|t| t.name == ot.name) else {
            let users = type_users(old, &BTreeSet::from([ot.name.clone()]));
            if users.is_empty() {
                cx.push(Class::Patch, &path, "removed (unused)".into());
            } else {
                cx.push(
                    Class::Breaking,
                    &path,
                    format!("removed — used by {}", users.join(", ")),
                );
            }
            continue;
        };
        let users = type_users(new, &BTreeSet::from([ot.name.clone()]));
        let used = !users.is_empty();
        let member_class = if used { Class::Breaking } else { Class::Minor };
        let radius = |msg: &str| {
            if used {
                format!("{msg} — affects {}", users.join(", "))
            } else {
                msg.to_string()
            }
        };
        for of in &ot.fields {
            let fpath = format!("{path}.field[{}]", of.name);
            let Some(nf) = nt.fields.iter().find(|f| f.name == of.name) else {
                cx.push(member_class, &fpath, radius("removed"));
                continue;
            };
            // Leaf changes are breaking when the type is used (every
            // consumer's decoded keys shift); collect then re-classify
            // so the blast radius lands on each one.
            let mut sub = Cx {
                old,
                new,
                out: Vec::new(),
            };
            value_changes(
                &mut sub,
                &fpath,
                (
                    of.offset_bits,
                    of.ty,
                    of.type_ref.as_ref(),
                    of.endianness.unwrap_or(old.mission.endianness),
                    &of.length,
                    &of.if_,
                    of.expr.as_ref(),
                    cal_text(old, &of.calibration),
                    &of.unit,
                    &of.enumeration,
                ),
                (
                    nf.offset_bits,
                    nf.ty,
                    nf.type_ref.as_ref(),
                    nf.endianness.unwrap_or(new.mission.endianness),
                    &nf.length,
                    &nf.if_,
                    nf.expr.as_ref(),
                    cal_text(new, &nf.calibration),
                    &nf.unit,
                    &nf.enumeration,
                ),
            );
            let (ow, oa) = of.limits.map_or((None, None), |l| (l.warn, l.alarm));
            let (nw, na) = nf.limits.map_or((None, None), |l| (l.warn, l.alarm));
            if ow != nw {
                sub.push(
                    Class::Minor,
                    &fpath,
                    format!("warn limits {} -> {}", pair_text(&ow), pair_text(&nw)),
                );
            }
            if oa != na {
                sub.push(
                    Class::Minor,
                    &fpath,
                    format!("alarm limits {} -> {}", pair_text(&oa), pair_text(&na)),
                );
            }
            if of.description != nf.description {
                sub.push(Class::Patch, &fpath, "description changed".into());
            }
            for ch in sub.out {
                let class = if used {
                    ch.class
                } else {
                    match ch.class {
                        Class::Breaking => Class::Minor,
                        c => c,
                    }
                };
                let msg = if ch.class == Class::Patch {
                    ch.message
                } else {
                    radius(&ch.message)
                };
                cx.push(class, &ch.path, msg);
            }
        }
        for nf in &nt.fields {
            if !ot.fields.iter().any(|f| f.name == nf.name) {
                cx.push(
                    member_class,
                    &format!("{path}.field[{}]", nf.name),
                    radius(&format!(
                        "added at bit {} ({})",
                        nf.offset_bits,
                        type_text(nf.ty, nf.type_ref.as_ref())
                    )),
                );
            }
        }
        if ot.description != nt.description {
            cx.push(Class::Patch, &path, "description changed".into());
        }
    }
    for nt in &new.types {
        if !old.types.iter().any(|t| t.name == nt.name) {
            let users = type_users(new, &BTreeSet::from([nt.name.clone()]));
            cx.push(
                Class::Minor,
                &format!("type[{}]", nt.name),
                if users.is_empty() {
                    "added (unused)".into()
                } else {
                    format!("added — used by {}", users.join(", "))
                },
            );
        }
    }
}

fn packets(cx: &mut Cx<'_>) {
    let (old, new) = (cx.old, cx.new);
    for op in &old.packets {
        let path = format!("packet[{}]", op.name);
        let Some(np) = new.packets.iter().find(|p| p.name == op.name) else {
            cx.push(Class::Breaking, &path, "removed".into());
            continue;
        };
        if (op.apid, op.service, op.subservice) != (np.apid, np.service, np.subservice) {
            cx.push(
                Class::Breaking,
                &path,
                format!(
                    "identity (apid 0x{:03X}, service {}, subservice {}) -> (apid 0x{:03X}, service {}, subservice {})",
                    op.apid, opt(&op.service), opt(&op.subservice),
                    np.apid, opt(&np.service), opt(&np.subservice)
                ),
            );
        }
        if op.id != np.id {
            let show = |id: &Option<IdMatch>| match id {
                Some(i) => format!("{} = {}", i.field, i.value),
                None => "none".into(),
            };
            cx.push(
                Class::Breaking,
                &path,
                format!("id {} -> {}", show(&op.id), show(&np.id)),
            );
        }
        if op.secondary_header != np.secondary_header {
            cx.push(
                Class::Breaking,
                &path,
                format!(
                    "secondary_header {} -> {}",
                    op.secondary_header.as_str(),
                    np.secondary_header.as_str()
                ),
            );
        }
        if op.length_bytes != np.length_bytes {
            cx.push(
                Class::Breaking,
                &path,
                format!(
                    "length_bytes {} -> {}",
                    opt(&op.length_bytes),
                    opt(&np.length_bytes)
                ),
            );
        }
        if op.crc != np.crc {
            cx.push(
                Class::Breaking,
                &path,
                format!("crc {} -> {}", op.crc, np.crc),
            );
        }
        if op.rate_hz != np.rate_hz {
            cx.push(
                Class::Patch,
                &path,
                format!("rate_hz {} -> {}", opt(&op.rate_hz), opt(&np.rate_hz)),
            );
        }
        if op.description != np.description {
            cx.push(Class::Patch, &path, "description changed".into());
        }
        for of in &op.fields {
            let fpath = format!("{path}.field[{}]", of.name);
            let Some(nf) = np.fields.iter().find(|f| f.name == of.name) else {
                cx.push(Class::Breaking, &fpath, "removed".into());
                continue;
            };
            value_changes(
                cx,
                &fpath,
                (
                    of.offset_bits,
                    of.ty,
                    of.type_ref.as_ref(),
                    of.endianness.unwrap_or(old.mission.endianness),
                    &of.length,
                    &of.if_,
                    of.expr.as_ref(),
                    cal_text(old, &of.calibration),
                    &of.unit,
                    &of.enumeration,
                ),
                (
                    nf.offset_bits,
                    nf.ty,
                    nf.type_ref.as_ref(),
                    nf.endianness.unwrap_or(new.mission.endianness),
                    &nf.length,
                    &nf.if_,
                    nf.expr.as_ref(),
                    cal_text(new, &nf.calibration),
                    &nf.unit,
                    &nf.enumeration,
                ),
            );
            let (ow, oa) = of.limits.map_or((None, None), |l| (l.warn, l.alarm));
            let (nw, na) = nf.limits.map_or((None, None), |l| (l.warn, l.alarm));
            if ow != nw {
                cx.push(
                    Class::Minor,
                    &fpath,
                    format!("warn limits {} -> {}", pair_text(&ow), pair_text(&nw)),
                );
            }
            if oa != na {
                cx.push(
                    Class::Minor,
                    &fpath,
                    format!("alarm limits {} -> {}", pair_text(&oa), pair_text(&na)),
                );
            }
            if of.description != nf.description {
                cx.push(Class::Patch, &fpath, "description changed".into());
            }
        }
        for nf in &np.fields {
            if !op.fields.iter().any(|f| f.name == nf.name) {
                let where_ = match &nf.expr {
                    Some(e) => format!("derived ({e})"),
                    None => format!("at bit {}", nf.offset_bits),
                };
                cx.push(
                    Class::Minor,
                    &format!("{path}.field[{}]", nf.name),
                    format!("added {where_} ({})", nf.ty),
                );
            }
        }
    }
    for np in &new.packets {
        if !old.packets.iter().any(|p| p.name == np.name) {
            cx.push(
                Class::Minor,
                &format!("packet[{}]", np.name),
                format!("added (apid 0x{:03X})", np.apid),
            );
        }
    }
}

fn commands(cx: &mut Cx<'_>) {
    let (old, new) = (cx.old, cx.new);
    for oc in &old.commands {
        let path = format!("command[{}]", oc.name);
        let Some(nc) = new.commands.iter().find(|c| c.name == oc.name) else {
            cx.push(Class::Breaking, &path, "removed".into());
            continue;
        };
        if (
            oc.apid,
            oc.service,
            oc.subservice,
            oc.secondary_header,
            &oc.id,
        ) != (
            nc.apid,
            nc.service,
            nc.subservice,
            nc.secondary_header,
            &nc.id,
        ) {
            cx.push(
                Class::Breaking,
                &path,
                "identity (apid, service, subservice, secondary header or id) changed".into(),
            );
        }
        if oc.description != nc.description {
            cx.push(Class::Patch, &path, "description changed".into());
        }
        for oa in &oc.args {
            let apath = format!("{path}.arg[{}]", oa.name);
            let Some(na) = nc.args.iter().find(|a| a.name == oa.name) else {
                cx.push(Class::Breaking, &apath, "removed".into());
                continue;
            };
            value_changes(
                cx,
                &apath,
                (
                    oa.offset_bits,
                    oa.ty,
                    oa.type_ref.as_ref(),
                    oa.endianness.unwrap_or(old.mission.endianness),
                    &oa.length,
                    &oa.if_,
                    None,
                    cal_text(old, &oa.calibration),
                    &oa.unit,
                    &oa.enumeration,
                ),
                (
                    na.offset_bits,
                    na.ty,
                    na.type_ref.as_ref(),
                    na.endianness.unwrap_or(new.mission.endianness),
                    &na.length,
                    &na.if_,
                    None,
                    cal_text(new, &na.calibration),
                    &na.unit,
                    &na.enumeration,
                ),
            );
            match (oa.range, na.range) {
                (a, b) if a == b => {}
                (Some([ol, oh]), Some([nl, nh])) if nl <= ol && nh >= oh => cx.push(
                    Class::Minor,
                    &apath,
                    format!("range widened [{ol}, {oh}] -> [{nl}, {nh}]"),
                ),
                (Some(_), None) => cx.push(Class::Minor, &apath, "range removed".into()),
                (o, n) => cx.push(
                    Class::Breaking,
                    &apath,
                    format!("range narrowed {} -> {}", pair_text(&o), pair_text(&n)),
                ),
            }
            if oa.default != na.default {
                cx.push(
                    Class::Minor,
                    &apath,
                    format!("default {} -> {}", opt(&oa.default), opt(&na.default)),
                );
            }
            if oa.description != na.description {
                cx.push(Class::Patch, &apath, "description changed".into());
            }
        }
        for na in &nc.args {
            if !oc.args.iter().any(|a| a.name == na.name) {
                cx.push(
                    Class::Breaking,
                    &format!("{path}.arg[{}]", na.name),
                    "argument added (existing command encodings no longer match)".into(),
                );
            }
        }
    }
    for nc in &new.commands {
        if !old.commands.iter().any(|c| c.name == nc.name) {
            cx.push(
                Class::Minor,
                &format!("command[{}]", nc.name),
                "added".into(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::from_str;

    const BASE: &str = r#"
[mission]
name = "T"
version = "1.0.0"
[[calibration]]
name = "mv"
kind = "poly"
coeffs = [0.0, 0.001]
[[packet]]
name = "A"
apid = 0x10
length_bytes = 4
rate_hz = 1
  [[packet.field]]
  name = "v"
  offset_bits = 0
  type = "u16"
  calibration = "mv"
  unit = "V"
  limits = { warn = [1.0, 2.0] }
  [[packet.field]]
  name = "s"
  offset_bits = 16
  type = "u8"
  enum = { 0 = "OFF", 1 = "ON" }
[[command]]
name = "C"
apid = 0x20
  [[command.arg]]
  name = "x"
  offset_bits = 0
  type = "u8"
  unit = "1"
  range = [0.0, 10.0]
"#;

    fn run(new: &str) -> DiffReport {
        diff(&from_str(BASE).unwrap(), &from_str(new).unwrap())
    }

    #[test]
    fn identical_is_empty() {
        let r = run(BASE);
        assert!(r.changes.is_empty());
        assert_eq!(r.class(), None);
        assert!(r.version_ok());
    }

    #[test]
    fn silently_moved_field_is_breaking() {
        let r = run(&BASE.replace("offset_bits = 16", "offset_bits = 24"));
        assert_eq!(r.class(), Some(Class::Breaking));
        assert_eq!(r.changes[0].path, "packet[A].field[s]");
        assert!(!r.version_ok(), "same version must fail");
        let r = run(&BASE
            .replace("offset_bits = 16", "offset_bits = 24")
            .replace("1.0.0", "2.0.0"));
        assert!(r.version_ok());
    }

    #[test]
    fn named_calibration_change_hits_fields() {
        let r = run(&BASE.replace("[0.0, 0.001]", "[0.0, 0.002]"));
        assert!(r
            .changes
            .iter()
            .any(|c| c.class == Class::Breaking && c.path == "packet[A].field[v]"));
    }

    #[test]
    fn minor_and_patch() {
        let added = BASE.replace("1.0.0", "1.1.0").replace(
            "[[command]]",
            "  [[packet.field]]\n  name = \"n\"\n  offset_bits = 24\n  type = \"u8\"\n[[command]]",
        );
        let r = run(&added.replace(
            "{ 0 = \"OFF\", 1 = \"ON\" }",
            "{ 0 = \"OFF\", 1 = \"ON\", 2 = \"AUTO\" }",
        ));
        assert_eq!(r.class(), Some(Class::Minor), "{:?}", r.changes);
        assert_eq!(r.count(Class::Minor), 2);
        assert!(r.version_ok());
        let r = run(&BASE.replace("rate_hz = 1", "rate_hz = 2"));
        assert_eq!(r.class(), Some(Class::Patch));
        assert!(!r.version_ok());
        assert_eq!(r.required_bump(), Bump::Patch);
    }

    #[test]
    fn ranges() {
        let r = run(&BASE.replace("[0.0, 10.0]", "[0.0, 20.0]"));
        assert_eq!(r.class(), Some(Class::Minor));
        let r = run(&BASE.replace("[0.0, 10.0]", "[1.0, 10.0]"));
        assert_eq!(r.class(), Some(Class::Breaking));
    }

    #[test]
    fn enum_rename_and_removal() {
        let r = run(&BASE.replace("1 = \"ON\"", "1 = \"ENABLED\""));
        assert_eq!(r.class(), Some(Class::Breaking));
        let r = run(&BASE.replace("[[packet]]\nname = \"A\"", "[[packet]]\nname = \"B\""));
        assert_eq!(r.count(Class::Breaking), 1);
        assert_eq!(r.count(Class::Minor), 1);
    }

    #[test]
    fn zero_major_allows_minor_bump_for_breaking() {
        let old = from_str(&BASE.replace("1.0.0", "0.3.0")).unwrap();
        let new = from_str(
            &BASE
                .replace("1.0.0", "0.4.0")
                .replace("type = \"u8\"\n  enum", "type = \"u4\"\n  enum"),
        )
        .unwrap();
        let r = diff(&old, &new);
        assert_eq!(r.class(), Some(Class::Breaking));
        assert!(r.version_ok());
        let new = from_str(&BASE.replace("1.0.0", "0.2.0")).unwrap();
        assert_eq!(diff(&old, &new).bump(), Bump::Downgrade);
    }
}
