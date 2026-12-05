// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for grouped-by-symbol collision rendering in `edb_bridge::render`.

use super::{
    is_collision_row_shape, is_impact_row_shape, render_grouped_collision_lines,
    render_grouped_impact_lines, split_identifier_stems,
};
use crate::SearchDslStructuredRow;

#[test]
fn grouped_collision_renderer_deduplicates_pairs_and_flags_high_cardinality() {
    let rows = vec![
        SearchDslStructuredRow {
            cells: vec![
                "new".to_owned(),
                "crates/a/src/lib.rs".to_owned(),
                "1".to_owned(),
                "crates/b/src/lib.rs".to_owned(),
                "2".to_owned(),
            ],
            display: String::new(),
            path: Some("crates/a/src/lib.rs".to_owned()),
            line: Some(1),
        },
        SearchDslStructuredRow {
            cells: vec![
                "Binding".to_owned(),
                "crates/a/src/lib.rs".to_owned(),
                "10".to_owned(),
                "crates/b/src/lib.rs".to_owned(),
                "20".to_owned(),
            ],
            display: String::new(),
            path: Some("crates/a/src/lib.rs".to_owned()),
            line: Some(10),
        },
        SearchDslStructuredRow {
            cells: vec![
                "Binding".to_owned(),
                "crates/a/src/lib.rs".to_owned(),
                "10".to_owned(),
                "crates/c/src/lib.rs".to_owned(),
                "30".to_owned(),
            ],
            display: String::new(),
            path: Some("crates/a/src/lib.rs".to_owned()),
            line: Some(10),
        },
    ];
    assert!(is_collision_row_shape(&rows));
    let rendered = render_grouped_collision_lines(&rows, None, 4096);
    assert_eq!(rendered.distinct_symbols, 2);
    assert_eq!(rendered.kind_summary, None);
    let lines = rendered.lines;
    assert_eq!(lines.len(), 2);
    assert!(
        lines[0].contains("- Binding [3 file(s)]:")
            && lines[0].contains("crates/a/src/lib.rs:L10")
            && lines[0].contains("crates/b/src/lib.rs:L20")
            && lines[0].contains("crates/c/src/lib.rs:L30")
            && lines[1].contains("- new [2 file(s)]:"),
        "expected domain symbol Binding to rank ahead of boilerplate new: {lines:?}"
    );

    let typed_rows = vec![
        SearchDslStructuredRow {
            cells: vec![
                "struct".to_owned(),
                "GitContext".to_owned(),
                "crates/a/src/repo.rs".to_owned(),
                "40".to_owned(),
                "crates/b/src/git.rs".to_owned(),
                "76".to_owned(),
            ],
            display: String::new(),
            path: Some("crates/a/src/repo.rs".to_owned()),
            line: Some(40),
        },
        SearchDslStructuredRow {
            cells: vec![
                "fn".to_owned(),
                "build_graph".to_owned(),
                "crates/a/src/g.rs".to_owned(),
                "12".to_owned(),
                "crates/b/src/g.rs".to_owned(),
                "25".to_owned(),
            ],
            display: String::new(),
            path: Some("crates/a/src/g.rs".to_owned()),
            line: Some(12),
        },
    ];
    assert!(is_collision_row_shape(&typed_rows));
    let typed = render_grouped_collision_lines(&typed_rows, None, 4096);
    assert_eq!(typed.distinct_symbols, 2);
    assert_eq!(typed.kind_summary.as_deref(), Some("fn=1, struct=1"));
    let typed_joined = typed.lines.join("");
    assert!(
        typed_joined.contains("[KIND: struct]")
            && typed_joined.contains("GitContext [2 file(s)]:")
            && typed_joined.contains("[KIND: fn]")
            && typed_joined.contains("build_graph [2 file(s)]:"),
        "expected multi-kind grouped collision sections: {typed_joined}"
    );
}

#[test]
fn grouped_collision_renderer_orders_rarest_kind_first_and_prevents_byte_budget_starvation() {
    let mut rows = Vec::new();
    for i in 0..20 {
        rows.push(SearchDslStructuredRow {
            cells: vec![
                "fn".to_owned(),
                format!("domain_handler_{i:02}"),
                format!("crates/very-long-crate-name-alpha/src/mod_{i:02}.rs"),
                (10 + i).to_string(),
                format!("crates/very-long-crate-name-beta/src/mod_{i:02}.rs"),
                (20 + i).to_string(),
            ],
            display: String::new(),
            path: None,
            line: None,
        });
    }
    for (name, p1, p2) in [
        (
            "RuntimeConfig",
            "crates/a/src/cfg.rs",
            "crates/b/src/cfg.rs",
        ),
        (
            "SessionState",
            "crates/a/src/sess.rs",
            "crates/b/src/sess.rs",
        ),
    ] {
        rows.push(SearchDslStructuredRow {
            cells: vec![
                "struct".to_owned(),
                name.to_owned(),
                p1.to_owned(),
                "12".to_owned(),
                p2.to_owned(),
                "24".to_owned(),
            ],
            display: String::new(),
            path: None,
            line: None,
        });
    }

    let rendered = render_grouped_collision_lines(&rows, None, 640);
    assert_eq!(rendered.distinct_symbols, 22);
    assert_eq!(rendered.kind_summary.as_deref(), Some("struct=2, fn=20"));
    let joined = rendered.lines.join("");
    let struct_pos = joined.find("[KIND: struct]").expect("struct section");
    let fn_pos = joined.find("[KIND: fn]").expect("fn section");
    assert!(
        struct_pos < fn_pos,
        "scarce struct collisions must render before high-volume fn collisions: {joined}"
    );
    assert!(
        joined.contains("RuntimeConfig [2 file(s)]:")
            && joined.contains("SessionState [2 file(s)]:")
            && joined.contains("domain_handler_00 [2 file(s)]:"),
        "both struct symbols and fair fn share must survive tight byte budget: {joined}"
    );
}

#[test]
fn grouped_impact_renderer_orders_prod_before_test_and_summarizes_roles() {
    let rows = vec![
        SearchDslStructuredRow {
            cells: vec![
                "ref".to_owned(),
                "test".to_owned(),
                "SearchReq".to_owned(),
                "crates/a/tests/t.rs".to_owned(),
                "44".to_owned(),
            ],
            display: String::new(),
            path: Some("crates/a/tests/t.rs".to_owned()),
            line: Some(44),
        },
        SearchDslStructuredRow {
            cells: vec![
                "def".to_owned(),
                "prod".to_owned(),
                "SearchReq".to_owned(),
                "crates/a/src/types.rs".to_owned(),
                "12".to_owned(),
            ],
            display: String::new(),
            path: Some("crates/a/src/types.rs".to_owned()),
            line: Some(12),
        },
        SearchDslStructuredRow {
            cells: vec![
                "caller".to_owned(),
                "prod".to_owned(),
                "run_search".to_owned(),
                "crates/a/src/runner.rs".to_owned(),
                "88".to_owned(),
            ],
            display: String::new(),
            path: Some("crates/a/src/runner.rs".to_owned()),
            line: Some(88),
        },
    ];
    assert!(is_impact_row_shape(&rows));
    let rendered = render_grouped_impact_lines(&rows, None, 4096);
    assert_eq!(
        rendered.summary,
        "prod(2: def=1, caller=1) | test(1: ref=1)\naffected_layers: crates/a(2)"
    );
    assert_eq!(
        rendered.next_reads.as_deref(),
        Some("(read-file \"crates/a/src/types.rs\" signature-only?: #t)"),
        "next_reads must pick the highest-priority prod file (def before caller) per affected layer"
    );
    let joined = rendered.lines.join("");
    let prod_pos = joined.find("[PROD]").expect("PROD section");
    let test_pos = joined.find("[TEST]").expect("TEST section");
    assert!(
        prod_pos < test_pos,
        "PROD must appear before TEST: {joined}"
    );
    assert!(
        joined.contains("crates/a/src/types.rs: def[SearchReq@L12]")
            && joined.contains("crates/a/src/runner.rs: caller[run_search@L88]")
            && joined.contains("crates/a/tests/t.rs: ref[L44]"),
        "unexpected grouped impact body: {joined}"
    );
}

#[test]
fn identifier_stem_splitter_handles_pascal_snake_and_kebab_cases() {
    assert_eq!(
        split_identifier_stems("AlphaBetaGamma"),
        vec!["Alpha", "Beta", "Gamma"]
    );
    assert_eq!(
        split_identifier_stems("delta_epsilon_zeta"),
        vec!["delta", "epsilon", "zeta"]
    );
    assert_eq!(
        split_identifier_stems("read-only-gov"),
        vec!["read", "only", "gov"]
    );
}

#[test]
fn grouped_impact_renderer_follows_cross_language_ffi_boundaries_automatically() {
    use agent_semantic_search::{WorkspaceIndexConfig, WorkspaceSearchIndex};

    let dir = tempfile::tempdir().expect("tempdir");
    let bridge_dir = dir.path().join("crates/search-engine/src/edb_bridge");
    let cabi_dir = dir.path().join("scheme/c-abi");
    std::fs::create_dir_all(&bridge_dir).unwrap();
    std::fs::create_dir_all(&cabi_dir).unwrap();
    std::fs::write(
        bridge_dir.join("runner.rs"),
        "pub struct SearchReq;\npub fn invoke_bridge() {\n    let sym = \"marlin-search-dsl-eval-edb\";\n    let _ = sym;\n}\n",
    )
    .unwrap();
    std::fs::write(
        cabi_dir.join("search-dsl.ss"),
        "(def (marlin-search-dsl-eval-edb input)\n  (unless (= (vector-length input) 2)\n    (error \"bad arity\"))\n  input)\n(c-define (search-dsl-eval-edb root) (int64) int64\n  \"marlin_search_dsl_eval_edb\" \"extern\"\n  marlin-search-dsl-eval-edb)\n",
    )
    .unwrap();

    let index =
        WorkspaceSearchIndex::build_with_config(dir.path(), WorkspaceIndexConfig::default());
    let rows = vec![SearchDslStructuredRow {
        cells: vec![
            "def".to_owned(),
            "prod".to_owned(),
            "SearchReq".to_owned(),
            "crates/search-engine/src/edb_bridge/runner.rs".to_owned(),
            "1".to_owned(),
        ],
        display: String::new(),
        path: Some("crates/search-engine/src/edb_bridge/runner.rs".to_owned()),
        line: Some(1),
    }];
    let rendered = render_grouped_impact_lines(&rows, Some(&index), 8192);
    assert!(
        rendered.summary.contains("scheme/c-abi(1)"),
        "expected scheme/c-abi layer in affected_layers summary: {}",
        rendered.summary
    );
    let next_reads = rendered
        .next_reads
        .as_deref()
        .expect("next_reads checklist for multi-layer impact");
    assert!(
        next_reads.contains(
            "(read-file \"crates/search-engine/src/edb_bridge/runner.rs\" signature-only?: #t)"
        ) && next_reads.contains("(read-file \"scheme/c-abi/search-dsl.ss\" signature-only?: #t)"),
        "next_reads must include both Rust and auto-followed Scheme FFI layers: {next_reads}"
    );
    let joined = rendered.lines.join("");
    assert!(
        joined.contains("[CROSS-LANGUAGE FFI BOUNDARY]")
            && joined.contains("marlin-search-dsl-eval-edb (c-abi: marlin_search_dsl_eval_edb)")
            && joined.contains("scheme/c-abi/search-dsl.ss:L5 [def: L1]")
            && joined.contains("(def (marlin-search-dsl-eval-edb input)"),
        "expected auto-followed cross-language FFI section with inline Scheme def: {joined}"
    );
}

#[test]
fn ascent_text_renderer_prioritizes_prod_rows_and_emits_exact_truncation_recovery_hint() {
    use crate::edb_bridge::render::{AscentRenderInputs, render_ascent_search_text};
    use crate::edb_bridge::types::{SearchDslDecodeContext, SearchDslExecutionMode};
    use agent_semantic_search::{
        WorkspaceEdbPrefilter, WorkspaceIndexConfig, WorkspaceSearchIndex,
    };

    let dir = tempfile::tempdir().expect("tempdir");
    let index =
        WorkspaceSearchIndex::build_with_config(dir.path(), WorkspaceIndexConfig::default());
    let snapshot = index.project_prefiltered_edb(&WorkspaceEdbPrefilter {
        languages: &[],
        documents: &[],
        path_prefix: None,
        extension: None,
        required_tokens: &[],
        max_files: 8,
        max_facts: 64,
    });
    let rows = vec![
        SearchDslStructuredRow {
            cells: vec![
                "TestHelper".to_owned(),
                "fn".to_owned(),
                "crates/marlin-agent-stream/tests/stream_test.rs".to_owned(),
                "12".to_owned(),
            ],
            display: "TestHelper | fn | crates/marlin-agent-stream/tests/stream_test.rs:12"
                .to_owned(),
            path: Some("crates/marlin-agent-stream/tests/stream_test.rs".to_owned()),
            line: Some(12),
        },
        SearchDslStructuredRow {
            cells: vec![
                "ModelStreamingGateway".to_owned(),
                "trait".to_owned(),
                "crates/marlin-agent-stream/src/gateway.rs".to_owned(),
                "40".to_owned(),
            ],
            display: "ModelStreamingGateway | trait | crates/marlin-agent-stream/src/gateway.rs:40"
                .to_owned(),
            path: Some("crates/marlin-agent-stream/src/gateway.rs".to_owned()),
            line: Some(40),
        },
        SearchDslStructuredRow {
            cells: vec![
                "validate_stream_turn".to_owned(),
                "fn".to_owned(),
                "crates/marlin-agent-stream/src/gateway.rs".to_owned(),
                "88".to_owned(),
            ],
            display: "validate_stream_turn | fn | crates/marlin-agent-stream/src/gateway.rs:88"
                .to_owned(),
            path: Some("crates/marlin-agent-stream/src/gateway.rs".to_owned()),
            line: Some(88),
        },
    ];
    let rendered = render_ascent_search_text(AscentRenderInputs {
        snapshot: &snapshot,
        ctx: SearchDslDecodeContext {
            output_limit: 4096,
            index: None,
            prefilter: None,
        },
        mode: SearchDslExecutionMode::Ascent,
        relation: "answer",
        rows: &rows,
        total_results: 65,
        repairs: &[],
        canonical_query: None,
        explicit_context: None,
    });
    let prod_pos = rendered
        .find("ModelStreamingGateway")
        .expect("prod row present");
    let test_pos = rendered.find("TestHelper").expect("test row present");
    assert!(
        prod_pos < test_pos,
        "production rows must be ordered ahead of test rows in generic L1 output:\n{rendered}"
    );
    assert!(
        rendered.contains("exclude-tests?: #t")
            && rendered.contains("path-prefix: \"crates/marlin-agent-stream/\"")
            && rendered.contains("limit: 65")
            && rendered.contains(
                "(read-file \"crates/marlin-agent-stream/src/gateway.rs\" signature-only?: #t)"
            ),
        "truncation recovery hint must carry top prod crate prefix, exact limit: 65, and top prod read-file:\n{rendered}"
    );
}
