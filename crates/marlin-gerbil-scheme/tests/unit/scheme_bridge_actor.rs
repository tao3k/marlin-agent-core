// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use marlin_agent_app_server::{
    mygo_host::SchemeCommandResult, wire::marlin::projection::v1::GraphRecordView,
};
use marlin_gerbil_scheme::{
    GerbilSchemeValue,
    scheme_bridge_actor::{SchemeBridgeRecordRow, SchemeCommandResultRow},
};


#[test]
fn projects_typed_scheme_value_rows_into_graph_records() {
    let scheme_val = GerbilSchemeValue::vector([GerbilSchemeValue::vector([
        GerbilSchemeValue::text("doc:org:0"),
        GerbilSchemeValue::text("doc.block"),
        GerbilSchemeValue::text("Core Roadmap"),
        GerbilSchemeValue::text(""),
        GerbilSchemeValue::text("README.org"),
        GerbilSchemeValue::integer(1),
        GerbilSchemeValue::integer(3),
        GerbilSchemeValue::vector([
            GerbilSchemeValue::vector([
                GerbilSchemeValue::text("block_kind"),
                GerbilSchemeValue::text("heading"),
            ]),
            GerbilSchemeValue::vector([
                GerbilSchemeValue::text("todo"),
                GerbilSchemeValue::text("TODO"),
            ]),
        ]),
    ])]);

    let rows: Vec<SchemeBridgeRecordRow> = scheme_val
        .decode()
        .expect("GerbilSchemeValue::decode should project SchemeBridgeRecordRow");
    assert_eq!(rows.len(), 1);
    let rec = GraphRecordView::from(rows.into_iter().next().unwrap());
    assert_eq!(rec.record_id, "doc:org:0");
    assert_eq!(rec.kind, "doc.block");
    assert_eq!(rec.title, "Core Roadmap");
    assert_eq!(rec.source_path.as_deref(), Some("README.org"));
    assert_eq!(rec.start_line, Some(1));
    assert_eq!(rec.end_line, Some(3));
    assert_eq!(
        rec.facets.get("block_kind").map(String::as_str),
        Some("heading")
    );
    assert_eq!(rec.facets.get("todo").map(String::as_str), Some("TODO"));

    let cmd_val = GerbilSchemeValue::vector([
        GerbilSchemeValue::boolean(true),
        GerbilSchemeValue::text("Toggled checkbox"),
        GerbilSchemeValue::text("- [X] Done\n"),
        GerbilSchemeValue::text("README.org"),
    ]);
    let cmd_row: SchemeCommandResultRow = cmd_val
        .decode()
        .expect("GerbilSchemeValue::decode should project SchemeCommandResultRow");
    let cmd = SchemeCommandResult::from(cmd_row);
    assert!(cmd.ok);
    assert_eq!(cmd.updated_content.as_deref(), Some("- [X] Done\n"));
    assert_eq!(cmd.target_path.as_deref(), Some("README.org"));
}
