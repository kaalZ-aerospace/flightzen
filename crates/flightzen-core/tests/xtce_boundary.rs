//! The XTCE coverage boundary, pinned: every consequence class listed
//! in `docs/xtce-coverage.md` is produced by a fixture here, so the doc
//! cannot drift from the importer.
//!
//! Three consequences, matching the doc:
//! - **skipped member** — the member drops out and the packet imports
//!   without it (`note:`), because the rest of the layout still parses;
//! - **dropped detail** — the member imports but an attribute is lost
//!   (`note:`);
//! - **hard error** — the import fails entirely, because the layout
//!   cannot be trusted.
//!
//! Fixtures are minimal: a canonical CCSDS primary header base plus one
//! packet container, or a one-argument base meta-command plus one
//! command.

use flightzen_core::dict;
use flightzen_core::lint;
use flightzen_core::xtce;

/// CCSDS primary-header base container + `P` packet on it (APID 96).
fn tm_doc(types: &str, params: &str, entries: &str) -> String {
    format!(
        r#"<xtce:SpaceSystem xmlns:xtce="http://www.omg.org/spec/XTCE/20180204" name="B">
<xtce:TelemetryMetaData>
<xtce:ParameterTypeSet>
  <xtce:IntegerParameterType name="fz_U3" signed="false"><xtce:IntegerDataEncoding sizeInBits="3"/></xtce:IntegerParameterType>
  <xtce:IntegerParameterType name="fz_U1" signed="false"><xtce:IntegerDataEncoding sizeInBits="1"/></xtce:IntegerParameterType>
  <xtce:IntegerParameterType name="fz_U11" signed="false"><xtce:IntegerDataEncoding sizeInBits="11"/></xtce:IntegerParameterType>
  <xtce:IntegerParameterType name="fz_U2" signed="false"><xtce:IntegerDataEncoding sizeInBits="2"/></xtce:IntegerParameterType>
  <xtce:IntegerParameterType name="fz_U14" signed="false"><xtce:IntegerDataEncoding sizeInBits="14"/></xtce:IntegerParameterType>
  <xtce:IntegerParameterType name="fz_U16" signed="false"><xtce:IntegerDataEncoding sizeInBits="16"/></xtce:IntegerParameterType>
  <xtce:IntegerParameterType name="u8t" signed="false" sizeInBits="8"><xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"/></xtce:IntegerParameterType>
  {types}
</xtce:ParameterTypeSet>
<xtce:ParameterSet>
  <xtce:Parameter name="ccsds_version" parameterTypeRef="fz_U3"/>
  <xtce:Parameter name="ccsds_type" parameterTypeRef="fz_U1"/>
  <xtce:Parameter name="ccsds_sec_hdr_flag" parameterTypeRef="fz_U1"/>
  <xtce:Parameter name="ccsds_apid" parameterTypeRef="fz_U11"/>
  <xtce:Parameter name="ccsds_seq_flags" parameterTypeRef="fz_U2"/>
  <xtce:Parameter name="ccsds_seq_count" parameterTypeRef="fz_U14"/>
  <xtce:Parameter name="ccsds_length" parameterTypeRef="fz_U16"/>
  {params}
</xtce:ParameterSet>
<xtce:ContainerSet>
  <xtce:SequenceContainer name="CCSDS" abstract="true"><xtce:EntryList>
    <xtce:ParameterRefEntry parameterRef="ccsds_version"/>
    <xtce:ParameterRefEntry parameterRef="ccsds_type"/>
    <xtce:ParameterRefEntry parameterRef="ccsds_sec_hdr_flag"/>
    <xtce:ParameterRefEntry parameterRef="ccsds_apid"/>
    <xtce:ParameterRefEntry parameterRef="ccsds_seq_flags"/>
    <xtce:ParameterRefEntry parameterRef="ccsds_seq_count"/>
    <xtce:ParameterRefEntry parameterRef="ccsds_length"/>
  </xtce:EntryList></xtce:SequenceContainer>
  {entries}
</xtce:ContainerSet>
</xtce:TelemetryMetaData>
</xtce:SpaceSystem>"#
    )
}

/// `P` restricted to APID 96, with the given extra entries.
fn packet(entries: &str) -> String {
    format!(
        r#"<xtce:SequenceContainer name="P"><xtce:EntryList>
    {entries}
  </xtce:EntryList>
  <xtce:BaseContainer containerRef="CCSDS"><xtce:RestrictionCriteria>
    <xtce:ComparisonList><xtce:Comparison parameterRef="ccsds_apid" value="96"/></xtce:ComparisonList>
  </xtce:RestrictionCriteria></xtce:BaseContainer>
  </xtce:SequenceContainer>"#
    )
}

/// Base meta-command `Base` (argument `h_apid`) + command `C` assigning
/// `h_apid = 96`.
fn tc_doc(arg_types: &str, args: &str, assignments: &str, entries: &str) -> String {
    format!(
        r#"<xtce:SpaceSystem xmlns:xtce="http://www.omg.org/spec/XTCE/20180204" name="B">
<xtce:CommandMetaData>
<xtce:ArgumentTypeSet>
  <xtce:IntegerArgumentType name="u8a" signed="false" sizeInBits="8"><xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"/></xtce:IntegerArgumentType>
  {arg_types}
</xtce:ArgumentTypeSet>
<xtce:MetaCommandSet>
  <xtce:MetaCommand name="Base" abstract="true">
    <xtce:ArgumentList><xtce:Argument name="h_apid" argumentTypeRef="u8a"/></xtce:ArgumentList>
    <xtce:CommandContainer name="BC"><xtce:EntryList>
      <xtce:ArgumentRefEntry argumentRef="h_apid"/>
    </xtce:EntryList></xtce:CommandContainer>
  </xtce:MetaCommand>
  <xtce:MetaCommand name="C">
    <xtce:ArgumentList>{args}</xtce:ArgumentList>
    <xtce:BaseMetaCommand metaCommandRef="Base"><xtce:ArgumentAssignmentList>
      <xtce:ArgumentAssignment argumentName="h_apid" argumentValue="96"/>
      {assignments}
    </xtce:ArgumentAssignmentList></xtce:BaseMetaCommand>
    <xtce:CommandContainer name="CC"><xtce:EntryList>{entries}</xtce:EntryList></xtce:CommandContainer>
  </xtce:MetaCommand>
</xtce:MetaCommandSet>
</xtce:CommandMetaData>
</xtce:SpaceSystem>"#
    )
}

fn has(notes: &[String], want: &str) -> bool {
    notes.iter().any(|n| n.contains(want))
}

fn err_of(text: &str) -> String {
    xtce::import(text, xtce::XtceOptions::default())
        .unwrap_err()
        .message
}

#[test]
fn skipped_members_report_and_survive() {
    // An unsupported member *with a declared bit size* is placed, then
    // dropped with a note — its span stays occupied, the packet imports.
    let cases: &[(&str, &str, &str)] = &[
        // (parameter type, parameter, want in the skip note)
        (
            r#"<xtce:IntegerParameterType name="badenc" signed="true" sizeInBits="8">
               <xtce:IntegerDataEncoding sizeInBits="8" encoding="onesComplement"/></xtce:IntegerParameterType>"#,
            r#"<xtce:Parameter name="p" parameterTypeRef="badenc"/>"#,
            "integer encoding `onesComplement`",
        ),
        (
            r#"<xtce:IntegerParameterType name="big" signed="false" sizeInBits="96">
               <xtce:IntegerDataEncoding sizeInBits="96" encoding="unsigned"/></xtce:IntegerParameterType>"#,
            r#"<xtce:Parameter name="p" parameterTypeRef="big"/>"#,
            "integer size 96",
        ),
        (
            r#"<xtce:FloatParameterType name="mil" sizeInBits="32">
               <xtce:FloatDataEncoding sizeInBits="32" encoding="MILSTD_1750A"/></xtce:FloatParameterType>"#,
            r#"<xtce:Parameter name="p" parameterTypeRef="mil"/>"#,
            "float encoding `MILSTD_1750A`",
        ),
    ];
    for (ty, param, want) in cases {
        let text = tm_doc(
            ty,
            &format!(
                r#"<xtce:Parameter name="n" parameterTypeRef="u8t"/>{param}
                   <xtce:Parameter name="ok" parameterTypeRef="u8t"/>"#
            ),
            &packet(
                r#"<xtce:ParameterRefEntry parameterRef="n"/>
                   <xtce:ParameterRefEntry parameterRef="p"/>
                   <xtce:ParameterRefEntry parameterRef="ok"/>"#,
            ),
        );
        let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
        assert!(
            has(&r.notes, "skipped") && has(&r.notes, want),
            "want skip of {want} in {:?}",
            r.notes
        );
        // The packet survives with the two sound members.
        let pkt = r
            .dictionary
            .packets
            .iter()
            .find(|p| p.name == "P")
            .expect("packet survives");
        assert_eq!(pkt.fields.len(), 2, "{want}: only n and ok should import");
    }
}

#[test]
fn unsizable_members_fail_with_the_reason() {
    // An unsupported member with *no declared bit size* cannot be
    // placed — the import fails, naming the unsupported kind.
    let cases: &[(&str, &str)] = &[
        (
            // An aggregate whose member type does not resolve has no
            // computable span — it cannot be placed.
            r#"<xtce:AggregateParameterType name="agg"><xtce:MemberList>
               <xtce:Member name="x" typeRef="missing"/></xtce:MemberList></xtce:AggregateParameterType>"#,
            "has no fixed size",
        ),
        (
            r#"<xtce:AbsoluteTimeParameterType name="t">
               <xtce:Encoding units="seconds"><xtce:IntegerDataEncoding sizeInBits="32" encoding="unsigned"/></xtce:Encoding>
               <xtce:ReferenceTime><xtce:OffsetFrom parameterRef="n"/></xtce:ReferenceTime></xtce:AbsoluteTimeParameterType>"#,
            "AbsoluteTimeParameterType types are not supported",
        ),
        (
            r#"<xtce:StringParameterType name="nofix"><xtce:StringDataEncoding>
               <xtce:Variable><xtce:DynamicValue><xtce:ParameterInstanceRef parameterRef="n"/></xtce:DynamicValue></xtce:Variable>
               </xtce:StringDataEncoding></xtce:StringParameterType>"#,
            "variable string needs a fixed maxSizeInBits",
        ),
        (
            r#"<xtce:ArrayParameterType name="two" arrayTypeRef="u8t" numberOfDimensions="2">
               <xtce:DimensionList><xtce:Dimension>
               <xtce:StartingIndex><xtce:FixedValue>0</xtce:FixedValue></xtce:StartingIndex>
               <xtce:EndingIndex><xtce:FixedValue>1</xtce:FixedValue></xtce:EndingIndex>
               </xtce:Dimension><xtce:Dimension>
               <xtce:StartingIndex><xtce:FixedValue>0</xtce:FixedValue></xtce:StartingIndex>
               <xtce:EndingIndex><xtce:FixedValue>1</xtce:FixedValue></xtce:EndingIndex>
               </xtce:Dimension></xtce:DimensionList></xtce:ArrayParameterType>"#,
            "2-dimensional arrays unsupported",
        ),
        (
            r#"<xtce:ArrayParameterType name="noidx" arrayTypeRef="u8t" numberOfDimensions="1">
               <xtce:DimensionList><xtce:Dimension>
               <xtce:StartingIndex><xtce:FixedValue>0</xtce:FixedValue></xtce:StartingIndex>
               </xtce:Dimension></xtce:DimensionList></xtce:ArrayParameterType>"#,
            "array needs fixed start/end indexes",
        ),
        (
            r#"<xtce:ArrayParameterType name="baddyn" arrayTypeRef="u8t" numberOfDimensions="1">
               <xtce:DimensionList><xtce:Dimension>
               <xtce:StartingIndex><xtce:FixedValue>0</xtce:FixedValue></xtce:StartingIndex>
               <xtce:EndingIndex><xtce:DynamicValue><xtce:ParameterInstanceRef parameterRef="n"/><xtce:LinearAdjustment slope="1" intercept="0"/></xtce:DynamicValue></xtce:EndingIndex>
               </xtce:Dimension></xtce:DimensionList></xtce:ArrayParameterType>"#,
            "dynamic array bound must be `count - 1`",
        ),
    ];
    for (ty, want) in cases {
        let text = tm_doc(
            ty,
            r#"<xtce:Parameter name="n" parameterTypeRef="u8t"/>
               <xtce:Parameter name="p" parameterTypeRef="T0"/>
               <xtce:Parameter name="ok" parameterTypeRef="u8t"/>"#
                .replace(
                    "T0",
                    ty.split("name=\"")
                        .nth(1)
                        .and_then(|s| s.split('\"').next())
                        .unwrap(),
                )
                .as_str(),
            &packet(
                r#"<xtce:ParameterRefEntry parameterRef="n"/>
                   <xtce:ParameterRefEntry parameterRef="p"/>
                   <xtce:ParameterRefEntry parameterRef="ok"/>"#,
            ),
        );
        let e = err_of(&text);
        assert!(e.contains(want), "want {want} in: {e}");
    }
}

#[test]
fn capless_dynamic_array_last_entry_skips() {
    // A dynamic array without `FlightZen:cap` as the last entry: the
    // member drops with a note, the packet imports.
    let text = tm_doc(
        r#"<xtce:ArrayParameterType name="dyn" arrayTypeRef="u8t" numberOfDimensions="1">
           <xtce:DimensionList><xtce:Dimension>
           <xtce:StartingIndex><xtce:FixedValue>0</xtce:FixedValue></xtce:StartingIndex>
           <xtce:EndingIndex><xtce:DynamicValue><xtce:ParameterInstanceRef parameterRef="n"/><xtce:LinearAdjustment slope="1" intercept="-1"/></xtce:DynamicValue></xtce:EndingIndex>
           </xtce:Dimension></xtce:DimensionList></xtce:ArrayParameterType>"#,
        r#"<xtce:Parameter name="n" parameterTypeRef="u8t"/>
           <xtce:Parameter name="payload" parameterTypeRef="dyn"/>"#,
        &packet(
            r#"<xtce:ParameterRefEntry parameterRef="n"/>
               <xtce:ArrayParameterRefEntry parameterRef="payload"/>"#,
        ),
    );
    let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
    assert!(has(&r.notes, "needs FlightZen:cap"), "{:?}", r.notes);
}

#[test]
fn dropped_details_report_and_survive() {
    let cases: &[(&str, &str)] = &[
        // (parameter type, want)
        (
            r#"<xtce:IntegerParameterType name="t0" signed="false" sizeInBits="8">
               <xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"><xtce:DefaultCalibrator>
               <xtce:PolynomialCalibrator><xtce:Term coefficient="2" exponent="0.5"/></xtce:PolynomialCalibrator>
               </xtce:DefaultCalibrator></xtce:IntegerDataEncoding></xtce:IntegerParameterType>"#,
            "polynomial exponent 0.5 unsupported; calibration dropped",
        ),
        (
            r#"<xtce:IntegerParameterType name="t0" signed="false" sizeInBits="8">
               <xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"><xtce:DefaultCalibrator>
               <xtce:MathOperationCalibrator/></xtce:DefaultCalibrator>
               </xtce:IntegerDataEncoding></xtce:IntegerParameterType>"#,
            "calibrator kind not supported; calibration dropped",
        ),
        (
            r#"<xtce:IntegerParameterType name="t0" signed="false" sizeInBits="8">
               <xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"><xtce:DefaultCalibrator>
               <xtce:SplineCalibrator order="2"><xtce:SplinePoint raw="0" calibrated="0"/><xtce:SplinePoint raw="1" calibrated="1"/></xtce:SplineCalibrator>
               </xtce:DefaultCalibrator></xtce:IntegerDataEncoding></xtce:IntegerParameterType>"#,
            "spline of order 2",
        ),
        (
            r#"<xtce:IntegerParameterType name="t0" signed="false" sizeInBits="8">
               <xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned">
               <xtce:ContextCalibratorList><xtce:ContextCalibrator><xtce:Calibrator><xtce:PolynomialCalibrator><xtce:Term coefficient="1" exponent="0"/></xtce:PolynomialCalibrator></xtce:Calibrator></xtce:ContextCalibrator></xtce:ContextCalibratorList>
               <xtce:DefaultCalibrator><xtce:PolynomialCalibrator><xtce:Term coefficient="1" exponent="0"/></xtce:PolynomialCalibrator></xtce:DefaultCalibrator>
               </xtce:IntegerDataEncoding></xtce:IntegerParameterType>"#,
            "context calibrators ignored; default calibrator used",
        ),
        (
            r#"<xtce:IntegerParameterType name="t0" signed="false" sizeInBits="8">
               <xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"/>
               <xtce:ContextAlarmList><xtce:ContextAlarm><xtce:Alarm/></xtce:ContextAlarm></xtce:ContextAlarmList>
               </xtce:IntegerParameterType>"#,
            "context alarms ignored",
        ),
        (
            r#"<xtce:IntegerParameterType name="t0" signed="false" sizeInBits="8">
               <xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"/>
               <xtce:DefaultAlarm><xtce:StaticAlarmRanges><xtce:WarningRange minInclusive="5"/></xtce:StaticAlarmRanges></xtce:DefaultAlarm>
               </xtce:IntegerParameterType>"#,
            "one-sided WarningRange ignored",
        ),
        (
            r#"<xtce:EnumeratedParameterType name="t0"><xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"/>
               <xtce:EnumerationList><xtce:Enumeration value="0" maxValue="3" label="LOW"/></xtce:EnumerationList>
               </xtce:EnumeratedParameterType>"#,
            "enumeration ranges (maxValue) imported as single values",
        ),
        (
            r#"<xtce:EnumeratedParameterType name="t0"><xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"/>
               <xtce:EnumerationList><xtce:Enumeration value="x" label="BAD"/></xtce:EnumerationList>
               </xtce:EnumeratedParameterType>"#,
            "is not an integer; ignored",
        ),
        (
            r#"<xtce:EnumeratedParameterType name="t0"><xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"/>
               <xtce:EnumerationList><xtce:Enumeration label="NOVAL"/></xtce:EnumerationList>
               </xtce:EnumeratedParameterType>"#,
            "enumeration entry without value/label ignored",
        ),
    ];
    for (ty, want) in cases {
        let text = tm_doc(
            ty,
            r#"<xtce:Parameter name="p" parameterTypeRef="t0"/>"#,
            &packet(r#"<xtce:ParameterRefEntry parameterRef="p"/>"#),
        );
        let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
        assert!(has(&r.notes, want), "want {want} in {:?}", r.notes);
        // The member survives — only the detail dropped.
        let d = &r.dictionary;
        let pkt = d.packets.iter().find(|p| p.name == "P").expect("packet");
        assert_eq!(pkt.fields.len(), 1, "{want}");
    }
}

#[test]
fn malformed_flightzen_ancillaries_note_not_fail() {
    // Hand-edited ancillary data that doesn't parse drops with a note —
    // an ancillary is advisory, its contents are still checked.
    let text = tm_doc(
        r#"<xtce:IntegerParameterType name="u8c" signed="false" sizeInBits="8">
           <xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"/>
           <xtce:AncillaryDataSet><xtce:AncillaryData name="FlightZen:enum">no tab here</xtce:AncillaryData></xtce:AncillaryDataSet>
           </xtce:IntegerParameterType>"#,
        r#"<xtce:Parameter name="p" parameterTypeRef="u8c">
           <xtce:AncillaryDataSet><xtce:AncillaryData name="FlightZen:if">garbage((</xtce:AncillaryData></xtce:AncillaryDataSet>
           </xtce:Parameter>
           <xtce:Parameter name="p2" parameterTypeRef="u8c">
           <xtce:AncillaryDataSet><xtce:AncillaryData name="FlightZen:expr">m **</xtce:AncillaryData></xtce:AncillaryDataSet>
           </xtce:Parameter>
           <xtce:Parameter name="p3" parameterTypeRef="u8c">
           <xtce:AncillaryDataSet><xtce:AncillaryData name="FlightZen:cap">x</xtce:AncillaryData></xtce:AncillaryDataSet>
           </xtce:Parameter>"#,
        &packet(
            r#"<xtce:ParameterRefEntry parameterRef="p"/>
               <xtce:ParameterRefEntry parameterRef="p2"/>
               <xtce:ParameterRefEntry parameterRef="p3"/>"#,
        )
        .replace(
            "</xtce:EntryList>",
            "</xtce:EntryList><xtce:AncillaryDataSet><xtce:AncillaryData name=\"FlightZen:derived\">9\tghost</xtce:AncillaryData></xtce:AncillaryDataSet>",
        ),
    );
    let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
    assert!(
        has(&r.notes, "FlightZen:enum line ignored"),
        "{:?}",
        r.notes
    );
    assert!(has(&r.notes, "FlightZen:derived"), "{:?}", r.notes);
    assert!(has(&r.notes, "malformed `FlightZen:if`"), "{:?}", r.notes);
    assert!(has(&r.notes, "malformed `FlightZen:expr`"), "{:?}", r.notes);
    assert!(has(&r.notes, "malformed `FlightZen:cap`"), "{:?}", r.notes);
    // The packet still imports — the dropped ancillaries changed detail,
    // not layout.
    assert_eq!(r.dictionary.packets[0].fields.len(), 3);
}

#[test]
fn containers_and_restrictions() {
    // A container with no APID restriction is skipped with a note.
    let text = tm_doc(
        "",
        r#"<xtce:Parameter name="a" parameterTypeRef="u8t"/>"#,
        r#"<xtce:SequenceContainer name="Free"><xtce:EntryList>
           <xtce:ParameterRefEntry parameterRef="a"/></xtce:EntryList>
           </xtce:SequenceContainer>"#,
    );
    let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
    assert!(
        has(&r.notes, "has no APID restriction; skipped"),
        "{:?}",
        r.notes
    );

    // A restriction on a parameter that is not a data field drops —
    // it does not silently become `id`.
    let text = tm_doc(
        "",
        r#"<xtce:Parameter name="a" parameterTypeRef="u8t"/>
           <xtce:Parameter name="ghost" parameterTypeRef="u8t"/>"#,
        &packet(r#"<xtce:ParameterRefEntry parameterRef="a"/>"#).replace(
            r#"<xtce:Comparison parameterRef="ccsds_apid" value="96"/>"#,
            r#"<xtce:Comparison parameterRef="ccsds_apid" value="96"/><xtce:Comparison parameterRef="ghost" value="7"/>"#,
        ),
    );
    let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
    assert!(
        has(&r.notes, "restriction `ghost == 7` dropped"),
        "{:?}",
        r.notes
    );

    // A name defined in two space systems: the first wins, a note says so.
    let text = tm_doc(
        "",
        r#"<xtce:Parameter name="a" parameterTypeRef="u8t"/>"#,
        &packet(r#"<xtce:ParameterRefEntry parameterRef="a"/>"#),
    )
    .replace(
        "</xtce:SpaceSystem>",
        r#"<xtce:SpaceSystemList><xtce:SpaceSystem name="Inner"><xtce:TelemetryMetaData><xtce:ParameterSet>
           <xtce:Parameter name="a" parameterTypeRef="u8t"/></xtce:ParameterSet></xtce:TelemetryMetaData></xtce:SpaceSystem></xtce:SpaceSystemList>
           </xtce:SpaceSystem>"#,
    );
    let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
    assert!(
        has(
            &r.notes,
            "is defined in more than one SpaceSystem; the first is used"
        ),
        "{:?}",
        r.notes
    );
}

#[test]
fn pus_header_hints() {
    // A secondary-header-shaped base with service/subservice
    // restrictions, imported without a time code: a note asks for it.
    let mid = r#"<xtce:SequenceContainer name="MID"><xtce:EntryList>
      <xtce:ParameterRefEntry parameterRef="svc"><xtce:LocationInContainerInBits referenceLocation="containerStart"><xtce:FixedValue>56</xtce:FixedValue></xtce:LocationInContainerInBits></xtce:ParameterRefEntry>
      <xtce:ParameterRefEntry parameterRef="sub"><xtce:LocationInContainerInBits referenceLocation="containerStart"><xtce:FixedValue>64</xtce:FixedValue></xtce:LocationInContainerInBits></xtce:ParameterRefEntry>
    </xtce:EntryList>
    <xtce:BaseContainer containerRef="CCSDS"><xtce:RestrictionCriteria>
      <xtce:ComparisonList><xtce:Comparison parameterRef="ccsds_apid" value="96"/></xtce:ComparisonList>
    </xtce:RestrictionCriteria></xtce:BaseContainer></xtce:SequenceContainer>
    <xtce:SequenceContainer name="P"><xtce:EntryList>
      <xtce:ParameterRefEntry parameterRef="a"/>
    </xtce:EntryList>
    <xtce:BaseContainer containerRef="MID"><xtce:RestrictionCriteria>
      <xtce:ComparisonList><xtce:Comparison parameterRef="svc" value="8"/><xtce:Comparison parameterRef="sub" value="1"/></xtce:ComparisonList>
    </xtce:RestrictionCriteria></xtce:BaseContainer></xtce:SequenceContainer>"#;
    let text = tm_doc(
        "",
        r#"<xtce:Parameter name="svc" parameterTypeRef="u8t"/>
           <xtce:Parameter name="sub" parameterTypeRef="u8t"/>
           <xtce:Parameter name="a" parameterTypeRef="u8t"/>"#,
        mid,
    );
    let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
    assert!(
        has(&r.notes, "looks like a PUS-C TM header"),
        "{:?}",
        r.notes
    );
}

#[test]
fn hard_errors_fail_the_import() {
    // Anything that would change the layout if guessed is fatal, not a note.
    let ghost_param = tm_doc(
        "",
        r#"<xtce:Parameter name="a" parameterTypeRef="u8t"/>"#,
        &packet(r#"<xtce:ParameterRefEntry parameterRef="ghost"/>"#),
    );
    assert!(err_of(&ghost_param).contains("parameter `ghost` not found"));

    let bad_entry = tm_doc(
        "",
        r#"<xtce:Parameter name="a" parameterTypeRef="u8t"/>"#,
        &packet(r#"<xtce:StreamSegmentEntry streamRef="s"/>"#),
    );
    assert!(err_of(&bad_entry).contains("`StreamSegmentEntry` entries are not supported"));

    let fixed_val = tm_doc(
        "",
        r#"<xtce:Parameter name="a" parameterTypeRef="u8t"/>"#,
        &packet(r#"<xtce:FixedValueEntry name="fill" sizeInBits="8"/>"#),
    );
    assert!(err_of(&fixed_val).contains("`FixedValueEntry` entries are not supported"));

    let bad_loc = tm_doc(
        "",
        r#"<xtce:Parameter name="a" parameterTypeRef="u8t"/>"#,
        &packet(
            r#"<xtce:ParameterRefEntry parameterRef="a"><xtce:LocationInContainerInBits referenceLocation="nextContainer"><xtce:FixedValue>8</xtce:FixedValue></xtce:LocationInContainerInBits></xtce:ParameterRefEntry>"#,
        ),
    );
    assert!(err_of(&bad_loc).contains("referenceLocation `nextContainer` is not supported"));

    let dyn_loc = tm_doc(
        "",
        r#"<xtce:Parameter name="a" parameterTypeRef="u8t"/>"#,
        &packet(
            r#"<xtce:ParameterRefEntry parameterRef="a"><xtce:LocationInContainerInBits><xtce:DynamicValue><xtce:ParameterInstanceRef parameterRef="a"/></xtce:DynamicValue></xtce:LocationInContainerInBits></xtce:ParameterRefEntry>"#,
        ),
    );
    assert!(err_of(&dyn_loc).contains("only fixed-value locations are supported"));

    let apid_big = tm_doc(
        "",
        r#"<xtce:Parameter name="a" parameterTypeRef="u8t"/>"#,
        &packet(r#"<xtce:ParameterRefEntry parameterRef="a"/>"#)
            .replace("value=\"96\"", "value=\"3000\""),
    );
    assert!(err_of(&apid_big).contains("APID 3000 out of range"));

    let cycle = tm_doc(
        "",
        r#"<xtce:Parameter name="a" parameterTypeRef="u8t"/>"#,
        &packet(r#"<xtce:ParameterRefEntry parameterRef="a"/>"#)
            .replace("containerRef=\"CCSDS\"", "containerRef=\"P\""),
    );
    assert!(err_of(&cycle).contains("inheritance loops or is too deep"));

    // A conditional entry that is not last in its own container.
    let cond_mid = tm_doc(
        "",
        r#"<xtce:Parameter name="m" parameterTypeRef="u8t"/>
           <xtce:Parameter name="a" parameterTypeRef="u8t"/>
           <xtce:Parameter name="b" parameterTypeRef="u8t"/>"#,
        &packet(
            r#"<xtce:ParameterRefEntry parameterRef="m"/>
               <xtce:ParameterRefEntry parameterRef="a"><xtce:IncludeCondition><xtce:MatchCriteria><xtce:Comparison parameterRef="m" value="1"/></xtce:MatchCriteria></xtce:IncludeCondition></xtce:ParameterRefEntry>
               <xtce:ParameterRefEntry parameterRef="b"/>"#,
        ),
    );
    assert!(err_of(&cond_mid).contains("cannot be placed"));

    // …and one that is last in a base but gains entries in a derived container.
    let cond_base = tm_doc(
        "",
        r#"<xtce:Parameter name="m" parameterTypeRef="u8t"/>
           <xtce:Parameter name="a" parameterTypeRef="u8t"/>
           <xtce:Parameter name="b" parameterTypeRef="u8t"/>"#,
        r#"<xtce:SequenceContainer name="MID"><xtce:EntryList>
               <xtce:ParameterRefEntry parameterRef="a"><xtce:IncludeCondition><xtce:MatchCriteria><xtce:Comparison parameterRef="m" value="1"/></xtce:MatchCriteria></xtce:IncludeCondition></xtce:ParameterRefEntry>
               </xtce:EntryList></xtce:SequenceContainer>
               <xtce:SequenceContainer name="P"><xtce:EntryList>
               <xtce:ParameterRefEntry parameterRef="m"/>
               <xtce:ParameterRefEntry parameterRef="b"/>
               </xtce:EntryList>
               <xtce:BaseContainer containerRef="MID"><xtce:RestrictionCriteria>
               <xtce:ComparisonList><xtce:Comparison parameterRef="ccsds_apid" value="96"/></xtce:ComparisonList>
               </xtce:RestrictionCriteria></xtce:BaseContainer></xtce:SequenceContainer>"#,
    );
    assert!(err_of(&cond_base).contains("a conditional entry is not the last entry"));

    // Include conditions beyond a single raw-value comparison.
    for (cond, want) in [
        (
            r#"<xtce:Comparison parameterRef="m" value="1" useCalibratedValue="true"/>"#,
            "calibrated include conditions are not supported",
        ),
        (
            r#"<xtce:ComparisonList><xtce:Comparison parameterRef="m" value="1"/><xtce:Comparison parameterRef="m" value="2"/></xtce:ComparisonList>"#,
            "only a single `Comparison` include condition is supported",
        ),
        (
            r#"<xtce:BooleanExpression/>"#,
            "only a single `Comparison` include condition is supported",
        ),
        (
            r#"<xtce:Comparison parameterRef="m" value="1" comparisonOperator="shift"/>"#,
            "include condition operator `shift` is not supported",
        ),
    ] {
        let text = tm_doc(
            "",
            r#"<xtce:Parameter name="m" parameterTypeRef="u8t"/>
               <xtce:Parameter name="a" parameterTypeRef="u8t"/>"#,
            &packet(&format!(
                r#"<xtce:ParameterRefEntry parameterRef="m"/>
                   <xtce:ParameterRefEntry parameterRef="a"><xtce:IncludeCondition><xtce:MatchCriteria>{cond}</xtce:MatchCriteria></xtce:IncludeCondition></xtce:ParameterRefEntry>"#
            )),
        );
        assert!(err_of(&text).contains(want), "want {want}");
    }

    // An entry after a dynamic member cannot be placed.
    let dyn_mid = tm_doc(
        r#"<xtce:ArrayParameterType name="dyn" arrayTypeRef="u8t" numberOfDimensions="1">
           <xtce:DimensionList><xtce:Dimension>
           <xtce:StartingIndex><xtce:FixedValue>0</xtce:FixedValue></xtce:StartingIndex>
           <xtce:EndingIndex><xtce:DynamicValue><xtce:ParameterInstanceRef parameterRef="n"/><xtce:LinearAdjustment slope="1" intercept="-1"/></xtce:DynamicValue></xtce:EndingIndex>
           </xtce:Dimension></xtce:DimensionList></xtce:ArrayParameterType>"#,
        r#"<xtce:Parameter name="n" parameterTypeRef="u8t"/>
           <xtce:Parameter name="payload" parameterTypeRef="dyn"/>
           <xtce:Parameter name="after" parameterTypeRef="u8t"/>"#,
        &packet(
            r#"<xtce:ParameterRefEntry parameterRef="n"/>
               <xtce:ArrayParameterRefEntry parameterRef="payload"/>
               <xtce:ParameterRefEntry parameterRef="after"/>"#,
        ),
    );
    assert!(err_of(&dyn_mid).contains("cannot be placed"));
}

#[test]
fn command_side_boundary() {
    // A command with no APID assignment is skipped with a note.
    let text = tc_doc(
        "",
        r#"<xtce:Argument name="x" argumentTypeRef="u8a"/>"#,
        "",
        r#"<xtce:ArgumentRefEntry argumentRef="x"/>"#,
    )
    .replace(
        r#"<xtce:ArgumentAssignment argumentName="h_apid" argumentValue="96"/>"#,
        "",
    );
    let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
    assert!(
        has(&r.notes, "has no APID assignment; skipped"),
        "{:?}",
        r.notes
    );

    // A non-numeric assignment is ignored with a note.
    let text = tc_doc(
        "",
        r#"<xtce:Argument name="x" argumentTypeRef="u8a"/>"#,
        r#"<xtce:ArgumentAssignment argumentName="x" argumentValue="abc"/>"#,
        r#"<xtce:ArgumentRefEntry argumentRef="x"/>"#,
    );
    let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
    assert!(has(&r.notes, "is not numeric; ignored"), "{:?}", r.notes);

    // A fixed-value entry in the command body is not modelled.
    let text = tc_doc(
        "",
        r#"<xtce:Argument name="x" argumentTypeRef="u8a"/>"#,
        "",
        r#"<xtce:ArgumentRefEntry argumentRef="x"/>
           <xtce:FixedValueEntry name="pad" sizeInBits="64" binaryValue="00"><xtce:LocationInContainerInBits referenceLocation="containerStart"><xtce:FixedValue>64</xtce:FixedValue></xtce:LocationInContainerInBits></xtce:FixedValueEntry>"#,
    );
    let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
    assert!(
        has(&r.notes, "is not modelled; set it by hand"),
        "{:?}",
        r.notes
    );

    // An undeclared argument entry is a hard error…
    let text = tc_doc(
        "",
        r#"<xtce:Argument name="x" argumentTypeRef="u8a"/>"#,
        "",
        r#"<xtce:ArgumentRefEntry argumentRef="y"/>"#,
    );
    assert!(err_of(&text).contains("argument `y` not declared"));

    // …as is a `ParameterRefEntry` inside a command container…
    let text = tc_doc(
        "",
        r#"<xtce:Argument name="x" argumentTypeRef="u8a"/>"#,
        "",
        r#"<xtce:ParameterRefEntry parameterRef="x"/>"#,
    );
    assert!(err_of(&text).contains("`ParameterRefEntry` entries are not supported"));

    // …a missing base meta-command…
    let text = tc_doc(
        "",
        r#"<xtce:Argument name="x" argumentTypeRef="u8a"/>"#,
        "",
        r#"<xtce:ArgumentRefEntry argumentRef="x"/>"#,
    )
    .replace("metaCommandRef=\"Base\"", "metaCommandRef=\"Z\"");
    assert!(err_of(&text).contains("base meta-command `Z` not found"));

    // …and a dynamic argument followed by another entry.
    let text = tc_doc(
        r#"<xtce:ArrayArgumentType name="dyna" arrayTypeRef="u8a" numberOfDimensions="1">
           <xtce:DimensionList><xtce:Dimension>
           <xtce:StartingIndex><xtce:FixedValue>0</xtce:FixedValue></xtce:StartingIndex>
           <xtce:EndingIndex><xtce:DynamicValue><xtce:ParameterInstanceRef parameterRef="n"/><xtce:LinearAdjustment slope="1" intercept="-1"/></xtce:DynamicValue></xtce:EndingIndex>
           </xtce:Dimension></xtce:DimensionList></xtce:ArrayArgumentType>"#,
        r#"<xtce:Argument name="n" argumentTypeRef="u8a"/>
           <xtce:Argument name="payload" argumentTypeRef="dyna">
           <xtce:AncillaryDataSet><xtce:AncillaryData name="FlightZen:cap">8</xtce:AncillaryData></xtce:AncillaryDataSet>
           </xtce:Argument>
           <xtce:Argument name="after" argumentTypeRef="u8a"/>"#,
        "",
        r#"<xtce:ArgumentRefEntry argumentRef="n"/>
           <xtce:ArrayArgumentRefEntry argumentRef="payload"/>
           <xtce:ArgumentRefEntry argumentRef="after"/>"#,
    );
    assert!(err_of(&text).contains("cannot be placed"));

    // A capless dynamic argument last skips with a note instead.
    let text = tc_doc(
        r#"<xtce:ArrayArgumentType name="dyna" arrayTypeRef="u8a" numberOfDimensions="1">
           <xtce:DimensionList><xtce:Dimension>
           <xtce:StartingIndex><xtce:FixedValue>0</xtce:FixedValue></xtce:StartingIndex>
           <xtce:EndingIndex><xtce:DynamicValue><xtce:ParameterInstanceRef parameterRef="n"/><xtce:LinearAdjustment slope="1" intercept="-1"/></xtce:DynamicValue></xtce:EndingIndex>
           </xtce:Dimension></xtce:DimensionList></xtce:ArrayArgumentType>"#,
        r#"<xtce:Argument name="n" argumentTypeRef="u8a"/>
           <xtce:Argument name="payload" argumentTypeRef="dyna"/>"#,
        "",
        r#"<xtce:ArgumentRefEntry argumentRef="n"/>
           <xtce:ArrayArgumentRefEntry argumentRef="payload"/>"#,
    );
    let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
    assert!(has(&r.notes, "needs FlightZen:cap"), "{:?}", r.notes);

    // A conditional argument that is not last.
    let text = tc_doc(
        "",
        r#"<xtce:Argument name="m" argumentTypeRef="u8a"/>
           <xtce:Argument name="a" argumentTypeRef="u8a"/>
           <xtce:Argument name="b" argumentTypeRef="u8a"/>"#,
        "",
        r#"<xtce:ArgumentRefEntry argumentRef="m"/>
           <xtce:ArgumentRefEntry argumentRef="a"><xtce:IncludeCondition><xtce:MatchCriteria>
           <xtce:Comparison comparisonOperator="==" value="1"><xtce:ArgumentInstanceRef argumentRef="m"/></xtce:Comparison>
           </xtce:MatchCriteria></xtce:IncludeCondition></xtce:ArgumentRefEntry>
           <xtce:ArgumentRefEntry argumentRef="b"/>"#,
    );
    let e = err_of(&text);
    assert!(
        e.contains("cannot be placed") || e.contains("not the last entry"),
        "{e}"
    );

    // A secondary-header-shaped command base that is not the PUS-C size:
    // kept as arguments with a note. Needs the canonical CCSDS layout —
    // an 11-bit APID argument at bit 5 — for the header detector to run.
    let text = r#"<xtce:SpaceSystem xmlns:xtce="http://www.omg.org/spec/XTCE/20180204" name="B">
<xtce:CommandMetaData>
<xtce:ArgumentTypeSet>
  <xtce:IntegerArgumentType name="a3" signed="false"><xtce:IntegerDataEncoding sizeInBits="3"/></xtce:IntegerArgumentType>
  <xtce:IntegerArgumentType name="a1" signed="false"><xtce:IntegerDataEncoding sizeInBits="1"/></xtce:IntegerArgumentType>
  <xtce:IntegerArgumentType name="a11" signed="false"><xtce:IntegerDataEncoding sizeInBits="11"/></xtce:IntegerArgumentType>
  <xtce:IntegerArgumentType name="a2" signed="false"><xtce:IntegerDataEncoding sizeInBits="2"/></xtce:IntegerArgumentType>
  <xtce:IntegerArgumentType name="a14" signed="false"><xtce:IntegerDataEncoding sizeInBits="14"/></xtce:IntegerArgumentType>
  <xtce:IntegerArgumentType name="a16" signed="false"><xtce:IntegerDataEncoding sizeInBits="16"/></xtce:IntegerArgumentType>
  <xtce:IntegerArgumentType name="u8a" signed="false" sizeInBits="8"><xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"/></xtce:IntegerArgumentType>
</xtce:ArgumentTypeSet>
<xtce:MetaCommandSet>
  <xtce:MetaCommand name="Base" abstract="true">
    <xtce:ArgumentList>
      <xtce:Argument name="ccsds_version" argumentTypeRef="a3"/>
      <xtce:Argument name="ccsds_type" argumentTypeRef="a1"/>
      <xtce:Argument name="ccsds_sec_hdr_flag" argumentTypeRef="a1"/>
      <xtce:Argument name="ccsds_apid" argumentTypeRef="a11"/>
      <xtce:Argument name="ccsds_seq_flags" argumentTypeRef="a2"/>
      <xtce:Argument name="ccsds_seq_count" argumentTypeRef="a14"/>
      <xtce:Argument name="ccsds_length" argumentTypeRef="a16"/>
      <xtce:Argument name="svc" argumentTypeRef="u8a"/>
      <xtce:Argument name="sub" argumentTypeRef="u8a"/>
    </xtce:ArgumentList>
    <xtce:CommandContainer name="BC"><xtce:EntryList>
      <xtce:ArgumentRefEntry argumentRef="ccsds_version"/>
      <xtce:ArgumentRefEntry argumentRef="ccsds_type"/>
      <xtce:ArgumentRefEntry argumentRef="ccsds_sec_hdr_flag"/>
      <xtce:ArgumentRefEntry argumentRef="ccsds_apid"/>
      <xtce:ArgumentRefEntry argumentRef="ccsds_seq_flags"/>
      <xtce:ArgumentRefEntry argumentRef="ccsds_seq_count"/>
      <xtce:ArgumentRefEntry argumentRef="ccsds_length"/>
      <xtce:ArgumentRefEntry argumentRef="svc"><xtce:LocationInContainerInBits referenceLocation="containerStart"><xtce:FixedValue>56</xtce:FixedValue></xtce:LocationInContainerInBits></xtce:ArgumentRefEntry>
      <xtce:ArgumentRefEntry argumentRef="sub"><xtce:LocationInContainerInBits referenceLocation="containerStart"><xtce:FixedValue>64</xtce:FixedValue></xtce:LocationInContainerInBits></xtce:ArgumentRefEntry>
    </xtce:EntryList></xtce:CommandContainer>
  </xtce:MetaCommand>
  <xtce:MetaCommand name="C">
    <xtce:ArgumentList><xtce:Argument name="x" argumentTypeRef="u8a"/></xtce:ArgumentList>
    <xtce:BaseMetaCommand metaCommandRef="Base"><xtce:ArgumentAssignmentList>
      <xtce:ArgumentAssignment argumentName="ccsds_apid" argumentValue="96"/>
      <xtce:ArgumentAssignment argumentName="svc" argumentValue="8"/>
      <xtce:ArgumentAssignment argumentName="sub" argumentValue="1"/>
    </xtce:ArgumentAssignmentList></xtce:BaseMetaCommand>
    <xtce:CommandContainer name="CC"><xtce:EntryList>
      <xtce:ArgumentRefEntry argumentRef="x"/>
    </xtce:EntryList></xtce:CommandContainer>
  </xtce:MetaCommand>
</xtce:MetaCommandSet>
</xtce:CommandMetaData>
</xtce:SpaceSystem>"#.to_string();
    let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
    assert!(has(&r.notes, "kept as arguments"), "{:?}", r.notes);
}

#[test]
fn covered_surface_imports_clean() {
    // The complement: a dictionary exercising the *covered* boundary
    // imports with no notes about dropped content.
    let text = tm_doc(
        r#"<xtce:IntegerParameterType name="t_int" signed="true" sizeInBits="16">
           <xtce:IntegerDataEncoding sizeInBits="16" encoding="twosComplement" byteOrder="leastSignificantByteFirst">
           <xtce:DefaultCalibrator><xtce:PolynomialCalibrator>
           <xtce:Term coefficient="1.5" exponent="1"/><xtce:Term coefficient="-10" exponent="0"/>
           </xtce:PolynomialCalibrator></xtce:DefaultCalibrator></xtce:IntegerDataEncoding>
           <xtce:DefaultAlarm><xtce:StaticAlarmRanges>
           <xtce:WarningRange minInclusive="-100" maxInclusive="100"/>
           <xtce:CriticalRange minInclusive="-200" maxInclusive="200"/>
           </xtce:StaticAlarmRanges></xtce:DefaultAlarm>
           <xtce:ValidRangeSet><xtce:ValidRange minInclusive="-50" maxInclusive="50"/></xtce:ValidRangeSet>
           <xtce:UnitSet><xtce:Unit>degC</xtce:Unit></xtce:UnitSet>
           </xtce:IntegerParameterType>
           <xtce:FloatParameterType name="t_f" sizeInBits="32">
           <xtce:FloatDataEncoding sizeInBits="32" encoding="IEEE754_1985" byteOrder="mostSignificantByteFirst"/></xtce:FloatParameterType>
           <xtce:BooleanParameterType name="t_b"><xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"/></xtce:BooleanParameterType>
           <xtce:EnumeratedParameterType name="t_e">
           <xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"/>
           <xtce:EnumerationList><xtce:Enumeration value="0" label="OFF"/><xtce:Enumeration value="1" label="ON"/></xtce:EnumerationList>
           </xtce:EnumeratedParameterType>
           <xtce:StringParameterType name="t_s"><xtce:StringDataEncoding>
           <xtce:SizeInBits><xtce:Fixed><xtce:FixedValue>128</xtce:FixedValue></xtce:Fixed></xtce:SizeInBits>
           </xtce:StringDataEncoding></xtce:StringParameterType>
           <xtce:ArrayParameterType name="t_a" arrayTypeRef="t_f" numberOfDimensions="1">
           <xtce:DimensionList><xtce:Dimension>
           <xtce:StartingIndex><xtce:FixedValue>0</xtce:FixedValue></xtce:StartingIndex>
           <xtce:EndingIndex><xtce:FixedValue>3</xtce:FixedValue></xtce:EndingIndex>
           </xtce:Dimension></xtce:DimensionList></xtce:ArrayParameterType>"#,
        r#"<xtce:Parameter name="temp" parameterTypeRef="t_int"/>
           <xtce:Parameter name="volt" parameterTypeRef="t_f"/>
           <xtce:Parameter name="flag" parameterTypeRef="t_b"/>
           <xtce:Parameter name="mode" parameterTypeRef="t_e"/>
           <xtce:Parameter name="label" parameterTypeRef="t_s"/>
           <xtce:Parameter name="quat" parameterTypeRef="t_a"/>
           <xtce:Parameter name="last" parameterTypeRef="u8t"/>"#,
        &packet(
            r#"<xtce:ParameterRefEntry parameterRef="temp"/>
               <xtce:ParameterRefEntry parameterRef="volt"/>
               <xtce:ParameterRefEntry parameterRef="flag"/>
               <xtce:ParameterRefEntry parameterRef="mode"/>
               <xtce:ParameterRefEntry parameterRef="label"/>
               <xtce:ArrayParameterRefEntry parameterRef="quat"/>
               <xtce:ParameterRefEntry parameterRef="last"><xtce:IncludeCondition><xtce:MatchCriteria>
               <xtce:Comparison parameterRef="mode" value="1" comparisonOperator="=="/>
               </xtce:MatchCriteria></xtce:IncludeCondition></xtce:ParameterRefEntry>"#,
        ),
    );
    let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
    for n in &r.notes {
        assert!(
            !n.contains("skipped") && !n.contains("dropped") && !n.contains("ignored"),
            "covered surface should not drop anything: {n}"
        );
    }
    let d = dict::from_str(&flightzen_core::dict::to_string(&r.dictionary)).unwrap();
    assert_eq!(lint::error_count(&lint::lint(&d)), 0, "{:?}", r.notes);
    let pkt = d.packets.iter().find(|p| p.name == "P").unwrap();
    assert_eq!(pkt.fields.len(), 7);
    // The calibrated member carries its calibration, unit, limits and range.
    let temp = pkt.fields.iter().find(|f| f.name == "temp").unwrap();
    assert!(temp.calibration.is_some());
    assert_eq!(temp.unit.as_deref(), Some("degC"));
    assert!(temp.limits.is_some());
    // The conditional last entry imported its condition.
    let last = pkt.fields.iter().find(|f| f.name == "last").unwrap();
    assert!(last.if_.is_some());
}

/// One aggregate in each type set under the same `fz_Agg_*` name — the
/// shape our own export emits.
fn two_sided_doc(arg_members: &str) -> String {
    format!(
        r#"<xtce:SpaceSystem xmlns:xtce="http://www.omg.org/spec/XTCE/20180204" name="B">
<xtce:TelemetryMetaData>
<xtce:ParameterTypeSet>
  <xtce:IntegerParameterType name="fz_U3" signed="false"><xtce:IntegerDataEncoding sizeInBits="3"/></xtce:IntegerParameterType>
  <xtce:IntegerParameterType name="fz_U1" signed="false"><xtce:IntegerDataEncoding sizeInBits="1"/></xtce:IntegerParameterType>
  <xtce:IntegerParameterType name="fz_U11" signed="false"><xtce:IntegerDataEncoding sizeInBits="11"/></xtce:IntegerParameterType>
  <xtce:IntegerParameterType name="fz_U2" signed="false"><xtce:IntegerDataEncoding sizeInBits="2"/></xtce:IntegerParameterType>
  <xtce:IntegerParameterType name="fz_U14" signed="false"><xtce:IntegerDataEncoding sizeInBits="14"/></xtce:IntegerParameterType>
  <xtce:IntegerParameterType name="fz_U16" signed="false"><xtce:IntegerDataEncoding sizeInBits="16"/></xtce:IntegerParameterType>
  <xtce:IntegerParameterType name="i16t" signed="true" sizeInBits="16"><xtce:IntegerDataEncoding sizeInBits="16" encoding="twosComplement"/></xtce:IntegerParameterType>
  <xtce:AggregateParameterType name="fz_Agg_Vec3"><xtce:MemberList>
    <xtce:Member name="x" typeRef="i16t"/>
    <xtce:Member name="y" typeRef="i16t"/>
  </xtce:MemberList></xtce:AggregateParameterType>
</xtce:ParameterTypeSet>
<xtce:ParameterSet>
  <xtce:Parameter name="ccsds_version" parameterTypeRef="fz_U3"/>
  <xtce:Parameter name="ccsds_type" parameterTypeRef="fz_U1"/>
  <xtce:Parameter name="ccsds_sec_hdr_flag" parameterTypeRef="fz_U1"/>
  <xtce:Parameter name="ccsds_apid" parameterTypeRef="fz_U11"/>
  <xtce:Parameter name="ccsds_seq_flags" parameterTypeRef="fz_U2"/>
  <xtce:Parameter name="ccsds_seq_count" parameterTypeRef="fz_U14"/>
  <xtce:Parameter name="ccsds_length" parameterTypeRef="fz_U16"/>
  <xtce:Parameter name="pos" parameterTypeRef="fz_Agg_Vec3"/>
</xtce:ParameterSet>
<xtce:ContainerSet>
  <xtce:SequenceContainer name="CCSDS" abstract="true"><xtce:EntryList>
    <xtce:ParameterRefEntry parameterRef="ccsds_version"/>
    <xtce:ParameterRefEntry parameterRef="ccsds_type"/>
    <xtce:ParameterRefEntry parameterRef="ccsds_sec_hdr_flag"/>
    <xtce:ParameterRefEntry parameterRef="ccsds_apid"/>
    <xtce:ParameterRefEntry parameterRef="ccsds_seq_flags"/>
    <xtce:ParameterRefEntry parameterRef="ccsds_seq_count"/>
    <xtce:ParameterRefEntry parameterRef="ccsds_length"/>
  </xtce:EntryList></xtce:SequenceContainer>
  {packet}
</xtce:ContainerSet>
</xtce:TelemetryMetaData>
<xtce:CommandMetaData>
<xtce:ArgumentTypeSet>
  <xtce:IntegerArgumentType name="u8a" signed="false" sizeInBits="8"><xtce:IntegerDataEncoding sizeInBits="8" encoding="unsigned"/></xtce:IntegerArgumentType>
  <xtce:IntegerArgumentType name="i16a" signed="true" sizeInBits="16"><xtce:IntegerDataEncoding sizeInBits="16" encoding="twosComplement"/></xtce:IntegerArgumentType>
  <xtce:AggregateArgumentType name="fz_Agg_Vec3"><xtce:MemberList>
    {arg_members}
  </xtce:MemberList></xtce:AggregateArgumentType>
</xtce:ArgumentTypeSet>
<xtce:MetaCommandSet>
  <xtce:MetaCommand name="C">
    <xtce:ArgumentList><xtce:Argument name="target" argumentTypeRef="fz_Agg_Vec3"/></xtce:ArgumentList>
    <xtce:CommandContainer name="CC"><xtce:EntryList>
      <xtce:ArgumentRefEntry argumentRef="target"/>
    </xtce:EntryList></xtce:CommandContainer>
  </xtce:MetaCommand>
</xtce:MetaCommandSet>
</xtce:CommandMetaData>
</xtce:SpaceSystem>"#,
        packet = packet(r#"<xtce:ParameterRefEntry parameterRef="pos"/>"#)
    )
}

#[test]
fn identical_cross_side_aggregates_dedup_silently() {
    // Same name, same members (our own export emits `fz_Agg_*` on both
    // sides): unambiguous, so no note.
    let text = two_sided_doc(
        r#"<xtce:Member name="x" typeRef="i16a"/>
           <xtce:Member name="y" typeRef="i16a"/>"#,
    );
    let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
    assert!(
        !has(&r.notes, "more than one aggregate"),
        "identical aggregates should dedup silently: {:?}",
        r.notes
    );
    assert_eq!(r.dictionary.types.len(), 1);
    assert_eq!(r.dictionary.types[0].name, "Vec3");
    // A real conflict — different members under the shared name — keeps
    // the note.
    let text = two_sided_doc(r#"<xtce:Member name="x" typeRef="i16a"/>"#);
    let r = xtce::import(&text, xtce::XtceOptions::default()).unwrap();
    assert!(
        has(
            &r.notes,
            "type `Vec3` is defined by more than one aggregate"
        ),
        "{:?}",
        r.notes
    );
}
