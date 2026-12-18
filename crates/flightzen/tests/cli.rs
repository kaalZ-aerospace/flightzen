//! End-to-end tests of the `flightzen` binary against the fixtures.

use std::path::PathBuf;
use std::process::{Command, Output};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fz(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flightzen"))
        .args(args)
        .current_dir(root())
        .output()
        .expect("run flightzen")
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

const DICT: &str = "fixtures/kz-sim-1.flightzen";

#[test]
fn lint_reference_mission_is_clean() {
    let o = fz(&["lint", DICT]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    let s = stdout(&o);
    assert!(
        s.starts_with(
            "ok: KZ-SIM-1 v1.0.0: 8 packets, 201 parameters, 30 commands; 0 error(s), 0 warning(s)"
        ),
        "{s}"
    );
}

#[test]
fn lint_reports_errors_with_exit_1() {
    let dir = std::env::temp_dir().join(format!("fz-lint-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("bad.flightzen");
    std::fs::write(
        &bad,
        r#"[mission]
name = "BAD"
version = "0.1.0"

[[packet]]
name = "A"
apid = 0x10
  [[packet.field]]
  name = "x"
  offset_bits = 0
  type = "u16"
  [[packet.field]]
  name = "y"
  offset_bits = 8
  type = "u8"
  calibration = { kind = "poly", coeffs = [0.0, 2.0] }
"#,
    )
    .unwrap();
    let o = fz(&["lint", bad.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1));
    let s = stdout(&o);
    assert!(s.contains("error[FZ003]"), "{s}");
    assert!(s.contains("warning[FZ006]"), "{s}");
    let o = fz(&["lint", bad.to_str().unwrap(), "--format", "json"]);
    assert!(stdout(&o).lines().all(|l| l.starts_with("{\"code\":\"FZ")));
}

#[test]
fn lint_bad_toml_is_exit_2() {
    let dir = std::env::temp_dir().join(format!("fz-toml-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("x.flightzen");
    std::fs::write(&bad, "[mission\n").unwrap();
    let o = fz(&["lint", bad.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("line 1"));
}

#[test]
fn lint_composes_imported_dictionaries() {
    let dir = std::env::temp_dir().join(format!("fz-import-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("shared")).unwrap();
    std::fs::write(
        dir.join("shared").join("bus.flightzen"),
        r#"[mission]
name = "BUS"
version = "1.0.0"
endianness = "little"

[[calibration]]
name = "mv"
kind = "poly"
coeffs = [0.0, 0.001]

[[packet]]
name = "BUS_HK"
apid = 0x050
secondary_header = "none"
  [[packet.field]]
  name = "counter"
  offset_bits = 0
  type = "u16"
  unit = "1"
"#,
    )
    .unwrap();
    let sat = dir.join("sat.flightzen");
    std::fs::write(
        &sat,
        r#"import = ["shared/bus.flightzen"]

[mission]
name = "SAT"
version = "2.0.0"
endianness = "big"

[[packet]]
name = "SAT_HK"
apid = 0x060
secondary_header = "none"
  [[packet.field]]
  name = "voltage"
  offset_bits = 0
  type = "u16"
  calibration = "mv"
"#,
    )
    .unwrap();

    // The merged dictionary lints as one document: the imported packet
    // counts, and the host's reference to the imported calibration resolves.
    let o = fz(&["lint", sat.to_str().unwrap()]);
    let s = stdout(&o);
    assert!(s.contains("2 packets, 2 parameters"), "{s}");
    assert!(!s.contains("unknown calibration"), "{s}");

    // decode + sim exercise the composed dictionary end to end.
    let sim = fz(&["sim", "--dict", sat.to_str().unwrap(), "--seed", "7"]);
    assert_eq!(sim.status.code(), Some(0), "{}", stdout(&sim));
    let mut dec = Command::new(env!("CARGO_BIN_EXE_flightzen"))
        .args(["decode", "--dict", sat.to_str().unwrap(), "-"])
        .current_dir(root())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write as _;
    dec.stdin.as_mut().unwrap().write_all(&sim.stdout).unwrap();
    let out = dec.wait_with_output().unwrap();
    let text = stdout(&out);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains("\"BUS_HK\""), "{}", lines[0]);
    assert!(lines[1].contains("\"SAT_HK\""), "{}", lines[1]);

    // A broken import is a read error, not a crash.
    std::fs::write(
        &sat,
        "import = [\"missing.flightzen\"]\n[mission]\nname = \"S\"\nversion = \"1.0.0\"\nendianness = \"big\"\n",
    )
    .unwrap();
    let o = fz(&["lint", sat.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2), "{}", stdout(&o));
    assert!(String::from_utf8_lossy(&o.stderr).contains("missing.flightzen"));
}

#[test]
fn decode_packets_jsonl_matches_snapshot() {
    let o = fz(&["decode", "--dict", DICT, "fixtures/packets/nominal.hex"]);
    assert_eq!(o.status.code(), Some(0));
    let s = stdout(&o);
    assert_eq!(s.lines().count(), 16);
    // Determinism: byte-identical to the committed snapshot on every OS.
    let snap =
        std::fs::read_to_string(root().join("fixtures/packets/nominal.decoded.jsonl")).unwrap();
    assert_eq!(s, snap.replace("\r\n", "\n"));
}

#[test]
fn decode_frames_gives_same_values() {
    let p = fz(&[
        "decode",
        "--dict",
        DICT,
        "fixtures/packets/nominal.hex",
        "--format",
        "csv",
    ]);
    let f = fz(&[
        "decode",
        "--dict",
        DICT,
        "--frames",
        "fixtures/frames/nominal.hex",
        "--format",
        "csv",
    ]);
    assert_eq!(f.status.code(), Some(0));
    // Drop the position column (byte offset vs frame index) and compare.
    let strip = |s: String| -> Vec<String> {
        s.lines()
            .skip(1)
            .map(|l| l.split_once(',').unwrap().1.to_string())
            .collect()
    };
    let (p, f) = (strip(stdout(&p)), strip(stdout(&f)));
    assert_eq!(p.len(), 201 * 2);
    assert_eq!(p, f);
}

#[test]
fn decode_flags_anomalies() {
    let o = fz(&[
        "decode",
        "--dict",
        DICT,
        "fixtures/packets/faults.hex",
        "--fail-on-anomaly",
    ]);
    assert_eq!(o.status.code(), Some(1));
    let s = stdout(&o);
    for code in ["CRC_FAIL", "SEQ_GAP", "LEN_MISMATCH", "UNKNOWN_PACKET"] {
        assert!(s.contains(code), "missing {code}");
    }
    let o = fz(&[
        "decode",
        "--dict",
        DICT,
        "--frames",
        "fixtures/frames/faults.hex",
    ]);
    let s = stdout(&o);
    assert!(
        s.contains("{\"frame\":1,\"anomaly\":{\"code\":\"CRC_FAIL\""),
        "{s}"
    );
    assert!(s.contains("VC_FRAME_GAP"));
}

#[test]
fn decode_reads_stdin() {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_flightzen"))
        .args(["decode", "--dict", DICT, "-"])
        .current_dir(root())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // PING telecommand.
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"18 c8 c0 00 00 04 2f 11 01 00 01\n")
        .unwrap();
    let o = child.wait_with_output().unwrap();
    assert!(stdout(&o).contains("\"name\":\"PING\""), "{}", stdout(&o));
}

#[test]
fn verify_golden_workflow() {
    let dir = std::env::temp_dir().join(format!("fz-verify-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let golden = dir.join("nominal.golden.jsonl");
    let g = golden.to_str().unwrap();
    let verify = |dict: &str, input: &str, extra: &[&str]| {
        let mut args = vec!["verify", "--dict", dict, input];
        args.extend_from_slice(extra);
        fz(&args)
    };
    const NOMINAL: &str = "fixtures/packets/nominal.hex";

    // Missing golden is an input error with a --bless hint.
    let o = verify(DICT, NOMINAL, &["--golden", g]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("--bless"));

    // --bless records; then verify passes.
    let o = verify(DICT, NOMINAL, &["--golden", g, "--bless"]);
    assert_eq!(o.status.code(), Some(0));
    assert!(stdout(&o).contains("blessed 16 event(s)"), "{}", stdout(&o));
    let o = verify(DICT, NOMINAL, &["--golden", g]);
    assert_eq!(o.status.code(), Some(0));
    assert!(
        stdout(&o).contains("ok: 16 event(s) match"),
        "{}",
        stdout(&o)
    );

    // A moved-field dictionary decodes differently: FAIL, exit 1, named paths.
    let o = verify(
        "fixtures/diff/kz-sim-1-moved-field.flightzen",
        NOMINAL,
        &["--golden", g],
    );
    assert_eq!(o.status.code(), Some(1));
    let s = stdout(&o);
    assert!(s.contains("FAIL:"), "{s}");
    assert!(s.contains("event[0].values.batt_temp.eng: 26.71 ->"), "{s}");
    assert!(s.contains(".limit: \"NOMINAL\" -> \"ALARM_LOW\""), "{s}");

    // A version bump alone changes no decoded value: still verifies.
    let bumped = dir.join("bumped.flightzen");
    let text = std::fs::read_to_string(root().join(DICT))
        .unwrap()
        .replacen("version = \"1.0.0\"", "version = \"1.0.1\"", 1);
    std::fs::write(&bumped, text).unwrap();
    let o = verify(bumped.to_str().unwrap(), NOMINAL, &["--golden", g]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));

    // The default golden path is <INPUT>.golden.jsonl.
    let input = dir.join("cap.hex");
    std::fs::copy(root().join(NOMINAL), &input).unwrap();
    let o = verify(DICT, input.to_str().unwrap(), &["--bless"]);
    assert_eq!(o.status.code(), Some(0));
    assert!(dir.join("cap.hex.golden.jsonl").exists());
    let o = verify(DICT, input.to_str().unwrap(), &[]);
    assert_eq!(o.status.code(), Some(0));
}

#[test]
fn sim_generates_decodable_traffic() {
    // Deterministic per seed; different seeds differ.
    let a = stdout(&fz(&["sim", "--dict", DICT, "--seed", "42"]));
    assert_eq!(a, stdout(&fz(&["sim", "--dict", DICT, "--seed", "42"])));
    assert_ne!(a, stdout(&fz(&["sim", "--dict", DICT, "--seed", "43"])));
    assert_eq!(a.lines().count(), 8, "{a}"); // one line per packet

    // The stream decodes anomaly-free — the round-trip is the claim.
    let dir = std::env::temp_dir().join(format!("fz-sim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cap = dir.join("cap.hex");
    std::fs::write(&cap, a).unwrap();
    let o = fz(&["decode", "--dict", DICT, cap.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    let decoded = stdout(&o);
    assert_eq!(decoded.lines().count(), 8);
    assert!(
        decoded.lines().all(|l| l.contains("\"anomalies\":[]")),
        "{decoded}"
    );
    // Limited values land inside their bands.
    assert!(!decoded.contains("\"limit\":\"ALARM"), "{decoded}");

    // …and verifies against its own golden, completing the loop.
    let o = fz(&["verify", "--dict", DICT, cap.to_str().unwrap(), "--bless"]);
    assert_eq!(o.status.code(), Some(0));
    let o = fz(&["verify", "--dict", DICT, cap.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));

    // Commands by name; a packet and a command can share the stream.
    let o = fz(&["sim", "--dict", DICT, "PING", "EPS_HK", "--seed", "1"]);
    let s = stdout(&o);
    assert_eq!(s.lines().count(), 2, "{s}");
    assert!(s.contains("18c8"), "{s}"); // TC packet: type bit set

    // --frames wraps telemetry; unknown names and bad flags are usage errors.
    let o = fz(&["sim", "--dict", DICT, "--frames", "--seed", "1"]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let frames_hex = stdout(&o);
    assert!(frames_hex.starts_with("1acffc1d"), "{frames_hex}");
    let fcap = dir.join("frames.hex");
    std::fs::write(&fcap, &frames_hex).unwrap();
    let o = fz(&["decode", "--dict", DICT, fcap.to_str().unwrap(), "--frames"]);
    assert_eq!(stdout(&o).lines().count(), 8, "{}", stdout(&o));
    assert_eq!(fz(&["sim", "--dict", DICT, "NOPE"]).status.code(), Some(2));
    assert_eq!(
        fz(&["sim", "--dict", DICT, "--vcid", "2"]).status.code(),
        Some(2)
    );
}

#[test]
fn tc_frames_uplink_commands() {
    // sim --frames on a tc_frame link carries telecommand packets in
    // variable-length frames; decode routes them back to commands.
    let dir = std::env::temp_dir().join(format!("fz-tc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dict = dir.join("tc.flightzen");
    std::fs::write(
        &dict,
        r#"[mission]
name = "TC"
version = "1.0.0"
spacecraft_id = 683
tc_frame = { length = 128, fecf = true, asm = true, seg_hdr = true }

[[command]]
name = "PING"
apid = 0x20
secondary_header = "pus_tc_v2"
service = 17
subservice = 1
  [[command.arg]]
  name = "code"
  offset_bits = 0
  type = "u16"
"#,
    )
    .unwrap();
    let d = dict.to_str().unwrap();
    let o = fz(&["lint", d]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));

    let o = fz(&[
        "sim", "--dict", d, "--frames", "--binary", "--seed", "7", "--count", "3",
    ]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(o.stdout.starts_with(&[0x1A, 0xCF, 0xFC, 0x1D]));
    let cap = dir.join("tc.bin");
    std::fs::write(&cap, &o.stdout).unwrap();

    let o = fz(&[
        "decode",
        "--dict",
        d,
        cap.to_str().unwrap(),
        "--frames",
        "--binary",
    ]);
    let s = stdout(&o);
    assert_eq!(o.status.code(), Some(0), "{s}");
    assert_eq!(s.matches("\"name\":\"PING\"").count(), 3, "{s}");
    assert!(s.contains("\"type\":\"TC\""), "{s}");
    assert!(!s.contains("anomaly"), "{s}");

    // Telemetry is refused on a TC link; commands refused on TM/AOS.
    let o = fz(&["sim", "--dict", DICT, "PING", "--frames"]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn import_csv_then_lint() {
    let dir = std::env::temp_dir().join(format!("fz-import-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for ext in ["csv", "xlsx"] {
        let out = dir.join(format!("sample-{ext}.flightzen"));
        let icd = format!("fixtures/icd/sample-icd.{ext}");
        let o = fz(&[
            "import",
            &icd,
            "--mission",
            "SAMPLE",
            "--cuc",
            "4,2",
            "--epoch",
            "2000-01-01T00:00:00 TAI",
            "-o",
            out.to_str().unwrap(),
        ]);
        if ext == "xlsx" && !cfg!(feature = "xlsx") {
            assert_eq!(o.status.code(), Some(2));
            continue;
        }
        assert_eq!(
            o.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
        let l = fz(&["lint", out.to_str().unwrap(), "--deny-warnings"]);
        assert_eq!(l.status.code(), Some(0), "{}", stdout(&l));
        assert!(stdout(&l).contains("1 packets, 5 parameters, 1 commands"));
    }
}

#[test]
fn import_xtce_then_lint() {
    let dir = std::env::temp_dir().join(format!("fz-xtce-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("eps.flightzen");
    // No --mission needed: XTCE carries the SpaceSystem name and version.
    let o = fz(&[
        "import",
        "fixtures/xtce/kz-sim-1-eps.xml",
        "-o",
        out.to_str().unwrap(),
    ]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(0), "{err}");
    assert!(
        err.contains("imported 2 packets (19 parameters), 1 commands; lint: 0 error(s)"),
        "{err}"
    );
    // The `Label` StringParameterType imports as a fixed string field.
    assert!(std::fs::read_to_string(&out).unwrap().contains("string[4]"));
    let l = fz(&["lint", out.to_str().unwrap()]);
    assert_eq!(l.status.code(), Some(0), "{}", stdout(&l));
    assert!(stdout(&l).contains("KZ-SIM-1 v1.0.0"));
}

#[test]
fn import_eds_with_defines() {
    let dir = std::env::temp_dir().join(format!("fz-eds-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("es.flightzen");
    let cfe = |f: &str| format!("fixtures/eds/cfe/{f}");
    let files: Vec<String> = [
        "cfe_es.xml",
        "cfe_time.xml",
        "base_types.xml",
        "cfe_resourceid.xml",
        "config.xml",
    ]
    .iter()
    .map(|f| cfe(f))
    .collect();
    // Without cfe-topicids.xml, a --define supplies the one topic ID needed.
    let mut args: Vec<&str> = vec!["import"];
    args.extend(files.iter().map(String::as_str));
    args.extend([
        "--define",
        "CFE_MISSION/ES_HK_TLM_TOPICID=0x20",
        "-o",
        out.to_str().unwrap(),
    ]);
    let o = fz(&args);
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(0), "{err}");
    assert!(err.contains("imported 1 packets"), "{err}");
    assert!(err.contains("lint: 0 error(s)"), "{err}");
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.contains("apid = 0x020"), "{text}");
    assert!(text.contains("secondary_header = \"custom\""), "{text}");
    let l = fz(&["lint", out.to_str().unwrap()]);
    assert_eq!(l.status.code(), Some(0), "{}", stdout(&l));
}

#[test]
fn import_fprime_json_then_lint() {
    let dir = std::env::temp_dir().join(format!("fz-fprime-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("kz.flightzen");
    let o = fz(&[
        "import",
        "fixtures/fprime/kz-mini.json",
        "-o",
        out.to_str().unwrap(),
    ]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(0), "{err}");
    assert!(err.contains("note: 1 parameter(s) not imported"), "{err}");
    assert!(err.contains("imported 4 packets"), "{err}");
    assert!(err.contains("2 commands; lint: 0 error(s)"), "{err}");
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(
        text.contains("id = { field = \"opcode\", value = 512 }"),
        "{text}"
    );
    let l = fz(&["lint", out.to_str().unwrap()]);
    assert_eq!(l.status.code(), Some(0), "{}", stdout(&l));
    assert!(stdout(&l).contains("Kz.Mini v0.3.0"));
}

#[test]
fn import_c_header_then_lint() {
    let dir = std::env::temp_dir().join(format!("fz-c-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("eps.flightzen");
    let o = fz(&[
        "import",
        "fixtures/c/kz-sim-1-eps.h",
        "--mission",
        "KZ-SIM-1",
        "--endianness",
        "big",
        "--cuc",
        "4,2",
        "--epoch",
        "2000-01-01T00:00:00 TAI",
        "-o",
        out.to_str().unwrap(),
    ]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(0), "{err}");
    assert!(!err.contains("conditionals"), "{err}");
    assert!(
        err.contains("imported 1 packets (33 parameters), 1 commands; lint: 0 error(s)"),
        "{err}"
    );
    let l = fz(&["lint", out.to_str().unwrap()]);
    assert_eq!(l.status.code(), Some(0), "{}", stdout(&l));
    // Structs without annotations need --packet; a bad value is a usage error.
    let o = fz(&[
        "import",
        "fixtures/c/kz-mini.h",
        "--mission",
        "T",
        "--packet",
        "plain",
    ]);
    assert_eq!(o.status.code(), Some(2));
    let o = fz(&["import", "fixtures/c/kz-mini.h", "--packet", "plain=0x10"]);
    assert_eq!(
        o.status.code(),
        Some(2),
        "--mission is required for C headers"
    );
}

#[test]
fn fmt_check() {
    let o = fz(&["fmt", "--check", DICT]);
    // The reference dictionary keeps comments, so it is not canonical...
    assert_eq!(o.status.code(), Some(1));
    // ...but the canonical form is a fixed point.
    let canon = stdout(&fz(&["fmt", DICT]));
    let dir = std::env::temp_dir().join(format!("fz-fmt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("c.flightzen");
    std::fs::write(&p, canon).unwrap();
    assert_eq!(
        fz(&["fmt", "--check", p.to_str().unwrap()]).status.code(),
        Some(0)
    );
}

#[test]
fn init_scaffolds_a_lint_clean_dictionary() {
    let dir = std::env::temp_dir().join(format!("fz-init-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("sat.flightzen");
    let f = file.to_str().unwrap();

    // Refuses to overwrite without --force.
    assert_eq!(
        fz(&[
            "init",
            f,
            "--packet",
            "HK=0x100",
            "--command",
            "RESET=0x300"
        ])
        .status
        .code(),
        Some(0)
    );
    assert_eq!(fz(&["init", f]).status.code(), Some(2));

    // The scaffold lints clean out of the box.
    assert_eq!(fz(&["lint", f]).status.code(), Some(0));

    // --force rewrites; names and options land in the file.
    assert_eq!(
        fz(&[
            "init",
            f,
            "--force",
            "--name",
            "KaalSat-1",
            "--endianness",
            "little",
            "--spacecraft-id",
            "0x2A",
            "--packet",
            "TLM=0x101",
        ])
        .status
        .code(),
        Some(0)
    );
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("name = \"KaalSat-1\""), "{text}");
    assert!(text.contains("endianness = \"little\""), "{text}");
    assert!(text.contains("spacecraft_id = 0x002A"), "{text}");
    assert!(text.contains("name = \"TLM\""), "{text}");
    assert!(text.contains("apid = 257"), "{text}");
    assert!(!text.contains("name = \"HK\""), "{text}");
    assert_eq!(fz(&["lint", f]).status.code(), Some(0));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn usage_errors() {
    assert_eq!(fz(&["frobnicate"]).status.code(), Some(2));
    assert_eq!(fz(&["decode"]).status.code(), Some(2));
    assert_eq!(fz(&["lint", DICT, "--bogus"]).status.code(), Some(2));
    assert_eq!(fz(&["--version"]).status.code(), Some(0));
    assert!(stdout(&fz(&["rules"])).contains("FZ003"));
}

#[test]
fn diff_gates_breaking_changes() {
    let moved = "fixtures/diff/kz-sim-1-moved-field.flightzen";
    // The moved-field dictionary is itself valid: only diff can catch it.
    assert_eq!(fz(&["lint", moved]).status.code(), Some(0));
    let o = fz(&["diff", DICT, moved]);
    assert_eq!(o.status.code(), Some(1));
    let s = stdout(&o);
    assert!(
        s.contains("BREAKING packet[EPS_HK].field[batt_temp]: offset_bits 32 -> 40"),
        "{s}"
    );
    assert!(s.contains("FAIL: KZ-SIM-1 1.0.0 -> 1.0.0: BREAKING"), "{s}");

    let minor = "fixtures/diff/kz-sim-1-v1.1.0.flightzen";
    let o = fz(&["diff", DICT, minor]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    assert!(stdout(&o).contains("MINOR (0 breaking, 3 minor, 0 patch)"));
    // Going backwards is a downgrade with breaking changes (removals).
    assert_eq!(fz(&["diff", minor, DICT]).status.code(), Some(1));
    assert_eq!(fz(&["diff", DICT, DICT]).status.code(), Some(0));

    let o = fz(&["diff", DICT, moved, "--format", "json"]);
    let s = stdout(&o);
    assert!(s.starts_with("{\"class\":\"BREAKING\""), "{s}");
    assert!(s.contains("\"pass\":false"));
    assert_eq!(fz(&["diff", DICT]).status.code(), Some(2));
}

#[test]
fn explain_hex_arguments_and_files() {
    // PING telecommand as hex arguments, with and without a dictionary.
    let o = fz(&[
        "explain", "18", "c8", "c0", "00", "00", "04", "2f", "11", "01", "00", "01",
    ]);
    assert_eq!(o.status.code(), Some(0));
    assert!(stdout(&o).contains("0x0C8 = 200"));
    let o = fz(&["explain", "--dict", DICT, "18c8c00000042f11010001"]);
    let s = stdout(&o);
    assert!(s.contains("PING — primary header"), "{s}");
    assert!(s.contains("service type"), "{s}");

    let o = fz(&[
        "explain",
        "--dict",
        DICT,
        "--input",
        "fixtures/frames/nominal.hex",
    ]);
    assert_eq!(o.status.code(), Some(0));
    assert!(stdout(&o).contains("frame 4 — TM transfer frame (256 octets)"));

    let o = fz(&[
        "explain",
        "--dict",
        DICT,
        "--input",
        "fixtures/packets/faults.hex",
        "--format",
        "json",
    ]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stdout(&o).contains("CRC_FAIL"));
    assert_eq!(fz(&["explain", "zz"]).status.code(), Some(2));
}

#[test]
fn gen_targets() {
    let h = stdout(&fz(&["gen", DICT, "--target", "c"]));
    assert!(h.contains("#ifndef KZ_SIM_1_FLIGHTZEN_H"), "{}", &h[..200]);
    assert!(h.contains("kz_sim_1_eps_hk_decode"));
    let py = stdout(&fz(&["gen", DICT, "-t", "python"]));
    assert!(py.contains("class EpsHk:"));
    let x = stdout(&fz(&["gen", DICT, "--target=xtce"]));
    assert!(x.contains("<xtce:SpaceSystem"));
    assert!(x.contains("XTCE/20180204"));
    let x13 = stdout(&fz(&["gen", DICT, "--target=xtce13"]));
    assert!(x13.contains("<xtce:SpaceSystem"));
    assert!(x13.contains("XTCE/20250214"));
    let dir = std::env::temp_dir().join(format!("fz-gen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("kz.h");
    let o = fz(&["gen", DICT, "-t", "c", "-o", out.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&out).unwrap(), h);
    assert_eq!(fz(&["gen", DICT]).status.code(), Some(2));
    assert_eq!(fz(&["gen", DICT, "-t", "rust"]).status.code(), Some(2));
    // A dictionary with lint errors is refused.
    let bad = dir.join("bad.flightzen");
    std::fs::write(
        &bad,
        "[mission]\nname = \"x\"\nversion = \"0.1.0\"\n\n[[packet]]\nname = \"a\"\napid = 1\n\n[[packet]]\nname = \"b\"\napid = 1\n",
    )
    .unwrap();
    let o = fz(&["gen", bad.to_str().unwrap(), "-t", "c"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(o.stdout.is_empty());
}

#[test]
fn book_writes_the_data_book() {
    let md = stdout(&fz(&["book", DICT]));
    // Deterministic output: same input, same document.
    assert_eq!(md, stdout(&fz(&["book", DICT])));
    for needle in [
        "<!-- Generated by `flightzen book`",
        "# KZ-SIM-1 — data book",
        "Dictionary version `1.0.0`",
        "## Contents",
        "## Calibrations",
        "### `thermistor_10k`",
        "## Telemetry",
        "### `EPS_HK`",
        "| APID | 0x064 (100) |",
        "| `batt_voltage` | 0.0+16 | `u16` | V |",
        "[`millivolts`](#millivolts)",
        "| `batt_heater_on` | 7.5+1 | `u1` |  |  |  | 0=OFF, 1=ON |",
        "## Telecommands",
        "### `PING`",
    ] {
        assert!(md.contains(needle), "missing {needle:?}\n{md}");
    }
    // Links inside the table point at the calibration anchors.
    assert!(md.contains("warn 6.8…8.4, alarm 6.4…8.6"), "{md}");

    // -o writes the same text; a lint-failing dictionary is refused.
    let dir = std::env::temp_dir().join(format!("fz-book-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("book.md");
    let o = fz(&["book", DICT, "-o", out.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&out).unwrap(), md);
    let bad = dir.join("bad.flightzen");
    std::fs::write(
        &bad,
        "[mission]\nname = \"x\"\nversion = \"0.1.0\"\n\n[[packet]]\nname = \"a\"\napid = 1\n\n[[packet]]\nname = \"b\"\napid = 1\n",
    )
    .unwrap();
    assert_eq!(fz(&["book", bad.to_str().unwrap()]).status.code(), Some(1));
}

#[test]
fn ci_formats_point_at_lines() {
    let moved = "fixtures/diff/kz-sim-1-moved-field.flightzen";
    let o = fz(&["diff", DICT, moved, "--format", "github"]);
    assert_eq!(o.status.code(), Some(1));
    let out = stdout(&o);
    assert!(
        out.contains(&format!(
            "::error file={moved},line=88,title=BREAKING change::packet[EPS_HK].field[batt_soc]"
        )),
        "{out}"
    );
    assert!(out.contains("title=version bump::"), "{out}");
    let gl = stdout(&fz(&["diff", DICT, moved, "--format", "gitlab"]));
    assert!(gl.starts_with('[') && gl.trim_end().ends_with(']'), "{gl}");
    assert_eq!(gl.matches("\"check_name\"").count(), 3, "{gl}");
    assert!(gl.contains("\"severity\":\"critical\""), "{gl}");
    // A clean dictionary: no annotations, an empty report.
    let o = fz(&["lint", DICT, "--format", "github"]);
    assert_eq!((o.status.code(), stdout(&o)), (Some(0), String::new()));
    assert_eq!(stdout(&fz(&["lint", DICT, "--format", "gitlab"])), "[]\n");
}

#[test]
fn lint_and_fmt_take_several_files() {
    let v11 = "fixtures/diff/kz-sim-1-v1.1.0.flightzen";
    let o = fz(&["lint", DICT, v11]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    assert!(
        out.contains(&format!("{v11}: ok: KZ-SIM-1 v1.1.0")),
        "{out}"
    );
    let dir = std::env::temp_dir().join(format!("fz-multi-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("bad.flightzen");
    std::fs::write(
        &bad,
        "[mission]\nname = \"x\"\nversion = \"0.1.0\"\n\n[[packet]]\nname = \"a\"\napid = 1\n\n[[packet]]\nname = \"b\"\napid = 1\n",
    )
    .unwrap();
    let o = fz(&["lint", DICT, bad.to_str().unwrap(), "--format", "github"]);
    assert_eq!(o.status.code(), Some(1));
    let out = stdout(&o);
    assert!(out.contains("title=FZ002::"), "{out}");
    assert!(out.contains(",line=10,title=FZ002"), "{out}");
    // fmt: several files need --check or --write.
    assert_eq!(fz(&["fmt", DICT, v11]).status.code(), Some(2));
    let a = dir.join("a.flightzen");
    let b = dir.join("b.flightzen");
    for p in [&a, &b] {
        std::fs::write(p, std::fs::read_to_string(root().join(DICT)).unwrap()).unwrap();
    }
    let (a, b) = (a.to_str().unwrap(), b.to_str().unwrap());
    assert_eq!(fz(&["fmt", "--check", a, b]).status.code(), Some(1));
    assert_eq!(fz(&["fmt", "--write", a, b]).status.code(), Some(0));
    assert_eq!(fz(&["fmt", "--check", a, b]).status.code(), Some(0));
}

#[test]
fn sign_keygen_verify_tamper_end_to_end() {
    let dir = std::env::temp_dir().join(format!("fz-sign-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dict = dir.join("m.flightzen");
    std::fs::write(
        &dict,
        "# mission dictionary — provenance matters\n[mission]\nname = \"sat\"\nversion = \"1.0.0\"\n\n[[packet]]\nname = \"hk\"\napid = 1\nsecondary_header = \"none\"\n  [[packet.field]]\n  name = \"rate\"\n  offset_bits = 0\n  type = \"u16\"\n",
    )
    .unwrap();
    let key_path = dir.join("m.key");
    let (dict, key) = (dict.to_str().unwrap(), key_path.to_str().unwrap());

    // keygen → sign → verify round trip; comments and fmt survive.
    // `keygen` draws entropy from /dev/urandom — Unix only; elsewhere the
    // documented fallback is writing 32 bytes as hex yourself.
    #[cfg(unix)]
    {
        let o = fz(&["keygen", key]);
        assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
        assert!(stdout(&o).contains("signer = "), "{:?}", stdout(&o));
    }
    #[cfg(not(unix))]
    {
        assert_eq!(fz(&["keygen", key]).status.code(), Some(2));
        std::fs::write(&key_path, format!("{}\n", "42".repeat(32))).unwrap();
    }
    let o = fz(&["sign", dict, "--key", key]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    let signed = std::fs::read_to_string(dict).unwrap();
    assert!(signed.contains("[signature]"), "{signed}");
    assert!(signed.contains("# mission dictionary"), "{signed}");
    let o = fz(&["sign", dict]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    assert!(stdout(&o).contains("valid signature"), "{}", stdout(&o));
    assert_eq!(fz(&["fmt", "--write", dict]).status.code(), Some(0));
    assert_eq!(fz(&["sign", dict]).status.code(), Some(0));

    // Tamper: every dictionary-reading command refuses; lint says FZ022.
    std::fs::write(dict, signed.replace("u16", "u32")).unwrap();
    let o = fz(&["sign", dict]);
    assert_eq!(o.status.code(), Some(1), "{}", stdout(&o));
    let o = fz(&["lint", dict]);
    assert_eq!(o.status.code(), Some(1), "{}", stdout(&o));
    assert!(stdout(&o).contains("FZ022"), "{}", stdout(&o));
    let o = fz(&["book", dict, "-o", dir.join("b.md").to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2), "{}", stdout(&o));
    let _ = std::fs::remove_dir_all(&dir);
}
