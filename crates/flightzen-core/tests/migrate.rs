//! `fmt --migrate`: folding `# flattened:` markers back into `[[type]]`
//! records. Markers are emitted by `import --flatten`; each marks one
//! flattened leaf field with the record type and container path it came
//! from.

use flightzen_core::dict;
use flightzen_core::migrate::migrate_marked;
use flightzen_core::model::{DataType, Dictionary, NamedType};

const HEADER: &str = r#"
[mission]
name = "T"
version = "0.1.0"
endianness = "big"

"#;

fn migrate(src: &str) -> Dictionary {
    migrate_marked(src)
        .unwrap()
        .expect("markers present")
        .dictionary
}

fn ty<'d>(d: &'d Dictionary, name: &str) -> &'d NamedType {
    d.types
        .iter()
        .find(|t| t.name == name)
        .unwrap_or_else(|| panic!("no [[type]] `{name}`"))
}

fn field<'d>(d: &'d Dictionary, packet: &str, name: &str) -> &'d flightzen_core::model::Field {
    d.packets
        .iter()
        .find(|p| p.name == packet)
        .unwrap()
        .fields
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no field `{name}` in `{packet}`"))
}

#[test]
fn no_markers_is_none() {
    let src = format!("{HEADER}[[packet]]\nname = \"P\"\napid = 1\n");
    assert!(migrate_marked(&src).unwrap().is_none());
}

#[test]
fn folds_a_flattened_container() {
    // EDS-style: `Status` leaves flattened with `_`-joined names.
    let src = format!(
        "{HEADER}[[packet]]\nname = \"HK\"\napid = 1\n\
         \n  [[packet.field]]\n  # flattened: Status Status 8\n  name = \"Status_Mode\"\n  offset_bits = 0\n  type = \"u3\"\n\
         \n  [[packet.field]]\n  # flattened: Status Status 8\n  name = \"Status_Heater\"\n  offset_bits = 3\n  type = \"u1\"\n\
         \n  [[packet.field]]\n  name = \"Count\"\n  offset_bits = 8\n  type = \"u8\"\n"
    );
    let d = migrate(&src);
    let st = ty(&d, "Status");
    assert_eq!(st.fields.len(), 2);
    assert_eq!(st.fields[0].name, "Mode");
    assert_eq!(st.fields[0].offset_bits, 0);
    assert_eq!(st.fields[1].name, "Heater");
    assert_eq!(st.fields[1].offset_bits, 3);
    // size_bits exceeds the natural 4-bit span -> kept.
    assert_eq!(st.size_bits, Some(8));

    let f = field(&d, "HK", "Status");
    assert_eq!(f.ty, DataType::Record);
    let tr = f.type_ref.as_ref().unwrap();
    assert_eq!(tr.name, "Status");
    assert_eq!(tr.count, 1);
    assert_eq!(f.offset_bits, 0);
    // The untouched field stays.
    assert_eq!(field(&d, "HK", "Count").offset_bits, 8);
    // The flat names are gone.
    assert!(d.packets[0].fields.iter().all(|f| f.name != "Status_Mode"));
    // The migrated dictionary still parses/lints as a model.
    dict::from_str(&dict::to_string(&d)).unwrap();
}

#[test]
fn strips_the_flattened_prefix_not_the_type_name() {
    // F Prime-style: channel `Kz.eps.Batt` flattens to `Kz_eps_Batt_*`;
    // the marker path is the record member name `Kz_eps_Batt`.
    let src = format!(
        "{HEADER}[[packet]]\nname = \"HK\"\napid = 1\n\
         \n  [[packet.field]]\n  # flattened: Kz_Batt Kz_eps_Batt 104\n  name = \"Kz_eps_Batt_voltage\"\n  offset_bits = 0\n  type = \"f32\"\n\
         \n  [[packet.field]]\n  # flattened: Kz_Batt Kz_eps_Batt 104\n  name = \"Kz_eps_Batt_cells\"\n  offset_bits = 32\n  type = \"u16[4]\"\n\
         \n  [[packet.field]]\n  name = \"Kz_eps_Mode\"\n  offset_bits = 96\n  type = \"i8\"\n"
    );
    let d = migrate(&src);
    let b = ty(&d, "Kz_Batt");
    assert_eq!(
        b.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
        ["voltage", "cells"]
    );
    let f = field(&d, "HK", "Kz_eps_Batt");
    assert_eq!(f.type_ref.as_ref().unwrap().name, "Kz_Batt");
    // Untouched sibling keeps its name.
    assert!(field(&d, "HK", "Kz_eps_Mode").type_ref.is_none());
}

#[test]
fn folds_array_elements_into_a_counted_record() {
    // C-header-style: `SaString_t sa[8]` flattens to per-element fields.
    let mut src = format!("{HEADER}[[packet]]\nname = \"EPS\"\napid = 1\n");
    for i in 0..3u32 {
        for (leaf, off, ty_) in [("voltage", i * 32, "u16"), ("current", i * 32 + 16, "u16")] {
            src.push_str(&format!(
                "\n  [[packet.field]]\n  # flattened: SaString_t sa[{i}] 32\n  name = \"sa_{i}_{leaf}\"\n  offset_bits = {off}\n  type = \"{ty_}\"\n"
            ));
        }
    }
    let d = migrate(&src);
    let st = ty(&d, "SaString_t");
    assert_eq!(st.fields.len(), 2);
    let f = field(&d, "EPS", "sa");
    let tr = f.type_ref.as_ref().unwrap();
    assert_eq!(tr.name, "SaString_t");
    assert_eq!(tr.count, 3);
}

#[test]
fn synthesizes_intermediate_containers() {
    // Marks only exist at the innermost container; `Outer.Inner` implies
    // an `Outer` type holding a record member `Inner`.
    let src = format!(
        "{HEADER}[[packet]]\nname = \"HK\"\napid = 1\n\
         \n  [[packet.field]]\n  # flattened: Inner Outer.Inner 16\n  name = \"Outer_Inner_x\"\n  offset_bits = 0\n  type = \"u8\"\n\
         \n  [[packet.field]]\n  # flattened: Inner Outer.Inner 16\n  name = \"Outer_Inner_y\"\n  offset_bits = 8\n  type = \"u8\"\n"
    );
    let d = migrate(&src);
    ty(&d, "Inner");
    let outer = d
        .types
        .iter()
        .find(|t| t.fields.iter().any(|f| f.name == "Inner"))
        .expect("an intermediate type holding `Inner`");
    let m = &outer.fields[0];
    assert_eq!(m.ty, DataType::Record);
    assert_eq!(m.type_ref.as_ref().unwrap().name, "Inner");
    // Top-level member chains down to it.
    let top = field(&d, "HK", &outer.name.clone());
    assert_eq!(top.ty, DataType::Record);
}

#[test]
fn unmigratable_leaves_stay_flat() {
    // A `length`-carrying member cannot live in a fixed record: the whole
    // group stays flattened rather than corrupting the wire layout.
    let src = format!(
        "{HEADER}[[packet]]\nname = \"HK\"\napid = 1\n\
         \n  [[packet.field]]\n  # flattened: Msg Msg 40\n  name = \"Msg_text_len\"\n  offset_bits = 0\n  type = \"u8\"\n  length = \"text\"\n\
         \n  [[packet.field]]\n  # flattened: Msg Msg 40\n  name = \"Msg_text\"\n  offset_bits = 8\n  type = \"string[8]\"\n"
    );
    // `length` on the wrong side is invalid TOML-wise for the parser? It
    // parses; migrate must refuse the fold.
    let r = migrate_marked(&src);
    match r {
        Ok(Some(m)) => {
            assert!(m.dictionary.types.is_empty(), "nothing should fold");
            assert!(m.consumed.is_empty());
        }
        Ok(None) => {}
        Err(e) => panic!("unexpected parse error: {e}"),
    }
}

#[test]
fn inconsistent_marks_stay_flat() {
    // Same member marked with two different types: refuse to guess.
    let src = format!(
        "{HEADER}[[packet]]\nname = \"HK\"\napid = 1\n\
         \n  [[packet.field]]\n  # flattened: A P 8\n  name = \"P_x\"\n  offset_bits = 0\n  type = \"u8\"\n\
         \n  [[packet.field]]\n  # flattened: B P 8\n  name = \"P_y\"\n  offset_bits = 8\n  type = \"u8\"\n"
    );
    // Nothing folds -> no migration at all.
    assert!(migrate_marked(&src).unwrap().is_none());
}

#[test]
fn folds_command_arguments() {
    let src = format!(
        "{HEADER}[[command]]\nname = \"SET\"\napid = 1\n\
         \n  [[command.arg]]\n  # flattened: Cfg Cfg 16\n  name = \"Cfg_mode\"\n  offset_bits = 0\n  type = \"u8\"\n\
         \n  [[command.arg]]\n  # flattened: Cfg Cfg 16\n  name = \"Cfg_gain\"\n  offset_bits = 8\n  type = \"u8\"\n"
    );
    let d = migrate(&src);
    ty(&d, "Cfg");
    let c = &d.commands[0];
    assert_eq!(c.args.len(), 1);
    assert_eq!(c.args[0].name, "Cfg");
    assert_eq!(c.args[0].type_ref.as_ref().unwrap().name, "Cfg");
}

#[test]
fn partial_groups_fold_independently() {
    // Two containers; only one has consistent marks.
    let src = format!(
        "{HEADER}[[packet]]\nname = \"HK\"\napid = 1\n\
         \n  [[packet.field]]\n  # flattened: Good Good 8\n  name = \"Good_a\"\n  offset_bits = 0\n  type = \"u8\"\n\
         \n  [[packet.field]]\n  # flattened: Bad Bad 8\n  name = \"Bad_a\"\n  offset_bits = 8\n  type = \"u8\"\n\
         \n  [[packet.field]]\n  # flattened: Other Bad 8\n  name = \"Bad_b\"\n  offset_bits = 16\n  type = \"u8\"\n"
    );
    let m = migrate_marked(&src).unwrap().unwrap();
    assert_eq!(m.dictionary.types.len(), 1);
    assert_eq!(m.dictionary.types[0].name, "Good");
    // `Bad` stays flat: its members keep their names.
    let names: Vec<_> = m.dictionary.packets[0]
        .fields
        .iter()
        .map(|f| f.name.as_str())
        .collect();
    assert!(names.contains(&"Bad_a"));
    assert!(names.contains(&"Bad_b"));
    assert!(names.contains(&"Good"));
}

#[test]
fn unmarked_fields_between_marked_ones_keep_offsets() {
    // Folding must not renumber the surviving members.
    let src = format!(
        "{HEADER}[[packet]]\nname = \"HK\"\napid = 1\n\
         \n  [[packet.field]]\n  name = \"Head\"\n  offset_bits = 0\n  type = \"u8\"\n\
         \n  [[packet.field]]\n  # flattened: T T 16\n  name = \"T_a\"\n  offset_bits = 8\n  type = \"u8\"\n\
         \n  [[packet.field]]\n  name = \"Tail\"\n  offset_bits = 24\n  type = \"u8\"\n"
    );
    let d = migrate(&src);
    assert_eq!(field(&d, "HK", "Head").offset_bits, 0);
    assert_eq!(field(&d, "HK", "T").offset_bits, 8);
    assert_eq!(field(&d, "HK", "Tail").offset_bits, 24);
}
