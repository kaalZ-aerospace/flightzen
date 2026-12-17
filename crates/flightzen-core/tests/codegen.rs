//! `flightzen gen`: code generated from the KZ-SIM-1 dictionary must decode the
//! packet fixtures exactly as the Rust decoder does. The C header is compiled
//! and run with the host `cc`, the Python module with `python3`; either test
//! is skipped (with a message) when its tool is missing. The XTCE output is
//! read back with the XTCE importer.

mod common;

use common::{camel, have, scratch};
use flightzen_core::bits::Raw;
use flightzen_core::codegen::{c, python, xtce as gen_xtce};
use flightzen_core::decode::{Decoder, Event};
use flightzen_core::{dict, hex, lint, xtce, DataType, Dictionary};
use std::fmt::Write as _;
use std::process::Command;

const DICT: &str = include_str!("../../../fixtures/kz-sim-1.flightzen");
const NOMINAL: &str = include_str!("../../../fixtures/packets/nominal.hex");

fn kz() -> Dictionary {
    dict::from_str(DICT).unwrap()
}

/// `(packet name, application data)` for every known packet in the fixture.
fn app_data(d: &Dictionary) -> Vec<(String, Vec<u8>)> {
    let bytes = hex::decode(NOMINAL).unwrap();
    flightzen_core::spp::PacketIter::new(&bytes)
        .filter_map(|(_, p)| p.ok())
        .filter_map(|p| {
            let mut dec = Decoder::new(d);
            let name = dec.decode_packet(&p, 0).definition?.name().to_string();
            let def = d.packets.iter().find(|q| q.name == name)?;
            let skip = def.secondary_header.len(d.mission.time_code.as_ref());
            Some((name, p.data.get(skip..)?.to_vec()))
        })
        .collect()
}

fn raw_text(r: Raw) -> String {
    match r {
        Raw::Uint(v) => v.to_string(),
        Raw::Int(v) => v.to_string(),
        Raw::Float(f) => format!("f{:016x}", f.to_bits()),
        Raw::Text(s) => s,
        Raw::Bytes(h) => h,
    }
}

fn eng_text(e: Option<f64>) -> String {
    e.map_or("-".into(), |f| format!("{:016x}", f.to_bits()))
}

/// What the Rust decoder says: one line per field, `PACKET field raw eng`.
fn rust_lines(d: &Dictionary) -> Vec<String> {
    let bytes = hex::decode(NOMINAL).unwrap();
    let mut dec = Decoder::new(d);
    let mut out = Vec::new();
    for e in dec.decode_packets(&bytes) {
        let Event::Packet(p) = e else { continue };
        let Some(def) = p.definition else { continue };
        for v in &p.values {
            out.push(format!(
                "{} {} {} {}",
                def.name(),
                v.name,
                raw_text(v.raw.clone()),
                eng_text(v.eng)
            ));
        }
    }
    out
}

fn lower(s: &str) -> String {
    s.to_ascii_lowercase()
}

#[test]
fn c_header_decodes_like_the_rust_decoder() {
    if !have("cc", "--version") {
        eprintln!("skipped: no `cc` on PATH");
        return;
    }
    let d = kz();
    let dir = scratch("c");
    let header = c::generate(&d);
    // GCC's -Wtype-limits rejects `len < 0u`; clang does not see it through
    // the macro, so check zero-length definitions directly.
    for line in header.lines() {
        if let Some(m) = line
            .strip_prefix("#define ")
            .and_then(|l| l.strip_suffix(" 0u"))
        {
            if m.ends_with("_DATA_BYTES") {
                assert!(!header.contains(&format!("len < {m})")), "{m}");
            }
        }
    }
    std::fs::write(dir.join("kz_sim_1.h"), &header).unwrap();

    let mut m = String::from(
        "#include <stdio.h>\n#include <string.h>\n#include <inttypes.h>\n#include \"kz_sim_1.h\"\n\n\
         static void eng(double f) { uint64_t u; memcpy(&u, &f, 8); printf(\" %016\" PRIx64 \"\\n\", u); }\n\
         static void noeng(void) { printf(\" -\\n\"); }\n\
         static void fbits(double f) { uint64_t u; memcpy(&u, &f, 8); printf(\" f%016\" PRIx64, u); }\n\n\
         int main(void) {\n",
    );
    for (n, (name, data)) in app_data(&d).iter().enumerate() {
        let def = d.packets.iter().find(|p| &p.name == name).unwrap();
        let ty = format!("kz_sim_1_{}", lower(name));
        let bytes: Vec<String> = data.iter().map(|b| format!("0x{b:02x}")).collect();
        let _ = writeln!(
            m,
            "  {{ static const uint8_t d[] = {{{}}}; {ty}_t v, w; uint8_t buf[sizeof d];\n    \
             if ({ty}_decode(d, sizeof d, &v) != 0) return 10 + {n};\n    \
             if ({ty}_encode(&v, buf, sizeof buf) < 0) return 200;\n    \
             if ({ty}_decode(buf, sizeof buf, &w) != 0) return 201;",
            bytes.join(",")
        );
        for f in &def.fields {
            let _ = write!(m, "    printf(\"{name} {}\");", f.name);
            let raw = match f.ty {
                DataType::F32 | DataType::F64 => format!("fbits((double)v.{});", f.name),
                DataType::Int(_) => format!("printf(\" %\" PRId64, (int64_t)v.{});", f.name),
                _ => format!("printf(\" %\" PRIu64, (uint64_t)v.{});", f.name),
            };
            // `_eng` exists for calibrated members and unit-declared
            // uncalibrated ones; a declared unit makes the return a
            // `{p}_<unit>` struct — `.v` unwraps the engineering value.
            let e = if f.calibration.is_some() || (f.unit.is_some() && f.enumeration.is_empty()) {
                let dot = if f.unit.is_some() { ".v" } else { "" };
                format!("eng({ty}_{}_eng(&v){dot});", f.name)
            } else if !f.enumeration.is_empty() {
                "noeng();".into()
            } else {
                format!("eng((double)v.{});", f.name)
            };
            let _ = writeln!(
                m,
                " {raw} {e}\n    if (memcmp(&v.{0}, &w.{0}, sizeof v.{0}) != 0) return 202;",
                f.name
            );
        }
        m.push_str("  }\n");
    }
    m.push_str("  return 0;\n}\n");
    std::fs::write(dir.join("main.c"), &m).unwrap();

    let exe = dir.join("main");
    let cc = Command::new("cc")
        .args([
            "-std=c99",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-pedantic",
            "-ffp-contract=off",
            "-o",
        ])
        .arg(&exe)
        .arg(dir.join("main.c"))
        .output()
        .unwrap();
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let run = Command::new(&exe).output().unwrap();
    assert!(run.status.success(), "exit {:?}", run.status.code());
    let got: Vec<String> = String::from_utf8(run.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let want = rust_lines(&d);
    assert!(want.len() > 100, "{}", want.len());
    assert_eq!(got.len(), want.len());
    for (g, w) in got.iter().zip(&want) {
        assert_eq!(g, w);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn python_module_decodes_like_the_rust_decoder() {
    if !have("python3", "--version") {
        eprintln!("skipped: no `python3` on PATH");
        return;
    }
    let d = kz();
    let dir = scratch("py");
    std::fs::write(dir.join("kz_sim_1.py"), python::generate(&d)).unwrap();

    let mut s = String::from(
        "import struct, sys\nsys.path.insert(0, sys.argv[1])\nimport kz_sim_1 as m\n\n\
         def raw(v):\n    return 'f%016x' % struct.unpack('>Q', struct.pack('>d', v))[0] if isinstance(v, float) else str(v)\n\n\
         def eng(v):\n    return '-' if v is None else '%016x' % struct.unpack('>Q', struct.pack('>d', v))[0]\n\n\
         by_name = {c.NAME: c for c in m.PACKETS}\n",
    );
    for (name, data) in app_data(&d) {
        let def = d.packets.iter().find(|p| p.name == name).unwrap();
        let _ = writeln!(
            s,
            "p = m.{cls}.decode(bytes.fromhex('{hex}'))\n\
             assert by_name[{name:?}] is m.{cls}\n\
             assert m.{cls}.decode(p.encode()) == p\n\
             e = p.eng()",
            cls = camel(&name),
            hex = data.iter().map(|b| format!("{b:02x}")).collect::<String>(),
        );
        for f in &def.fields {
            let _ = writeln!(
                s,
                "print({name:?}, {0:?}, raw(p.{0}), eng(e[{0:?}]))",
                f.name
            );
        }
    }
    let script = dir.join("check.py");
    std::fs::write(&script, s).unwrap();
    let run = Command::new("python3")
        .arg("-I")
        .arg(&script)
        .arg(&dir)
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let got: Vec<String> = String::from_utf8(run.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let want = rust_lines(&d);
    assert_eq!(got.len(), want.len());
    for (g, w) in got.iter().zip(&want) {
        assert_eq!(g, w);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn xtce_reads_back_to_the_same_dictionary() {
    let d = kz();
    let text = gen_xtce::generate(&d);
    let opts = xtce::XtceOptions {
        time_code: d.mission.time_code.clone(),
        ..xtce::XtceOptions::default()
    };
    let back = xtce::import(&text, opts).unwrap();
    let b = &back.dictionary;
    assert_eq!(b.mission.name, d.mission.name);
    assert_eq!(b.mission.version, d.mission.version);
    let diags = lint::lint(b);
    assert_eq!(lint::error_count(&diags), 0, "{diags:?}");
    assert!(
        !back.notes.iter().any(|n| n.contains("dropped")),
        "{:?}",
        back.notes
    );
    let cal = |d: &Dictionary, c: &Option<_>| c.as_ref().and_then(|c| d.resolve(c)).cloned();
    let labels = |e: &[flightzen_core::EnumEntry]| {
        e.iter()
            .map(|x| (x.raw, x.label.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(b.packets.len(), d.packets.len());
    for p in &d.packets {
        let q = b.packets.iter().find(|q| q.name == p.name).unwrap();
        assert_eq!(
            (q.apid, q.secondary_header, q.service, q.subservice, &q.id),
            (p.apid, p.secondary_header, p.service, p.subservice, &p.id),
            "{}",
            p.name
        );
        assert_eq!(q.fields.len(), p.fields.len(), "{}", p.name);
        for (f, g) in p.fields.iter().zip(&q.fields) {
            let at = format!("{}.{}", p.name, f.name);
            assert_eq!(g.name, f.name, "{at}");
            // Endianness is compared resolved: XTCE byteOrder is explicit, so
            // a `big` field on a `big` mission comes back as `Some(Big)`.
            let gend = g.endianness.unwrap_or(b.mission.endianness);
            let fend = f.endianness.unwrap_or(d.mission.endianness);
            assert_eq!(
                (g.offset_bits, g.ty, gend, &g.unit, g.limits),
                (f.offset_bits, f.ty, fend, &f.unit, f.limits),
                "{at}"
            );
            assert_eq!(cal(b, &g.calibration), cal(&d, &f.calibration), "{at}");
            assert_eq!(labels(&g.enumeration), labels(&f.enumeration), "{at}");
        }
    }
    assert_eq!(b.commands.len(), d.commands.len());
    for c in &d.commands {
        let q = b.commands.iter().find(|q| q.name == c.name).unwrap();
        assert_eq!(
            (q.apid, q.secondary_header, q.service, q.subservice),
            (c.apid, c.secondary_header, c.service, c.subservice),
            "{}",
            c.name
        );
        assert_eq!(q.args.len(), c.args.len(), "{}", c.name);
        for (a, g) in c.args.iter().zip(&q.args) {
            let at = format!("{}.{}", c.name, a.name);
            assert_eq!(
                (&g.name, g.offset_bits, g.ty, g.range, g.default),
                (&a.name, a.offset_bits, a.ty, a.range, a.default),
                "{at}"
            );
        }
    }
    // And the imported dictionary decodes the fixtures identically.
    assert_eq!(rust_lines(b), rust_lines(&d));
}

#[test]
fn xtce13_emits_native_dynamic_sizes() {
    let d = dict::from_str(
        "[mission]\nname = \"x\"\nversion = \"1.0.0\"\n\n\
         [[packet]]\nname = \"P\"\napid = 1\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"n\"\n\u{20} offset_bits = 0\n\u{20} type = \"u8\"\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"blob\"\n\u{20} offset_bits = 8\n\u{20} type = \"u8[16]\"\n\u{20} length = \"n\"\n\n\
         [[packet]]\nname = \"Q\"\napid = 2\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"k\"\n\u{20} offset_bits = 0\n\u{20} type = \"u8\"\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"m\"\n\u{20} offset_bits = 8\n\u{20} type = \"u8\"\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"mid\"\n\u{20} offset_bits = 16\n\u{20} type = \"u8[4]\"\n\u{20} length = \"m\"\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"term\"\n\u{20} offset_bits = 48\n\u{20} type = \"string[8]\"\n\u{20} terminator = 0\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"raw\"\n\u{20} offset_bits = 112\n\u{20} type = \"bytes[8]\"\n\u{20} terminator = 88\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"tail\"\n\u{20} offset_bits = 176\n\u{20} type = \"string[24]\"\n\u{20} length = \"k\"\n\n\
         [[command]]\nname = \"C\"\napid = 3\n\n\
         \u{20} [[command.arg]]\n\u{20} name = \"cnt\"\n\u{20} offset_bits = 0\n\u{20} type = \"u8\"\n\n\
         \u{20} [[command.arg]]\n\u{20} name = \"blk\"\n\u{20} offset_bits = 8\n\u{20} type = \"u8[8]\"\n\u{20} length = \"cnt\"\n",
    )
    .unwrap();
    let x = gen_xtce::generate_v13(&d);
    assert!(x.contains("xmlns:xtce=\"http://www.omg.org/spec/XTCE/20250214\""));
    // Member-sourced tail members state their bound natively: an array's
    // EndingIndex is count - 1, a string's buffer is 8 * count bits.
    assert!(x.contains("<xtce:ParameterInstanceRef parameterRef=\"n\" useCalibratedValue=\"false\"/><xtce:LinearAdjustment intercept=\"-1\"/>"), "{x}");
    assert!(x.contains("<xtce:Variable maxSizeInBits=\"192\"><xtce:DynamicValue><xtce:ParameterInstanceRef parameterRef=\"k\" useCalibratedValue=\"false\"/><xtce:LinearAdjustment slope=\"8\"/></xtce:DynamicValue></xtce:Variable>"), "{x}");
    // A `terminator` member emits the octet natively: element form in 1.3
    // for both strings and binary blocks.
    assert!(x.contains("name=\"term_T\"><xtce:StringDataEncoding encoding=\"UTF-8\"><xtce:SizeInBits><xtce:Fixed><xtce:FixedValue>64</xtce:FixedValue></xtce:Fixed><xtce:TerminationChar>00</xtce:TerminationChar></xtce:SizeInBits></xtce:StringDataEncoding>"), "{x}");
    assert!(x.contains("name=\"raw_T\"><xtce:BinaryDataEncoding><xtce:SizeInBits><xtce:Fixed><xtce:FixedValue>64</xtce:FixedValue></xtce:Fixed><xtce:TerminationChar>58</xtce:TerminationChar></xtce:SizeInBits></xtce:BinaryDataEncoding>"), "{x}");
    assert!(
        x.contains("<xtce:ArgumentInstanceRef argumentRef=\"cnt\" useCalibratedValue=\"false\"/>"),
        "{x}"
    );
    // An interior member-sourced member keeps its fixed cap — XTCE's dynamic
    // bound would misplace the following entry — and the cap rides as
    // `FlightZen:cap` only where the native form can't carry it.
    assert!(x.contains("name=\"mid_T\" numberOfDimensions=\"1\" arrayTypeRef=\"mid_E\"><xtce:DimensionList><xtce:Dimension><xtce:StartingIndex><xtce:FixedValue>0</xtce:FixedValue></xtce:StartingIndex><xtce:EndingIndex><xtce:FixedValue>3</xtce:FixedValue></xtce:EndingIndex>"), "{x}");
    assert!(x.contains("<xtce:AncillaryData name=\"FlightZen:cap\">16</xtce:AncillaryData>"));
    assert!(!x.contains("FlightZen:cap\">4"));

    // 1.2 output stays byte-stable: attribute form, fixed caps, no dynamics.
    let x12 = gen_xtce::generate(&d);
    assert!(x12.contains("xmlns:xtce=\"http://www.omg.org/spec/XTCE/20180204\""));
    assert!(x12.contains("terminationChar=\"00\""));
    // 1.2 BinaryDataEncoding has no terminator attribute — ancillary.
    assert!(
        x12.contains("<xtce:AncillaryData name=\"FlightZen:terminator\">58</xtce:AncillaryData>"),
        "{x12}"
    );
    assert!(!x12.contains("<xtce:DynamicValue>"));
    assert!(!x12.contains("<xtce:Variable "));

    // Both versions reimport to the same dictionary, `length` included.
    let member = |n: &str| Some(flightzen_core::LenSource::Member(n.to_string()));
    for text in [&x, &x12] {
        let back = xtce::import(text, xtce::XtceOptions::default()).unwrap();
        let b = &back.dictionary;
        assert_eq!(lint::error_count(&lint::lint(b)), 0, "{:?}", back.notes);
        let blob = &b.packets[0].fields[1];
        assert_eq!(
            (blob.ty, blob.length.as_ref()),
            (
                DataType::Array(flightzen_core::Scalar::Uint(8), 16),
                member("n").as_ref()
            ),
        );
        let mid = &b.packets[1].fields[2];
        assert_eq!(
            (mid.ty, mid.length.as_ref()),
            (
                DataType::Array(flightzen_core::Scalar::Uint(8), 4),
                member("m").as_ref()
            ),
        );
        let tail = &b.packets[1].fields[5];
        assert_eq!(
            (tail.ty, tail.length.as_ref()),
            (DataType::Text(24), member("k").as_ref()),
        );
        let term = &b.packets[1].fields[3];
        assert_eq!((term.ty, term.terminator), (DataType::Text(8), Some(0)));
        let raw = &b.packets[1].fields[4];
        assert_eq!((raw.ty, raw.terminator), (DataType::Bytes(8), Some(0x58)));
        let blk = &b.commands[0].args[1];
        assert_eq!(
            (blk.ty, blk.length.as_ref()),
            (
                DataType::Array(flightzen_core::Scalar::Uint(8), 8),
                member("cnt").as_ref()
            ),
        );
    }
}

#[test]
fn xtce_include_conditions() {
    let d = dict::from_str(
        "[mission]\nname = \"x\"\nversion = \"1.0.0\"\n\n\
         [[packet]]\nname = \"P\"\napid = 1\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"mode\"\n\u{20} offset_bits = 0\n\u{20} type = \"u2\"\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"sci\"\n\u{20} offset_bits = 8\n\u{20} type = \"u16\"\n\u{20} if = \"mode == 2\"\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"n\"\n\u{20} offset_bits = 24\n\u{20} type = \"u8\"\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"tail\"\n\u{20} offset_bits = 32\n\u{20} type = \"u8[8]\"\n\u{20} length = \"n\"\n\u{20} if = \"mode != 0\"\n\n\
         [[command]]\nname = \"C\"\napid = 2\n\n\
         \u{20} [[command.arg]]\n\u{20} name = \"bank\"\n\u{20} offset_bits = 0\n\u{20} type = \"u4\"\n\n\
         \u{20} [[command.arg]]\n\u{20} name = \"data\"\n\u{20} offset_bits = 8\n\u{20} type = \"u8[8]\"\n\u{20} if = \"bank >= 1\"\n",
    )
    .unwrap();
    for x in [gen_xtce::generate(&d), gen_xtce::generate_v13(&d)] {
        // Interior members keep their span: `FlightZen:if` ancillary only,
        // no IncludeCondition (it would declare the span absent).
        assert!(
            x.contains("<xtce:AncillaryData name=\"FlightZen:if\">mode == 2</xtce:AncillaryData>"),
            "{x}"
        );
        assert!(
            x.contains("<xtce:AncillaryData name=\"FlightZen:if\">mode != 0</xtce:AncillaryData>"),
            "{x}"
        );
        assert!(
            !x.contains("parameterRef=\"sci\"><xtce:IncludeCondition>"),
            "{x}"
        );
        // The wire-last member is XTCE's IncludeCondition: absent, its span
        // is not in the container.
        assert!(x.contains("<xtce:ArrayParameterRefEntry parameterRef=\"tail\"><xtce:IncludeCondition><xtce:MatchCriteria><xtce:Comparison parameterRef=\"mode\" comparisonOperator=\"!=\" value=\"0\" useCalibratedValue=\"false\"/></xtce:MatchCriteria></xtce:IncludeCondition></xtce:ArrayParameterRefEntry>"), "{x}");
        // Command-side conditions compare an ArgumentInstanceRef child.
        assert!(x.contains("<xtce:Comparison comparisonOperator=\"&gt;=\" value=\"1\"><xtce:ArgumentInstanceRef argumentRef=\"bank\" useCalibratedValue=\"false\"/></xtce:Comparison>"), "{x}");
        // Round-trip: `if` restored on all three members.
        let back = xtce::import(&x, xtce::XtceOptions::default()).unwrap();
        let b = &back.dictionary;
        assert_eq!(lint::error_count(&lint::lint(b)), 0, "{:?}", back.notes);
        let f = |n: &str| b.packets[0].fields.iter().find(|f| f.name == n).unwrap();
        assert_eq!(f("sci").if_.as_ref().unwrap().to_string(), "mode == 2");
        assert_eq!(f("tail").if_.as_ref().unwrap().to_string(), "mode != 0");
        assert_eq!(
            b.commands[0].args[1].if_.as_ref().unwrap().to_string(),
            "bank >= 1"
        );
    }
}

#[test]
fn xtce_derived_members() {
    let d = dict::from_str(
        "[mission]\nname = \"x\"\nversion = \"1.0.0\"\n\n\
         [[packet]]\nname = \"P\"\napid = 1\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"mode\"\n\u{20} offset_bits = 0\n\u{20} type = \"u8\"\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"rate\"\n\u{20} offset_bits = 8\n\u{20} type = \"u16\"\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"volume\"\n\u{20} type = \"u32\"\n\u{20} expr = \"rate * 2 + mode\"\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"gain\"\n\u{20} offset_bits = 24\n\u{20} type = \"u8\"\n\u{20} if = \"volume > 100\"\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"adj\"\n\u{20} type = \"i16\"\n\u{20} expr = \"rate - mode\"\n\u{20} if = \"mode != 0\"\n\n\
         \u{20} [[packet.field]]\n\u{20} name = \"checksum\"\n\u{20} offset_bits = 32\n\u{20} type = \"u16\"\n",
    )
    .unwrap();
    for x in [gen_xtce::generate(&d), gen_xtce::generate_v13(&d)] {
        // A derived member is a Parameter carrying `FlightZen:expr`; it
        // never appears as a container entry (it has no wire span).
        assert!(
            x.contains("<xtce:Parameter name=\"volume\" parameterTypeRef=\"volume_T\"><xtce:AncillaryDataSet><xtce:AncillaryData name=\"FlightZen:expr\">rate * 2 + mode</xtce:AncillaryData></xtce:AncillaryDataSet></xtce:Parameter>"),
            "{x}"
        );
        assert!(
            x.contains("<xtce:AncillaryData name=\"FlightZen:if\">mode != 0</xtce:AncillaryData><xtce:AncillaryData name=\"FlightZen:expr\">rate - mode</xtce:AncillaryData>"),
            "{x}"
        );
        assert!(!x.contains("parameterRef=\"volume\""), "{x}");
        assert!(!x.contains("parameterRef=\"adj\""), "{x}");
        // The container's `FlightZen:derived` lines restore declaration
        // positions (`index⇥name`, newline-separated).
        assert!(
            x.contains("<xtce:AncillaryData name=\"FlightZen:derived\">2\tvolume&#10;4\tadj</xtce:AncillaryData>"),
            "{x}"
        );
        // Round-trip: expr (and `if`) restored at the same positions.
        let back = xtce::import(&x, xtce::XtceOptions::default()).unwrap();
        let b = &back.dictionary;
        assert_eq!(lint::error_count(&lint::lint(b)), 0, "{:?}", back.notes);
        let f = |n: &str| b.packets[0].fields.iter().find(|f| f.name == n).unwrap();
        assert_eq!(
            f("volume").expr.as_ref().unwrap().to_string(),
            "rate * 2 + mode"
        );
        let adj = f("adj");
        assert_eq!(adj.expr.as_ref().unwrap().to_string(), "rate - mode");
        assert_eq!(adj.if_.as_ref().unwrap().to_string(), "mode != 0");
        assert_eq!(
            b.packets[0]
                .fields
                .iter()
                .map(|f| f.name.as_str())
                .collect::<Vec<_>>(),
            ["mode", "rate", "volume", "gain", "adj", "checksum"]
        );
    }
}

#[test]
fn generators_handle_odd_names_and_empty_dictionaries() {
    let empty = dict::from_str("[mission]\nname = \"x\"\nversion = \"0.1.0\"\n").unwrap();
    for out in [
        c::generate(&empty),
        python::generate(&empty),
        gen_xtce::generate(&empty),
    ] {
        assert!(!out.is_empty());
    }
    let odd = dict::from_str(
        "[mission]\nname = \"2nd--mission/α\"\nversion = \"0.1.0\"\n\n\
         [[packet]]\nname = \"class\"\napid = 1\n\n  \
         [[packet.field]]\n  name = \"for\"\n  offset_bits = 0\n  type = \"u8\"\n\n  \
         [[packet.field]]\n  name = \"a-b(0)\"\n  offset_bits = 8\n  type = \"i16\"\n  \
         description = \"*/ --> \\\"\\\"\\\" end\"\n",
    )
    .unwrap();
    assert_eq!(lint::error_count(&lint::lint(&odd)), 0);
    let h = c::generate(&odd);
    assert!(!h.contains("*/ -->"), "comment not escaped");
    assert!(h.contains("m2nd_mission_"), "prefix");
    if have("cc", "--version") {
        let dir = scratch("odd");
        std::fs::write(dir.join("odd.h"), &h).unwrap();
        std::fs::write(
            dir.join("odd.c"),
            "#include \"odd.h\"\nint main(void) { return 0; }\n",
        )
        .unwrap();
        let ok = Command::new("cc")
            .args([
                "-std=c99",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-pedantic",
                "-fsyntax-only",
            ])
            .arg(dir.join("odd.c"))
            .output()
            .unwrap();
        assert!(
            ok.status.success(),
            "{}",
            String::from_utf8_lossy(&ok.stderr)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    let py = python::generate(&odd);
    if have("python3", "--version") {
        let dir = scratch("oddpy");
        std::fs::write(dir.join("odd.py"), &py).unwrap();
        let ok = Command::new("python3")
            .args([
                "-I",
                "-c",
                "import ast, sys; ast.parse(open(sys.argv[1]).read())",
            ])
            .arg(dir.join("odd.py"))
            .output()
            .unwrap();
        assert!(
            ok.status.success(),
            "{}",
            String::from_utf8_lossy(&ok.stderr)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    let x = gen_xtce::generate(&odd);
    for c in x.split("<!--").skip(1) {
        let body = c.split("-->").next().unwrap();
        assert!(!body.contains("--"), "XML comment not escaped: {body}");
    }
    xtce::import(&x, xtce::XtceOptions::default()).unwrap();
}

/// `unit` becomes a distinct type on the engineering surface of generated
/// code — a C struct per unit, a `float` subclass per unit in Python —
/// keyed on the literal unit string so `mV` and `V` can't be mixed up.
#[test]
fn units_are_types_in_generated_code() {
    let d = dict::from_str(
        "[mission]\nname = \"sat\"\nversion = \"1.0.0\"\n\n\
         [[packet]]\nname = \"house\"\napid = 5\n\n\
         [[packet.field]]\nname = \"volts\"\noffset_bits = 0\ntype = \"u16\"\n\
         calibration = { kind = \"poly\", coeffs = [0.0, 0.001] }\nunit = \"mV\"\n\n\
         [[packet.field]]\nname = \"rate\"\noffset_bits = 16\ntype = \"u16\"\nunit = \"Hz\"\n\n\
         [[packet.field]]\nname = \"mode\"\noffset_bits = 32\ntype = \"u8\"\nunit = \"Hz\"\n\
         enum = { 0 = \"SAFE\", 1 = \"NOMINAL\" }\n\n\
         [[packet.field]]\nname = \"grid\"\noffset_bits = 40\ntype = \"u8[4]\"\nunit = \"degC\"\n\n\
         [[packet.field]]\nname = \"reader\"\noffset_bits = 72\ntype = \"u8\"\nunit = \"get\"\n\n\
         [[command]]\nname = \"set_rate\"\napid = 6\nsecondary_header = \"none\"\n\n\
         [[command.arg]]\nname = \"rate\"\noffset_bits = 0\ntype = \"u16\"\nunit = \"Hz\"\n",
    )
    .unwrap();
    assert_eq!(lint::error_count(&lint::lint(&d)), 0);

    let h = c::generate(&d);
    for (ty, def) in [
        ("sat_mV", "SAT_MV_UNIT \"mV\""),
        ("sat_Hz", "SAT_HZ_UNIT \"Hz\""),
        ("sat_degC", "SAT_DEGC_UNIT \"degC\""),
    ] {
        assert!(
            h.contains(&format!("typedef struct {{ double v; }} {ty};")),
            "{ty}"
        );
        assert!(h.contains(&format!("#define {def}")), "{def}");
    }
    // `unit = "get"` collides with the `sat_get` bit-helper: the unit type
    // is suffixed rather than shadowing it.
    assert!(h.contains("typedef struct { double v; } sat_get_2;"));
    assert!(h.contains("sat_get_2 sat_house_reader_eng(const sat_house_t *v)"));
    assert!(h.contains("static inline uint64_t sat_get("));
    // Calibrated and uncalibrated members both get typed `_eng` accessors;
    // the enum member (uncalibrated — its value is a label) gets none,
    // even though it shares `Hz` with `rate`.
    assert!(h.contains("sat_mV sat_house_volts_eng(const sat_house_t *v)"));
    assert!(h.contains("sat_Hz sat_house_rate_eng(const sat_house_t *v)"));
    assert!(h.contains("sat_degC sat_house_grid_eng(const sat_house_t *v, size_t i)"));
    assert!(
        !h.contains("mode_eng"),
        "uncalibrated enum member has no eng"
    );
    assert!(h.contains("sat_Hz sat_set_rate_rate_eng(const sat_set_rate_t *v)"));

    let py = python::generate(&d);
    for cls in ["class mV(float):", "class Hz(float):", "class degC(float):"] {
        assert!(py.contains(cls), "{cls}");
    }
    assert!(
        py.contains("\"volts\": mV((lambda raw: _poly((0.0, 0.001,), raw))(float(self.volts)))")
    );
    assert!(py.contains("\"rate\": Hz(float(self.rate))"));
    assert!(py.contains("\"mode\": None"));
    assert!(py.contains("\"grid\": [degC(float(_x)) for _x in self.grid]"));
    if have("python3", "--version") {
        // The classes are distinct float subtypes; json prints the value.
        let dir = scratch("units-py");
        std::fs::write(dir.join("u.py"), &py).unwrap();
        let out = Command::new("python3")
            .args([
                "-I",
                "-c",
                "import sys, json; sys.path.insert(0, sys.argv[1]); import u\n\
                 p = u.House.decode(bytes(10))\n\
                 e = p.eng()\n\
                 assert type(e['rate']) is u.Hz and e['rate'].UNIT == 'Hz'\n\
                 assert isinstance(e['rate'], float) and e['rate'] == 0.0\n\
                 assert not isinstance(e['rate'], u.mV)\n\
                 assert type(e['grid'][0]) is u.degC\n\
                 assert e['mode'] is None\n\
                 assert json.dumps(e['rate']) == '0.0'\n\
                 print('ok')",
                dir.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Adversarial unit names: keywords, imports and module constants get
    // `_2` suffixes rather than breaking the module — the whole file must
    // still parse.
    let nasty = dict::from_str(
        "[mission]\nname = \"sat\"\nversion = \"1.0.0\"\n\n\
         [[packet]]\nname = \"p\"\napid = 1\n\n\
         [[packet.field]]\nname = \"a\"\noffset_bits = 0\ntype = \"u16\"\nunit = \"PACKETS\"\n\n\
         [[packet.field]]\nname = \"b\"\noffset_bits = 16\ntype = \"u16\"\nunit = \"struct\"\n\n\
         [[packet.field]]\nname = \"c\"\noffset_bits = 32\ntype = \"u16\"\nunit = \"class\"\n\n\
         [[packet]]\nname = \"Hz\"\napid = 2\n\n\
         [[packet.field]]\nname = \"d\"\noffset_bits = 0\ntype = \"u8\"\nunit = \"Hz\"\n",
    )
    .unwrap();
    let py = python::generate(&nasty);
    for cls in [
        "class PACKETS_2(float):",
        "class struct_2(float):",
        "class class_2(float):",
        "class Hz_2(float):",
    ] {
        assert!(py.contains(cls), "{cls}");
    }
    assert!(py.contains("\nclass Hz:"), "packet keeps its class name");
    // The same names are legal C once mission-prefixed — no suffix needed.
    let h = c::generate(&nasty);
    assert!(h.contains("typedef struct { double v; } sat_PACKETS;"));
    assert!(h.contains("typedef struct { double v; } sat_Hz;"));
    if have("cc", "--version") {
        let dir = scratch("units-nasty-c");
        std::fs::write(dir.join("n.h"), &h).unwrap();
        std::fs::write(
            dir.join("n.c"),
            "#include \"n.h\"\nint main(void) { return 0; }\n",
        )
        .unwrap();
        let ok = Command::new("cc")
            .args([
                "-std=c99",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-pedantic",
                "-fsyntax-only",
                dir.join("n.c").to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            ok.status.success(),
            "{}",
            String::from_utf8_lossy(&ok.stderr)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    if have("python3", "--version") {
        let dir = scratch("units-nasty");
        std::fs::write(dir.join("n.py"), &py).unwrap();
        let ok = Command::new("python3")
            .args([
                "-I",
                "-c",
                "import ast, sys; ast.parse(open(sys.argv[1]).read())",
                dir.join("n.py").to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            ok.status.success(),
            "{}",
            String::from_utf8_lossy(&ok.stderr)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A conditional `[[type]]` member's leaves must not crash `eng()` when
/// the gate is closed — the generated module emits `None` for them, and
/// real values when it opens.
#[test]
fn python_eng_survives_absent_conditional_record() {
    let d = dict::from_str(
        "[mission]\nname = \"sat\"\nversion = \"1.0.0\"\n\n\
         [[type]]\nname = \"Vec3\"\n\n\
         [[type.field]]\nname = \"x\"\noffset_bits = 0\ntype = \"i16\"\n\n\
         [[type.field]]\nname = \"y\"\noffset_bits = 16\ntype = \"i16\"\n\n\
         [[type.field]]\nname = \"z\"\noffset_bits = 32\ntype = \"i16\"\n\n\
         [[type]]\nname = \"State\"\n\n\
         [[type.field]]\nname = \"mode\"\noffset_bits = 0\ntype = \"u8\"\n\n\
         [[type.field]]\nname = \"pos\"\noffset_bits = 8\ntype = \"Vec3\"\nif = \"mode == 1\"\n\n\
         [[packet]]\nname = \"nav\"\napid = 0x60\nsecondary_header = \"none\"\n\n\
         [[packet.field]]\nname = \"state\"\noffset_bits = 0\ntype = \"State\"\n",
    )
    .unwrap();
    assert_eq!(lint::error_count(&lint::lint(&d)), 0);
    let py = python::generate(&d);
    if !have("python3", "--version") {
        eprintln!("skipped: no `python3` on PATH");
        return;
    }
    let dir = scratch("cond-rec-py");
    std::fs::write(dir.join("m.py"), &py).unwrap();
    // mode=0 -> pos absent (the record's span is fixed — the gate only
    // controls decoding); mode=1 -> pos present. Both packets carry the
    // full 7-octet record span.
    let script = "import sys\nsys.path.insert(0, sys.argv[1])\nimport m\n\
        p = m.Nav.decode(bytes(7))\n\
        e = p.eng()\n\
        assert e['state.pos.x'] is None and e['state.pos.y'] is None and e['state.pos.z'] is None, e\n\
        p = m.Nav.decode(bytes([1, 1, 2, 3, 4, 5, 6]))\n\
        e = p.eng()\n\
        assert e['state.pos.x'] == 258.0 and e['state.pos.z'] == 1286.0, e\n\
        print('ok')";
    let out = Command::new("python3")
        .args(["-I", "-c", script, dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
}
