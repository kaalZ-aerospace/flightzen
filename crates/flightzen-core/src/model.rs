//! Dictionary model v0.
//!
//! These types are the in-memory form of a `.flightzen` dictionary. They are
//! **frozen** for the v0 model ([`MODEL_VERSION`]): downstream crates build on
//! them, so fields are only ever *added* in a backwards-compatible way, and any
//! rename, removal or meaning change bumps the model version.
//!
//! Conventions that apply everywhere:
//!
//! * Bit offsets are counted MSB-first (CCSDS bit 0 is the most significant bit
//!   of the first octet).
//! * A telemetry field's `offset_bits` is relative to the start of the packet's
//!   *application data*, i.e. after the primary header and the secondary header
//!   declared on the packet.
//! * A command argument's `offset_bits` is relative to the start of the command's
//!   application data, after the TC secondary header.
//! * Engineering values are `f64`; raw values are kept separately and never
//!   overwritten.

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// Version of the dictionary model in this crate.
pub const MODEL_VERSION: &str = "0";

/// An embedded Ed25519 signature — the `[signature]` top-level table. The
/// signature covers the dictionary's canonical form (everything but this
/// table, as the writer emits it), so `fmt` and comment edits stay valid
/// while any semantic change breaks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Signature {
    /// The Ed25519 public key of whoever signed.
    pub signer: [u8; 32],
    /// The 64-byte signature (`R || s`).
    pub value: [u8; 64],
}

/// A complete dictionary: one mission, its telemetry packets, its commands and
/// its shared calibrations.
#[derive(Debug, Clone, PartialEq)]
pub struct Dictionary {
    pub mission: Mission,
    /// Other `.flightzen` files this one imports (`import = […]` at the top
    /// level) — paths as written, relative to this file. Their calibrations,
    /// packets and commands merge before this file's own; `dict::compose`
    /// performs the merge.
    pub imports: Vec<String>,
    /// Named calibrations, referenced from fields and arguments by name.
    pub calibrations: Vec<NamedCalibration>,
    /// Named record types (`[[type]]`), referenced from members by name.
    pub types: Vec<NamedType>,
    pub packets: Vec<Packet>,
    pub commands: Vec<Command>,
    /// Provenance signature (`sig::sign_dictionary`); dropped on `compose` —
    /// each file signs itself.
    pub signature: Option<Signature>,
}

impl Dictionary {
    /// Looks up a named calibration.
    pub fn calibration(&self, name: &str) -> Option<&Calibration> {
        self.calibrations
            .iter()
            .find(|c| c.name == name)
            .map(|c| &c.calibration)
    }

    /// Resolves a field or argument calibration to a concrete curve.
    pub fn resolve<'a>(&'a self, cal: &'a CalibrationRef) -> Option<&'a Calibration> {
        match cal {
            CalibrationRef::Inline(c) => Some(c),
            CalibrationRef::Named(n) => self.calibration(n),
        }
    }

    /// Number of telemetry parameters across all packets.
    pub fn parameter_count(&self) -> usize {
        self.packets.iter().map(|p| p.fields.len()).sum()
    }

    /// Drops `[[type]]` records no packet or command member reaches —
    /// importers can register a type while laying out a member that is
    /// later skipped. Transitive: a referenced type's own record members
    /// keep their types alive.
    pub fn retain_reachable_types(&mut self) {
        let mut keep: BTreeSet<String> = BTreeSet::new();
        let mut stack: Vec<String> = Vec::new();
        let mut seed = |r: &Option<TypeRef>| {
            if let Some(t) = r {
                stack.push(t.name.clone());
            }
        };
        for p in &self.packets {
            for f in &p.fields {
                seed(&f.type_ref);
            }
        }
        for c in &self.commands {
            for a in &c.args {
                seed(&a.type_ref);
            }
        }
        while let Some(n) = stack.pop() {
            if !keep.insert(n.clone()) {
                continue;
            }
            if let Some(t) = self.named_type(&n) {
                for f in &t.fields {
                    if let Some(r) = &f.type_ref {
                        stack.push(r.name.clone());
                    }
                }
            }
        }
        self.types.retain(|t| keep.contains(&t.name));
    }

    /// Looks up a `[[type]]` by name.
    pub fn named_type(&self, name: &str) -> Option<&NamedType> {
        self.types.iter().find(|t| t.name == name)
    }

    /// Fixed bit span of a `[[type]]`: the max end offset over its
    /// members, each resolved through [`Dictionary::member_bits`].
    /// `None` when no type carries `name`. Cycle-free — reference cycles
    /// are a load error, so the recursion always terminates.
    pub fn type_span(&self, name: &str) -> Option<u64> {
        self.named_type(name).map(|t| {
            t.size_bits.unwrap_or_else(|| {
                t.fields
                    .iter()
                    .map(|f| f.offset_bits as u64 + self.member_bits(f.ty, f.type_ref.as_ref()))
                    .max()
                    .unwrap_or(0)
            })
        })
    }

    /// Bit span of a member: `ty.bits()` for scalar/array/string types,
    /// the record span (× element count) for a `Record` member.
    /// `0` when the named type is missing — lint names that separately.
    pub fn member_bits(&self, ty: DataType, tref: Option<&TypeRef>) -> u64 {
        member_bits_in(&self.types, ty, tref)
    }

    /// Sequence-unit bit width `length` counts in: an array's element, an
    /// octet for `string`/`bytes`, the record span for `Record` members.
    pub fn member_seq_unit_bits(&self, ty: DataType, tref: Option<&TypeRef>) -> u64 {
        match ty {
            DataType::Record => tref.and_then(|t| self.type_span(&t.name)).unwrap_or(0),
            _ => ty.seq_unit_bits(),
        }
    }

    /// A decoded-key path — `pos.x`, `history[2].z`, `arr[0]`,
    /// `pos.inner.a` — resolved against `members` and [`Dictionary::types`]
    /// to the leaf's wire place. `None` when the path does not resolve to
    /// a member or a leaf.
    pub fn resolve_path<'a, M: MemberLayout>(
        &'a self,
        members: &[M],
        path: &str,
    ) -> Option<LeafPlace<'a>> {
        // One path step: `name` or `name[i]` — splits into (name, index).
        fn step(s: &str) -> Option<(&str, u64)> {
            match s.split_once('[') {
                Some((n, tail)) => Some((n, tail.strip_suffix(']')?.parse().ok()?)),
                None => Some((s, 0)),
            }
        }
        let mut segs = path.split('.');
        let (mut name, mut idx) = step(segs.next()?)?;
        let m = members.iter().find(|m| m.m_name() == name)?;
        let mut off = m.m_offset();
        let mut ty = m.m_ty();
        let mut tref = m.m_type_ref().cloned();
        let mut en = m.m_endianness();
        let mut leaf = None;
        loop {
            // `name[i]` steps to the element's place; the type becomes the
            // element's own (array element, or the record for a record array).
            if idx > 0 {
                let span = self.member_bits(ty, tref.as_ref());
                let unit = self.member_seq_unit_bits(ty, tref.as_ref());
                if unit == 0 || idx >= span / unit {
                    return None;
                }
                off = off.checked_add(idx.saturating_mul(unit).min(u32::MAX as u64) as u32)?;
                ty = match ty {
                    DataType::Array(e, _) => e.dtype(),
                    other => other,
                };
                if ty != DataType::Record {
                    tref = None;
                }
            }
            let Some(seg) = segs.next() else {
                return Some(LeafPlace {
                    offset_bits: off,
                    ty,
                    type_ref: tref,
                    endianness: en,
                    leaf,
                });
            };
            (name, idx) = step(seg)?;
            // Descend into the record member's leaves.
            if ty != DataType::Record {
                return None;
            }
            let l = self
                .named_type(&tref.as_ref()?.name)?
                .fields
                .iter()
                .find(|f| f.name == name)?;
            off = off.checked_add(l.offset_bits)?;
            ty = l.ty;
            tref = l.type_ref.clone();
            en = l.endianness;
            leaf = Some(l);
        }
    }
}

/// A resolved decoded-key path — the leaf's wire place plus, when the
/// path descended into a `[[type]]`, the leaf member itself (its `if`
/// condition and annotations live there).
#[derive(Debug, Clone)]
pub struct LeafPlace<'a> {
    pub offset_bits: u32,
    pub ty: DataType,
    pub type_ref: Option<TypeRef>,
    pub endianness: Option<Endianness>,
    /// The `[[type.field]]` leaf — `Some` only for a path that went
    /// through a record.
    pub leaf: Option<&'a Field>,
}

/// `[mission]`: identity, version and onboard conventions.
#[derive(Debug, Clone, PartialEq)]
pub struct Mission {
    pub name: String,
    /// Semantic version of this dictionary; what `flightzen diff` classifies.
    pub version: Version,
    /// Default byte order for multi-octet fields.
    pub endianness: Endianness,
    /// Onboard time code used in secondary headers.
    pub time_code: Option<TimeCode>,
    /// Spacecraft identifier (TM/TC frame SCID), if known.
    pub spacecraft_id: Option<u16>,
    /// Transfer frame layout, if the dictionary describes the link layer.
    pub frame: Option<FrameConfig>,
    pub description: Option<String>,
}

/// Semantic version `MAJOR.MINOR.PATCH` (pre-release and build metadata are
/// kept verbatim, not interpreted).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub suffix: String,
}

impl Version {
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
            suffix: String::new(),
        }
    }

    /// Parses `MAJOR.MINOR.PATCH[-pre][+build]`.
    pub fn parse(s: &str) -> Option<Self> {
        let cut = s.find(['-', '+']).unwrap_or(s.len());
        let (core_part, suffix) = s.split_at(cut);
        let mut it = core_part.split('.');
        let num = |p: Option<&str>| -> Option<u64> {
            let p = p?;
            if p.is_empty() || (p.len() > 1 && p.starts_with('0')) {
                return None;
            }
            p.parse().ok()
        };
        let v = Self {
            major: num(it.next())?,
            minor: num(it.next())?,
            patch: num(it.next())?,
            suffix: suffix.into(),
        };
        if it.next().is_some() {
            return None;
        }
        Some(v)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}.{}.{}{}",
            self.major, self.minor, self.patch, self.suffix
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Endianness {
    Big,
    Little,
}

impl Endianness {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Big => "big",
            Self::Little => "little",
        }
    }
}

/// CCSDS 301.0-B onboard time code.
#[derive(Debug, Clone, PartialEq)]
pub enum TimeCode {
    /// CCSDS Unsegmented time Code.
    Cuc {
        coarse_octets: u8,
        fine_octets: u8,
        epoch: Epoch,
    },
    /// CCSDS Day Segmented time code (16- or 24-bit day, ms of day, optional
    /// sub-ms octets).
    Cds {
        day_octets: u8,
        submillis_octets: u8,
        epoch: Epoch,
    },
}

impl TimeCode {
    /// Encoded length in octets (no P-field; the format is implicit).
    pub fn len(&self) -> usize {
        match *self {
            Self::Cuc {
                coarse_octets,
                fine_octets,
                ..
            } => coarse_octets as usize + fine_octets as usize,
            Self::Cds {
                day_octets,
                submillis_octets,
                ..
            } => day_octets as usize + 4 + submillis_octets as usize,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn epoch(&self) -> &Epoch {
        match self {
            Self::Cuc { epoch, .. } | Self::Cds { epoch, .. } => epoch,
        }
    }
}

/// A TAI epoch, stored as the text from the dictionary and as nanoseconds since
/// the CCSDS TAI epoch 1958-01-01T00:00:00 TAI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Epoch {
    pub text: String,
    pub tai_ns_since_1958: i128,
}

/// TM transfer frame layout (CCSDS 132.0-B).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TmFrameConfig {
    /// Total frame length in octets, including header and trailer, excluding ASM.
    pub length: u16,
    /// Operational Control Field (4 octets) present.
    pub ocf: bool,
    /// Frame Error Control Field (CRC-16-CCITT, 2 octets) present.
    pub fecf: bool,
    /// Each frame is preceded by the 0x1ACFFC1D attached sync marker.
    pub asm: bool,
}

/// AOS transfer frame layout (CCSDS 732.0-B).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AosFrameConfig {
    /// Total frame length in octets, including header and trailer, excluding ASM.
    pub length: u16,
    /// Transfer Frame Insert Zone length in octets (0 when absent).
    pub insert_zone: u8,
    /// Frame Header Error Control (2 octets, B-4/B-5) present; carried
    /// opaquely — FlightZen does not Reed-Solomon-correct the header.
    pub fhec: bool,
    /// Operational Control Field (4 octets) present.
    pub ocf: bool,
    /// Frame Error Control Field (CRC-16-CCITT, 2 octets) present.
    pub fecf: bool,
    /// Each frame is preceded by the 0x1ACFFC1D attached sync marker.
    pub asm: bool,
}

/// TC telecommand transfer frame layout (CCSDS 232.0-B). Unlike the
/// downlink protocols a TC frame declares its own length in the header —
/// `length` is the mission-phase *maximum* that bounds the 10-bit field,
/// and the size `sim --frames` packs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcFrameConfig {
    /// Maximum frame length in octets (1..=1024, the 10-bit field's reach).
    pub length: u16,
    /// Frame Error Control Field (CRC-16-CCITT, 2 octets) present.
    pub fecf: bool,
    /// Each frame is preceded by the 0x1ACFFC1D attached sync marker.
    /// (The physical-layer CLTU coding is out of scope, like FEC elsewhere.)
    pub asm: bool,
    /// A 1-octet segment header (sequence flags + MAP ID) opens the data
    /// field; required for packets that span frames on a MAP channel.
    pub seg_hdr: bool,
}

/// Frame check sequence on a USLP link (CCSDS 732.1-B): no trailer,
/// CRC-16-CCITT (2 octets), or the Proximity-1 CRC-32 (4 octets,
/// polynomial 0xA00805).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UslpFecf {
    None,
    Crc16,
    Crc32,
}

impl UslpFecf {
    /// Trailer length in octets.
    pub fn len(&self) -> usize {
        match self {
            Self::None => 0,
            Self::Crc16 => 2,
            Self::Crc32 => 4,
        }
    }

    /// True when no frame check sequence is appended.
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::None)
    }
}

/// USLP unified space data link frame layout (CCSDS 732.1-B). The
/// primary header is variable (4–14 octets): the truncated-frame flag
/// selects a 4-octet form with no length field, so `truncated_length`
/// must be configured when a link uses them. `length` is otherwise the
/// mission-phase *maximum* bounding the 16-bit length field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UslpFrameConfig {
    /// Maximum frame length in octets (9..=65535).
    pub length: u16,
    /// Insert zone octets between the VC frame count and the data zone
    /// header.
    pub insert_zone: u16,
    /// VC frame count width `sim --frames` writes (0–7 octets; decode
    /// reads whatever each frame declares).
    pub vc_count_octets: u8,
    /// MAP ID `sim --frames` writes (decode reads it per frame).
    pub map_id: u8,
    /// Link direction: uplink carries telecommand and marks the SCID
    /// the destination (source-or-destination flag 1); downlink carries
    /// telemetry (0).
    pub uplink: bool,
    /// Frame check sequence.
    pub fecf: UslpFecf,
    /// Fixed length of truncated transfer frames on this link — their
    /// header carries no length field.
    pub truncated_length: Option<u16>,
    /// Each frame is preceded by the 0x1ACFFC1D attached sync marker.
    pub asm: bool,
}

/// Which space data link protocol frames the stream. A mission has one
/// physical channel layout, so the dictionary keeps a single slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameConfig {
    /// CCSDS 132.0-B TM frames (`[mission] tm_frame = {...}`).
    Tm(TmFrameConfig),
    /// CCSDS 732.0-B AOS frames, M_PDU packet service
    /// (`[mission] aos_frame = {...}`).
    Aos(AosFrameConfig),
    /// CCSDS 232.0-B TC telecommand frames (`[mission] tc_frame = {...}`).
    Tc(TcFrameConfig),
    /// CCSDS 732.1-B USLP frames (`[mission] uslp_frame = {...}`).
    Uslp(UslpFrameConfig),
}

impl FrameConfig {
    /// Frame length bound in octets, excluding the attached sync marker.
    /// For TC/USLP this is the configured maximum — each frame declares
    /// its own length in the header.
    pub fn length(&self) -> u16 {
        match self {
            Self::Tm(c) => c.length,
            Self::Aos(c) => c.length,
            Self::Tc(c) => c.length,
            Self::Uslp(c) => c.length,
        }
    }

    /// True when each frame is preceded by the attached sync marker.
    pub fn asm(&self) -> bool {
        match self {
            Self::Tm(c) => c.asm,
            Self::Aos(c) => c.asm,
            Self::Tc(c) => c.asm,
            Self::Uslp(c) => c.asm,
        }
    }

    /// `tm_frame` / `aos_frame` / `tc_frame` / `uslp_frame` — the
    /// dictionary key that declares it.
    pub fn dict_key(&self) -> &'static str {
        match self {
            Self::Tm(_) => "tm_frame",
            Self::Aos(_) => "aos_frame",
            Self::Tc(_) => "tc_frame",
            Self::Uslp(_) => "uslp_frame",
        }
    }
}

/// One telemetry packet definition.
#[derive(Debug, Clone, PartialEq)]
pub struct Packet {
    pub name: String,
    /// 11-bit application process identifier.
    pub apid: u16,
    pub secondary_header: SecondaryHeader,
    /// PUS service type, when the APID carries several packet kinds.
    pub service: Option<u8>,
    /// PUS message subtype.
    pub subservice: Option<u8>,
    /// Tells this packet apart from others on the same APID by the value of
    /// one of its own fields (a packet ID in the application data).
    pub id: Option<IdMatch>,
    /// Nominal generation rate.
    pub rate_hz: Option<f64>,
    /// Declared application-data length in octets (excluding secondary header
    /// and packet error control). `None` means variable / derived from fields.
    pub length_bytes: Option<u32>,
    /// The last two octets of the packet are a CRC-16-CCITT over the rest.
    pub crc: bool,
    pub description: Option<String>,
    pub fields: Vec<Field>,
}

/// Secondary header kinds FlightZen understands (header only, per ECSS-E-ST-70-41C).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecondaryHeader {
    None,
    /// PUS-C TM secondary header: version/time status, service, subservice,
    /// message type counter, destination id, onboard time (mission time code).
    PusTmV2,
    /// PUS-C TC secondary header: version/ack flags, service, subservice, source id.
    PusTcV2,
    /// Mission-specific secondary header (for example the cFE telemetry
    /// header): the packet's secondary header flag is set, and the header
    /// octets are described by the packet's own fields. Occupies no octets
    /// of its own, so field offsets start right after the primary header.
    Custom,
}

impl SecondaryHeader {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::PusTmV2 => "pus_tm_v2",
            Self::PusTcV2 => "pus_tc_v2",
            Self::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "none" => Self::None,
            "pus_tm_v2" => Self::PusTmV2,
            "pus_tc_v2" => Self::PusTcV2,
            "custom" => Self::Custom,
            _ => return None,
        })
    }

    /// Length in octets for a given mission time code.
    pub fn len(self, time_code: Option<&TimeCode>) -> usize {
        match self {
            Self::None | Self::Custom => 0,
            Self::PusTmV2 => 7 + time_code.map_or(0, TimeCode::len),
            Self::PusTcV2 => 5,
        }
    }
}

/// A telemetry parameter inside a packet.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    pub offset_bits: u32,
    pub ty: DataType,
    /// Overrides the mission default byte order.
    pub endianness: Option<Endianness>,
    /// Runtime element/octet count source for a capped `u8[N]` or
    /// `string[N]`/`bytes[N]` member.
    pub length: Option<LenSource>,
    /// Terminator octet for a `string[N]`/`bytes[N]` member: the runtime
    /// span ends at the first matching octet (inclusive). Mutually
    /// exclusive with `length`.
    pub terminator: Option<u8>,
    /// Presence condition (`if = "mode == 2"`): the member decodes only
    /// when the named earlier member's raw value satisfies it. `None` =
    /// always present.
    pub if_: Option<Cond>,
    /// Derived member (`expr = "rate * count"`): no wire span — the value
    /// is computed from earlier members' raws after they decode.
    pub expr: Option<Expr>,
    /// The `[[type]]` this member is a record of — `Some` exactly when
    /// `ty` is `DataType::Record`.
    pub type_ref: Option<TypeRef>,
    pub calibration: Option<CalibrationRef>,
    pub unit: Option<String>,
    pub limits: Option<Limits>,
    /// Discrete states, `raw -> label`.
    pub enumeration: Vec<EnumEntry>,
    pub description: Option<String>,
}

/// A named record type (`[[type]]`): members with `offset_bits` relative
/// to the record start, declared the same way packet members are. A record
/// is fixed-width — its members may not carry `length`, `expr` or
/// `terminator` (lint FZ024), though a member may itself reference another
/// fixed `[[type]]`.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedType {
    pub name: String,
    pub fields: Vec<Field>,
    pub description: Option<String>,
    /// Wire span in bits when it exceeds the last member's end — tail
    /// padding an importer knows about (C alignment, a trailing EDS
    /// `PaddingEntry`). `None` means "max member end".
    pub size_bits: Option<u64>,
}

/// A member's reference to a `[[type]]`: `type = "Vec3"` is `count: 1`,
/// `type = "Vec3[4]"` a fixed array of records, `+ length` a variable
/// array (`length` counts records — the cap is `count`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeRef {
    pub name: String,
    /// Element count — `Vec3[4]`'s `4`; `1` for a bare `type = "Vec3"`.
    pub count: u16,
}

impl fmt::Display for TypeRef {
    /// Canonical spelling: `Vec3`, or `Vec3[4]` when `count > 1`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.count {
            1 => f.write_str(&self.name),
            n => write!(f, "{}[{n}]", self.name),
        }
    }
}

/// A command (telecommand) definition.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub name: String,
    pub apid: u16,
    pub service: Option<u8>,
    pub subservice: Option<u8>,
    pub secondary_header: SecondaryHeader,
    /// Tells this command apart from others on the same APID by the value of
    /// one of its own arguments (an opcode in the application data).
    pub id: Option<IdMatch>,
    pub description: Option<String>,
    pub args: Vec<Argument>,
}

/// Identifies one definition among several sharing an APID: the named
/// unsigned-integer field (or argument) of that definition holds `value`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdMatch {
    pub field: String,
    pub value: u64,
}

/// Runtime length of a capped byte field (`u8[N]` or `string[N]`).
///
/// The declared type always carries the hard cap. A member in the middle of
/// a packet still reserves its whole cap on the wire; when it is last, the
/// packet may end after the runtime count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LenSource {
    /// Another unsigned-integer member declared earlier on the wire carries
    /// the element/octet count.
    Member(String),
    /// The member occupies all remaining application-data octets.
    RestOfPacket,
}

/// Comparison operator of a member `if` condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl CmpOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }

    /// `a <op> b`.
    pub fn test(self, a: i128, b: i128) -> bool {
        match self {
            Self::Eq => a == b,
            Self::Ne => a != b,
            Self::Lt => a < b,
            Self::Le => a <= b,
            Self::Gt => a > b,
            Self::Ge => a >= b,
        }
    }
}

/// A member presence condition: `if = "mode == 2"` — the member decodes only
/// when the named earlier member's raw value satisfies the comparison.
///
/// A conditional member in the middle of a packet keeps its span on the
/// wire (the bytes are ignored when the condition fails); when it is the
/// last member on the wire its span may be absent entirely — the same rule
/// XTCE's `IncludeCondition` gives every entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cond {
    /// Earlier member whose raw value the comparison reads.
    pub member: String,
    pub op: CmpOp,
    /// Integer compared against the member's raw value.
    pub value: i64,
}

impl Cond {
    /// Parses `"<member> <op> <int>"` — `mode == 2`, `flags != 0x10`,
    /// `level <= -3`; the spaces around the operator are optional.
    pub fn parse(s: &str) -> Option<Self> {
        for op in ["==", "!=", "<=", ">=", "<", ">"] {
            let Some(i) = s.find(op) else { continue };
            let member = s[..i].trim();
            let value = parse_int(s[i + op.len()..].trim())?;
            if member.is_empty() {
                return None;
            }
            return Some(Self {
                member: member.into(),
                op: match op {
                    "==" => CmpOp::Eq,
                    "!=" => CmpOp::Ne,
                    "<=" => CmpOp::Le,
                    ">=" => CmpOp::Ge,
                    "<" => CmpOp::Lt,
                    _ => CmpOp::Gt,
                },
                value,
            });
        }
        None
    }

    /// Whether `raw` satisfies the condition.
    pub fn test(&self, raw: i128) -> bool {
        self.op.test(raw, self.value as i128)
    }
}

impl fmt::Display for Cond {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} {}", self.member, self.op.as_str(), self.value)
    }
}

/// An arithmetic operator of a member `expr` expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArithOp {
    Add,
    Sub,
    Mul,
    Div,
}

impl ArithOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
        }
    }

    /// Precedence level (`*`/`/` bind tighter than `+`/`-`).
    fn level(self) -> u8 {
        match self {
            Self::Mul | Self::Div => 2,
            Self::Add | Self::Sub => 1,
        }
    }

    /// `a <op> b` in saturating `i64` arithmetic; `None` on a zero divisor
    /// (the derived member is then absent).
    fn apply(self, a: i64, b: i64) -> Option<i64> {
        match self {
            Self::Add => Some(a.saturating_add(b)),
            Self::Sub => Some(a.saturating_sub(b)),
            Self::Mul => Some(a.saturating_mul(b)),
            Self::Div => (b != 0).then(|| a.saturating_div(b)),
        }
    }
}

/// A derived-member expression (`expr = "rate * count + 1"`): integer
/// `+ - * /`, member operands and integer literals, parentheses. Every
/// operation saturates at `i64` and division truncates toward zero, so the
/// result is identical on every generated surface.
///
/// Operands are earlier members' *raw* values — a member that may be
/// absent (conditional, or itself a maybe-absent derived member) makes the
/// whole expression absent when it is. The result saturates into the
/// member's declared `type`, which must be an integer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    Lit(i64),
    /// Earlier member's raw value.
    Member(String),
    Bin(ArithOp, Box<Expr>, Box<Expr>),
}

impl Expr {
    /// Parses `expr` text: `a + b * (c - 2)`, operands `[A-Za-z_][\w]*` or
    /// integers in decimal, `0x` hex or `0b` binary, `*`/`/` binding
    /// tighter than `+`/`-`, unary `-` allowed on any operand.
    pub fn parse(s: &str) -> Option<Self> {
        let toks = lex_expr(s)?;
        let mut p = toks.as_slice();
        let e = expr_prec(&mut p, 1);
        (p.is_empty()).then_some(e).flatten()
    }

    /// Every member operand's name.
    pub fn members(&self) -> Vec<&str> {
        let mut v = Vec::new();
        self.collect(&mut |e| {
            if let Self::Member(n) = e {
                v.push(n.as_str());
            }
        });
        v
    }

    /// Every member operand's name, mutably (for rename chasing).
    pub fn members_mut(&mut self, f: impl Fn(&mut String)) {
        self.walk_mut(&mut |e| {
            if let Self::Member(n) = e {
                f(n);
            }
        });
    }

    fn collect<'a>(&'a self, f: &mut impl FnMut(&'a Self)) {
        f(self);
        if let Self::Bin(_, a, b) = self {
            a.collect(f);
            b.collect(f);
        }
    }

    fn walk_mut(&mut self, f: &mut impl FnMut(&mut Self)) {
        f(self);
        if let Self::Bin(_, a, b) = self {
            a.walk_mut(f);
            b.walk_mut(f);
        }
    }

    /// Whether any `/` occurs — the member can go absent on a zero divisor.
    pub fn has_div(&self) -> bool {
        let mut found = false;
        self.collect(&mut |e| {
            found |= matches!(e, Self::Bin(ArithOp::Div, _, _));
        });
        found
    }

    /// Evaluates over earlier members' raws (`get` by name; `None` = the
    /// member is absent). `None` when an operand is absent or a divisor is
    /// zero — the member decodes to no value then.
    pub fn eval(&self, get: &mut impl FnMut(&str) -> Option<i64>) -> Option<i64> {
        match self {
            Self::Lit(v) => Some(*v),
            Self::Member(n) => get(n),
            Self::Bin(op, a, b) => op.apply(a.eval(get)?, b.eval(get)?),
        }
    }
}

/// Expression tokens: names, integer literals (sign left to the parser),
/// operators and parentheses.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Name(String),
    Int(i64),
    Op(ArithOp),
    LParen,
    RParen,
}

fn lex_expr(s: &str) -> Option<Vec<Tok>> {
    let b = s.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            c if c.is_ascii_whitespace() => i += 1,
            b'+' => {
                toks.push(Tok::Op(ArithOp::Add));
                i += 1;
            }
            b'-' => {
                toks.push(Tok::Op(ArithOp::Sub));
                i += 1;
            }
            b'*' => {
                toks.push(Tok::Op(ArithOp::Mul));
                i += 1;
            }
            b'/' => {
                toks.push(Tok::Op(ArithOp::Div));
                i += 1;
            }
            b'(' => {
                toks.push(Tok::LParen);
                i += 1;
            }
            b')' => {
                toks.push(Tok::RParen);
                i += 1;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                // Decoded-key suffixes — `.leaf` and `[2]` — so an expr may
                // read record/array leaves (`pos.x`, `history[0].z`). A `.`
                // or `[` not completing a segment ends the name.
                while i < b.len() {
                    if b[i] == b'.' {
                        let mut k = i + 1;
                        while k < b.len() && (b[k].is_ascii_alphanumeric() || b[k] == b'_') {
                            k += 1;
                        }
                        if k == i + 1 {
                            break;
                        }
                        i = k;
                    } else if b[i] == b'[' {
                        let mut k = i + 1;
                        while k < b.len() && b[k].is_ascii_digit() {
                            k += 1;
                        }
                        if k == i + 1 || b.get(k) != Some(&b']') {
                            break;
                        }
                        i = k + 1;
                    } else {
                        break;
                    }
                }
                toks.push(Tok::Name(s[start..i].into()));
            }
            c if c.is_ascii_digit() => {
                let start = i;
                if s[i..].starts_with("0x") || s[i..].starts_with("0b") {
                    i += 2;
                    while i < b.len() && b[i].is_ascii_alphanumeric() {
                        i += 1;
                    }
                } else {
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                toks.push(Tok::Int(parse_int(&s[start..i])?));
            }
            _ => return None,
        }
    }
    Some(toks)
}

/// Precedence-climbing parse; `p` advances past the consumed tokens.
fn expr_prec(p: &mut &[Tok], min: u8) -> Option<Expr> {
    let mut lhs = expr_atom(p)?;
    while let Some(Tok::Op(op)) = p.first() {
        if op.level() < min {
            break;
        }
        *p = &p[1..];
        let rhs = expr_prec(p, op.level() + 1)?;
        lhs = Expr::Bin(*op, Box::new(lhs), Box::new(rhs));
    }
    Some(lhs)
}

fn expr_atom(p: &mut &[Tok]) -> Option<Expr> {
    let e = match p.first()? {
        Tok::Name(n) => Expr::Member(n.clone()),
        Tok::Int(v) => Expr::Lit(*v),
        Tok::Op(ArithOp::Sub) => {
            *p = &p[1..];
            return expr_atom(p)
                .map(|e| Expr::Bin(ArithOp::Sub, Box::new(Expr::Lit(0)), Box::new(e)));
        }
        Tok::LParen => {
            *p = &p[1..];
            let e = expr_prec(p, 1)?;
            match p.first() {
                Some(Tok::RParen) => e,
                _ => return None,
            }
        }
        _ => return None,
    };
    *p = &p[1..];
    Some(e)
}

impl fmt::Display for Expr {
    /// Canonical text: `a + b * (c - 2)` — parentheses only where
    /// precedence or associativity needs them. Each child parenthesises
    /// when its level is below `min`: the left-associative parse means a
    /// right child at the *same* level would regroup (`a - b - c` parses
    /// as `(a - b) - c`), so its `min` is one higher than the left's.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn show(e: &Expr, f: &mut fmt::Formatter<'_>, min: u8) -> fmt::Result {
            match e {
                Expr::Lit(v) => write!(f, "{v}"),
                Expr::Member(n) => f.write_str(n),
                Expr::Bin(op, a, b) => {
                    let parens = op.level() < min;
                    if parens {
                        write!(f, "(")?;
                    }
                    show(a, f, op.level())?;
                    write!(f, " {} ", op.as_str())?;
                    show(b, f, op.level() + 1)?;
                    if parens {
                        write!(f, ")")?;
                    }
                    Ok(())
                }
            }
        }
        show(self, f, 0)
    }
}

/// An integer literal in decimal, `0x` hex or `0b` binary, optionally
/// negative (`-3`, `-0x1F`).
fn parse_int(s: &str) -> Option<i64> {
    let (neg, body) = match s.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, s),
    };
    let v = if let Some(h) = body.strip_prefix("0x") {
        i64::from_str_radix(h, 16).ok()?
    } else if let Some(b) = body.strip_prefix("0b") {
        i64::from_str_radix(b, 2).ok()?
    } else {
        body.parse().ok()?
    };
    Some(if neg { -v } else { v })
}

/// The layout surface a wire member exposes — shared by packet fields,
/// command arguments and `[[type]]` members so helpers (leaf-path
/// resolution, span math) work over any member list.
pub trait MemberLayout {
    fn m_name(&self) -> &str;
    fn m_offset(&self) -> u32;
    fn m_ty(&self) -> DataType;
    fn m_type_ref(&self) -> Option<&TypeRef>;
    fn m_endianness(&self) -> Option<Endianness>;
}

impl MemberLayout for Field {
    fn m_name(&self) -> &str {
        &self.name
    }
    fn m_offset(&self) -> u32 {
        self.offset_bits
    }
    fn m_ty(&self) -> DataType {
        self.ty
    }
    fn m_type_ref(&self) -> Option<&TypeRef> {
        self.type_ref.as_ref()
    }
    fn m_endianness(&self) -> Option<Endianness> {
        self.endianness
    }
}

/// A command argument.
#[derive(Debug, Clone, PartialEq)]
pub struct Argument {
    pub name: String,
    pub offset_bits: u32,
    pub ty: DataType,
    pub endianness: Option<Endianness>,
    /// Runtime element/octet count source for a capped `u8[N]` or
    /// `string[N]`/`bytes[N]` member.
    pub length: Option<LenSource>,
    /// Terminator octet for a `string[N]`/`bytes[N]` member, as on
    /// [`Field::terminator`].
    pub terminator: Option<u8>,
    /// Presence condition (`if = "mode == 2"`), as on [`Field`].
    pub if_: Option<Cond>,
    /// The `[[type]]` this argument is a record of, as on [`Field::type_ref`].
    pub type_ref: Option<TypeRef>,
    pub calibration: Option<CalibrationRef>,
    pub unit: Option<String>,
    /// Valid engineering range `[min, max]`.
    pub range: Option<[f64; 2]>,
    pub enumeration: Vec<EnumEntry>,
    pub default: Option<f64>,
    pub description: Option<String>,
}

impl MemberLayout for Argument {
    fn m_name(&self) -> &str {
        &self.name
    }
    fn m_offset(&self) -> u32 {
        self.offset_bits
    }
    fn m_ty(&self) -> DataType {
        self.ty
    }
    fn m_type_ref(&self) -> Option<&TypeRef> {
        self.type_ref.as_ref()
    }
    fn m_endianness(&self) -> Option<Endianness> {
        self.endianness
    }
}

/// Wire type of a field or argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataType {
    /// Unsigned integer, 1..=64 bits.
    Uint(u8),
    /// Two's-complement signed integer, 2..=64 bits.
    Int(u8),
    /// IEEE 754 binary32.
    F32,
    /// IEEE 754 binary64.
    F64,
    /// Fixed-count array of a scalar element, `u8[16]`-style: `count`
    /// contiguous elements, `offset_bits` pointing at element 0. Element
    /// order follows the field endianness.
    Array(Scalar, u16),
    /// Octet-aligned text of `octets` bytes, `string[32]`-style. Decoded up
    /// to the first NUL octet; bytes beyond are padding.
    Text(u16),
    /// Opaque octet block of `octets` bytes, `bytes[512]`-style: one blob
    /// value (`raw` is a `0x…` hex string), no engineering value.
    Bytes(u16),
    /// A `[[type]]` record — a unit variant keeping `DataType: Copy`; the
    /// referenced type (and element count) live on the member's
    /// `type_ref`. A record has no intrinsic span: resolve it through
    /// [`Dictionary::member_bits`].
    Record,
}

/// Element type of an array field — every scalar wire type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scalar {
    Uint(u8),
    Int(u8),
    F32,
    F64,
}

impl Scalar {
    /// The scalar [`DataType`] one element decodes with.
    pub fn dtype(self) -> DataType {
        match self {
            Self::Uint(n) => DataType::Uint(n),
            Self::Int(n) => DataType::Int(n),
            Self::F32 => DataType::F32,
            Self::F64 => DataType::F64,
        }
    }

    /// Parses `u1`..`u64`, `i2`..`i64`, `f32`, `f64`.
    pub fn parse(s: &str) -> Option<Self> {
        Some(match DataType::parse(s)? {
            DataType::Uint(n) => Self::Uint(n),
            DataType::Int(n) => Self::Int(n),
            DataType::F32 => Self::F32,
            DataType::F64 => Self::F64,
            _ => return None,
        })
    }
}

impl fmt::Display for Scalar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.dtype().fmt(f)
    }
}

pub(crate) fn parse_count(s: &str) -> Option<u16> {
    if s.is_empty() || (s.len() > 1 && s.starts_with('0')) || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    s.parse().ok().filter(|n: &u16| *n > 0)
}

impl DataType {
    /// Total span in bits (all elements of an array, all octets of a string).
    ///
    /// Panics on `Record` — a record's span lives behind the member's
    /// `type_ref`; resolve it through [`Dictionary::member_bits`].
    pub fn bits(self) -> u32 {
        match self {
            Self::Uint(n) | Self::Int(n) => n as u32,
            Self::F32 => 32,
            Self::F64 => 64,
            Self::Array(e, n) => e.dtype().bits() * n as u32,
            Self::Text(o) | Self::Bytes(o) => o as u32 * 8,
            Self::Record => panic!("a record has no intrinsic span — use Dictionary::member_bits"),
        }
    }

    /// The scalar type values decode with: the element type for arrays,
    /// `u8` for strings (their octets), `self` for scalars.
    ///
    /// Panics on `Record` — a record decodes per leaf, never as a value.
    pub fn elem_dtype(self) -> DataType {
        match self {
            Self::Array(e, _) => e.dtype(),
            Self::Text(_) | Self::Bytes(_) => Self::Uint(8),
            Self::Record => panic!("a record decodes per leaf, never as a scalar"),
            scalar => scalar,
        }
    }

    /// `Some(count)` for `ty[count]` arrays.
    pub fn count(self) -> Option<u16> {
        match self {
            Self::Array(_, n) => Some(n),
            _ => None,
        }
    }

    /// The `Scalar` for a scalar type; `None` for arrays and strings.
    pub fn scalar(self) -> Option<Scalar> {
        Some(match self {
            Self::Uint(n) => Scalar::Uint(n),
            Self::Int(n) => Scalar::Int(n),
            Self::F32 => Scalar::F32,
            Self::F64 => Scalar::F64,
            _ => return None,
        })
    }

    /// Parses `u1`..`u64`, `i2`..`i64`, `f32`, `f64`, a fixed array
    /// `u8[16]`/`f32[4]` (scalar elements, count ≥ 1), a string
    /// `string[32]` or an opaque block `bytes[512]` (octets ≥ 1).
    pub fn parse(s: &str) -> Option<Self> {
        if let Some((head, tail)) = s.split_once('[') {
            let n = parse_count(tail.strip_suffix(']')?)?;
            return if head == "string" {
                Some(Self::Text(n))
            } else if head == "bytes" {
                Some(Self::Bytes(n))
            } else {
                Some(Self::Array(Scalar::parse(head)?, n))
            };
        }
        match s {
            "f32" => return Some(Self::F32),
            "f64" => return Some(Self::F64),
            _ => {}
        }
        let (kind, n) = s.split_at(1.min(s.len()));
        if n.is_empty() || n.starts_with('0') || !n.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n: u8 = n.parse().ok()?;
        match kind {
            "u" if (1..=64).contains(&n) => Some(Self::Uint(n)),
            "i" if (2..=64).contains(&n) => Some(Self::Int(n)),
            _ => None,
        }
    }

    /// Smallest and largest raw values one value can hold, as `f64`
    /// (per element for arrays, per octet for strings).
    pub fn raw_range(self) -> (f64, f64) {
        match self {
            Self::Uint(n) => (0.0, max_unsigned(n) as f64),
            Self::Int(n) => {
                let half = 1u128 << (n - 1);
                (-(half as f64), (half - 1) as f64)
            }
            Self::F32 => (f32::MIN as f64, f32::MAX as f64),
            Self::F64 => (f64::MIN, f64::MAX),
            Self::Array(e, _) => e.dtype().raw_range(),
            Self::Text(_) | Self::Bytes(_) => Self::Uint(8).raw_range(),
            Self::Record => panic!("a record has no scalar raw range"),
        }
    }

    /// True for a scalar IEEE float type (arrays are containers, not floats).
    pub fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    /// True for `string[N]` text fields.
    pub fn is_text(self) -> bool {
        matches!(self, Self::Text(_))
    }

    /// True when the type can be variable-length: a capped sequence —
    /// `scalar[N]` (the count is in elements), `string[N]`/`bytes[N]`
    /// (in octets) or `Vec3[N]` (in records — the cap is `type_ref.count`).
    pub fn is_capped_seq(self) -> bool {
        matches!(
            self,
            Self::Array(..) | Self::Text(_) | Self::Bytes(_) | Self::Record
        )
    }

    /// Bit width of one sequence unit: an array's element, an octet for
    /// `string`/`bytes` — the unit `length` counts in.
    ///
    /// Panics on `Record` — its unit is the record span; resolve through
    /// [`Dictionary::member_seq_unit_bits`].
    pub fn seq_unit_bits(self) -> u64 {
        match self {
            Self::Array(elem, _) => elem.dtype().bits() as u64,
            Self::Record => {
                panic!("a record's unit is its type span — use Dictionary::member_seq_unit_bits")
            }
            _ => 8,
        }
    }
}

impl fmt::Display for DataType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Uint(n) => write!(f, "u{n}"),
            Self::Int(n) => write!(f, "i{n}"),
            Self::F32 => f.write_str("f32"),
            Self::F64 => f.write_str("f64"),
            Self::Array(e, n) => write!(f, "{e}[{n}]"),
            Self::Text(o) => write!(f, "string[{o}]"),
            Self::Bytes(o) => write!(f, "bytes[{o}]"),
            // The member's `type_ref` names it; this only surfaces where a
            // serializer forgot that — kept unparseable on purpose.
            Self::Record => f.write_str("<record>"),
        }
    }
}

pub(crate) fn max_unsigned(bits: u8) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    }
}

/// Maps a source-format name onto a legal member name: `.`, `[` and `]`
/// are reserved for the dotted and indexed keys decoded values carry
/// (`position.x`, `a[2]` — FZ023). Importers run every member, type and
/// argument name through this.
pub fn sanitize_name(n: &str) -> String {
    n.chars()
        .map(|c| if matches!(c, '.' | '[' | ']') { '_' } else { c })
        .collect()
}

/// Either an inline calibration or a reference to a `[[calibration]]` by name.
#[derive(Debug, Clone, PartialEq)]
pub enum CalibrationRef {
    Inline(Calibration),
    Named(String),
}

/// A `[[calibration]]` entry.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedCalibration {
    pub name: String,
    pub calibration: Calibration,
    pub description: Option<String>,
}

/// Raw-to-engineering conversion.
#[derive(Debug, Clone, PartialEq)]
pub enum Calibration {
    /// `eng = c0 + c1*raw + c2*raw^2 + ...`
    Poly { coeffs: Vec<f64> },
    /// Piecewise-linear table of `[raw, eng]` points, sorted by raw.
    /// Values outside the table are extrapolated from the end segments.
    Table { points: Vec<[f64; 2]> },
}

impl Calibration {
    /// Applies the calibration. Deterministic: Horner evaluation and linear
    /// interpolation only, no transcendental functions.
    pub fn apply(&self, raw: f64) -> f64 {
        match self {
            Self::Poly { coeffs } => coeffs.iter().rev().fold(0.0, |acc, c| acc * raw + c),
            Self::Table { points } => match points.len() {
                0 => raw,
                1 => points[0][1],
                n => {
                    let mut i = 0;
                    while i + 2 < n && raw > points[i + 1][0] {
                        i += 1;
                    }
                    let [x0, y0] = points[i];
                    let [x1, y1] = points[i + 1];
                    if x1 == x0 {
                        y0
                    } else {
                        y0 + (raw - x0) * (y1 - y0) / (x1 - x0)
                    }
                }
            },
        }
    }

    /// The raw that produces `eng`, when the shape allows inversion:
    /// linear polynomials and monotonic tables only — anything else
    /// returns `None` and callers fall back to sampling.
    pub fn invert(&self, eng: f64) -> Option<f64> {
        match self {
            Self::Poly { coeffs } => match coeffs.as_slice() {
                [c0, c1] => (*c1 != 0.0).then_some((eng - c0) / c1),
                _ => None,
            },
            Self::Table { points } => {
                let n = points.len();
                if n < 2 {
                    return None;
                }
                let up = points[n - 1][1] > points[0][1];
                if !points.windows(2).all(|w| {
                    if up {
                        w[1][1] >= w[0][1]
                    } else {
                        w[1][1] <= w[0][1]
                    }
                }) {
                    return None;
                }
                // Extrapolate from the end segment when `eng` is outside.
                let i = (0..n - 1)
                    .find(|&i| {
                        if up {
                            eng <= points[i + 1][1]
                        } else {
                            eng >= points[i + 1][1]
                        }
                    })
                    .unwrap_or(n - 2);
                let [x0, y0] = points[i];
                let [x1, y1] = points[i + 1];
                Some(if y1 == y0 {
                    x0
                } else {
                    x0 + (eng - y0) * (x1 - x0) / (y1 - y0)
                })
            }
        }
    }
}

/// Engineering-unit limit bands, each `[low, high]` inclusive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub warn: Option<[f64; 2]>,
    pub alarm: Option<[f64; 2]>,
}

/// Where a value sits against its dictionary limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LimitState {
    Nominal,
    WarnLow,
    WarnHigh,
    AlarmLow,
    AlarmHigh,
}

impl LimitState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nominal => "NOMINAL",
            Self::WarnLow => "WARN_LOW",
            Self::WarnHigh => "WARN_HIGH",
            Self::AlarmLow => "ALARM_LOW",
            Self::AlarmHigh => "ALARM_HIGH",
        }
    }
}

impl Limits {
    /// Classifies an engineering value. Alarm bands take precedence.
    pub fn check(&self, eng: f64) -> LimitState {
        if let Some([lo, hi]) = self.alarm {
            if eng < lo {
                return LimitState::AlarmLow;
            }
            if eng > hi {
                return LimitState::AlarmHigh;
            }
        }
        if let Some([lo, hi]) = self.warn {
            if eng < lo {
                return LimitState::WarnLow;
            }
            if eng > hi {
                return LimitState::WarnHigh;
            }
        }
        LimitState::Nominal
    }
}

/// One discrete state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumEntry {
    pub raw: i64,
    pub label: String,
}

/// [`Dictionary::member_bits`] over a bare type list — used where only
/// `[[type]]`s are at hand (e.g. `fmt --migrate`).
pub(crate) fn member_bits_in(types: &[NamedType], ty: DataType, tref: Option<&TypeRef>) -> u64 {
    match ty {
        DataType::Record => {
            let Some(t) = tref else { return 0 };
            type_span_in(types, &t.name).unwrap_or(0) * t.count as u64
        }
        _ => ty.bits() as u64,
    }
}

/// [`Dictionary::type_span`] over a bare type list.
pub(crate) fn type_span_in(types: &[NamedType], name: &str) -> Option<u64> {
    types.iter().find(|t| t.name == name).map(|t| {
        t.size_bits.unwrap_or_else(|| {
            t.fields
                .iter()
                .map(|f| f.offset_bits as u64 + member_bits_in(types, f.ty, f.type_ref.as_ref()))
                .max()
                .unwrap_or(0)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;

    #[test]
    fn version_parse() {
        assert_eq!(Version::parse("1.4.0"), Some(Version::new(1, 4, 0)));
        let v = Version::parse("2.0.1-rc.1+b5").unwrap();
        assert_eq!((v.major, v.minor, v.patch), (2, 0, 1));
        assert_eq!(alloc::format!("{v}"), "2.0.1-rc.1+b5");
        for bad in ["1.4", "1.4.0.1", "01.2.3", "a.b.c", ""] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn datatype_parse() {
        assert_eq!(DataType::parse("u1"), Some(DataType::Uint(1)));
        assert_eq!(DataType::parse("i64"), Some(DataType::Int(64)));
        assert_eq!(DataType::parse("f32"), Some(DataType::F32));
        assert_eq!(
            DataType::parse("u8[16]"),
            Some(DataType::Array(Scalar::Uint(8), 16))
        );
        assert_eq!(
            DataType::parse("f32[4]"),
            Some(DataType::Array(Scalar::F32, 4))
        );
        assert_eq!(DataType::parse("string[32]"), Some(DataType::Text(32)));
        assert_eq!(DataType::Text(32).bits(), 256);
        assert_eq!(
            DataType::parse("u8[1]"),
            Some(DataType::Array(Scalar::Uint(8), 1))
        );
        for bad in [
            "u0",
            "u65",
            "i1",
            "x8",
            "u",
            "u08",
            "",
            "u8[0]",
            "u8[]",
            "u8[4][2]",
            "string[0]",
            "string[]",
            "u8[04]",
            "[4]",
            "u8[4",
            "u8 4]",
            "string[4294967296]",
        ] {
            assert_eq!(DataType::parse(bad), None, "{bad}");
        }
        assert_eq!(DataType::parse("u16[65535]").unwrap().bits(), 16 * 65535);
    }

    #[test]
    fn calibration_apply() {
        let p = Calibration::Poly {
            coeffs: vec![1.0, 2.0, 3.0],
        };
        assert_eq!(p.apply(2.0), 1.0 + 4.0 + 12.0);
        let t = Calibration::Table {
            points: vec![[0.0, 0.0], [10.0, 100.0], [20.0, 150.0]],
        };
        assert_eq!(t.apply(5.0), 50.0);
        assert_eq!(t.apply(15.0), 125.0);
        assert_eq!(t.apply(30.0), 200.0);
        assert_eq!(t.apply(-10.0), -100.0);
    }

    #[test]
    fn limits_check() {
        let l = Limits {
            warn: Some([6.8, 8.4]),
            alarm: Some([6.4, 8.6]),
        };
        assert_eq!(l.check(7.4), LimitState::Nominal);
        assert_eq!(l.check(6.5), LimitState::WarnLow);
        assert_eq!(l.check(8.7), LimitState::AlarmHigh);
    }

    #[test]
    fn expr_parse_display_roundtrip() {
        // Parse → canonical Display → reparse is the identity.
        for s in [
            "a",
            "42",
            "0x10",
            "0b101",
            "-3",
            "a + b",
            "a + b * c",
            "(a + b) * c",
            "a - b - c",
            "a * (b - c) / 2",
            "rate * 2 + mode",
        ] {
            let e = Expr::parse(s).unwrap();
            assert_eq!(Expr::parse(&e.to_string()).unwrap(), e, "{s}");
        }
        // Canonical form: minimal spacing, parentheses only where
        // precedence or associativity needs them — a right child at the
        // same level regroups under left-associative parse, so it keeps
        // its parens.
        assert_eq!(Expr::parse("a+b").unwrap().to_string(), "a + b");
        assert_eq!(
            Expr::parse("(a + b) * (c - d)").unwrap().to_string(),
            "(a + b) * (c - d)"
        );
        assert_eq!(
            Expr::parse("a * (b * c)").unwrap().to_string(),
            "a * (b * c)"
        );
        assert_eq!(Expr::parse("(a * b) * c").unwrap().to_string(), "a * b * c");
        assert_eq!(
            Expr::parse("a - (b - c)").unwrap().to_string(),
            "a - (b - c)"
        );
        // Unary minus parses as `0 - x`.
        assert_eq!(Expr::parse("-a").unwrap().to_string(), "0 - a");
        assert_eq!(Expr::parse("a + -3").unwrap().to_string(), "a + (0 - 3)");
        // Dotted member names are legal — record leaves are `pos.x`.
        assert_eq!(
            Expr::parse("pos.x + hist[2].y").unwrap().to_string(),
            "pos.x + hist[2].y"
        );
        for bad in [
            "", "a +", "+ a", "a b", "a ++ b", "1.5", "a()", "(", ")", "(a", "a - -", "0x", "a..b",
            "9x",
        ] {
            assert_eq!(Expr::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn expr_eval_is_saturating_and_ordered() {
        let e = |s: &str| Expr::parse(s).unwrap();
        let mut m = |n: &str| -> Option<i64> {
            match n {
                "a" => Some(10),
                "b" => Some(4),
                "big" => Some(i64::MAX),
                "neg" => Some(i64::MIN + 1),
                _ => None,
            }
        };
        assert_eq!(e("a + b").eval(&mut m), Some(14));
        assert_eq!(e("a - b * 2").eval(&mut m), Some(2));
        // Saturating at i64 on every operator.
        assert_eq!(e("big + 1").eval(&mut m), Some(i64::MAX));
        assert_eq!(e("big * 2").eval(&mut m), Some(i64::MAX));
        assert_eq!(e("neg - 1").eval(&mut m), Some(i64::MIN));
        // Division truncates toward zero, both ways.
        assert_eq!(e("a / b").eval(&mut m), Some(2));
        assert_eq!(e("(0 - a) / b").eval(&mut m), Some(-2));
        // Zero divisor or absent operand → the member is absent.
        assert_eq!(e("a / 0").eval(&mut m), None);
        assert_eq!(e("a / (b - b)").eval(&mut m), None);
        assert_eq!(e("a + missing").eval(&mut m), None);
        assert_eq!(e("missing + a").eval(&mut m), None);
    }
}
