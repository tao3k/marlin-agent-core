// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

use std::sync::Arc;

use super::{
    HelmAction, HelmOverlay, HelmSourceKind, Path, WorkspaceSearchIndex, helm_window_area,
    project_helm_ui_element, render_overlay_element, sample_theme, scheme_like_config, wrap_index,
};

#[test]
fn helm_tab_completion_table_completes_native_ascent_and_poo_relations() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("workspace root")
        .to_path_buf();
    let catalog = vec![
        marlin_agent_search_engine::SearchDslCompletionEntry {
            form: "(ascent-fragment ...)".into(),
            kind: marlin_agent_search_engine::SearchDslCompletionKind::Ascent,
            signature: "(ascent-fragment (relation answer ((path string?))) ...)".into(),
            language: "ascent".into(),
            doc: "Real :gerbil-ascent composable fragment".into(),
            insert_text: "(ascent-fragment (relation answer ((path string?))) ((answer path) <-- (file f \"rust\" path)))".into(),
        },
        marlin_agent_search_engine::SearchDslCompletionEntry {
            form: "rust_fn".into(),
            kind: marlin_agent_search_engine::SearchDslCompletionKind::Relation,
            signature: "(rust_fn c0 c1 c2 c3)".into(),
            language: "rust".into(),
            doc: "Rust function declaration".into(),
            insert_text: "(rust_fn c0 c1 c2 c3)".into(),
        },
    ];

    let mut overlay = HelmOverlay::open(
        Some("("),
        workspace_root,
        &[],
        scheme_like_config(),
        None,
        rt.handle(),
    )
    .with_completion_catalog(catalog);

    // Pressing TAB on `(` opens the structured TAB completion table instead of Action Transformer.
    overlay.toggle_tab_mode();
    assert!(overlay.completion_mode);
    assert!(!overlay.action_mode);
    assert_eq!(overlay.completion_entries.len(), 1);
    assert_eq!(overlay.completion_entries[0].form, "(ascent-fragment ...)");

    // Rendering displays the HELM-TAB badge and completion columns cleanly.
    let area = helm_window_area(ratatui::layout::Rect::new(0, 0, 120, 28)).expect("area");
    let element = project_helm_ui_element(&overlay, area);
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 28)).expect("terminal");
    terminal
        .draw(|frame| {
            render_overlay_element(frame, area, &element, &sample_theme());
        })
        .expect("draw");
    let screen: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert!(screen.contains("HELM-TAB"), "{screen}");
    assert!(screen.contains("ascent-fragment"), "{screen}");

    // Accepting inserts the selected template and stays inside Helm.
    let (should_close, action) = overlay.accept(false);
    assert!(!should_close);
    assert!(action.is_none());
    assert!(!overlay.completion_mode);
    assert!(overlay.input.starts_with("(ascent-fragment "));

    // Live token filtering matches POO-derived `rust_fn` relation.
    overlay.insert_text(" rust_");
    overlay.toggle_tab_mode();
    assert!(overlay.completion_mode);
    assert_eq!(overlay.completion_entries.len(), 1);
    assert_eq!(overlay.completion_entries[0].form, "rust_fn");
}

#[test]
fn helm_live_ascent_dsl_mode_projects_rows_ram_preview_repair_badge_and_citations() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let workspace = tempfile::tempdir().expect("temp workspace");
    std::fs::create_dir_all(workspace.path().join("src")).unwrap();
    std::fs::write(
        workspace.path().join("src/kernel.rs"),
        "// line 1 header\npub fn live_helm_dsl_kernel() -> usize { 99 }\n// line 3 footer\n",
    )
    .unwrap();

    let cfg = scheme_like_config();
    let raw_index = WorkspaceSearchIndex::build_with_config(workspace.path(), cfg.clone());
    let generation = raw_index.generation_digest().as_str().to_owned();
    let warm_index = wrap_index(raw_index);

    let mock_runner: marlin_agent_search_engine::SearchDslStructuredRunner =
        Arc::new(move |_idx, _query, _limit| {
            Ok(marlin_agent_search_engine::SearchDslStructuredResult {
                generation_digest: generation.clone(),
                elapsed_micros: 140,
                indexed_files: 1,
                matched_files: 1,
                mode: marlin_agent_search_engine::SearchDslExecutionMode::Ascent,
                relation: "answer".to_owned(),
                repairs: vec!["synthesize-head-relation".to_owned()],
                canonical_query: None,
                rows: vec![marlin_agent_search_engine::SearchDslStructuredRow {
                    cells: vec![
                        "src/kernel.rs".to_owned(),
                        "live_helm_dsl_kernel".to_owned(),
                        "2".to_owned(),
                    ],
                    display: "(src/kernel.rs live_helm_dsl_kernel 2)".to_owned(),
                    path: Some("src/kernel.rs".to_owned()),
                    line: Some(2),
                }],
                choice_worlds: Vec::new(),
                budget_exhausted: None,
                evidence_receipt: None,
                rendered_text: "mode: ascent\n".to_owned(),
            })
        });

    let mut overlay = HelmOverlay::open(
        None,
        workspace.path().to_path_buf(),
        &[],
        cfg,
        Some(warm_index),
        rt.handle(),
    )
    .with_dsl_runner(mock_runner);

    overlay.insert_text(
        "((answer path name line) <-- (file f \"rust\" path) (rust_fn _ f name line))",
    );
    assert_eq!(overlay.search_candidates.len(), 1);
    let cand = &overlay.search_candidates[0];
    assert_eq!(cand.source, HelmSourceKind::Dsl);
    assert_eq!(cand.citation.as_deref(), Some("@src/kernel.rs:2"));
    assert!(
        cand.context_lines
            .iter()
            .any(|ctx| ctx.text.contains("live_helm_dsl_kernel") && ctx.is_match),
        "expected RAM follow-preview lines for src/kernel.rs:2, got {:?}",
        cand.context_lines
    );

    // Render and verify HELM-DSL badge, Ascent / Dusa DSL source header, repair badge, and RAM preview.
    let area = helm_window_area(ratatui::layout::Rect::new(0, 0, 120, 28)).expect("area");
    let element = project_helm_ui_element(&overlay, area);
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 28)).expect("terminal");
    terminal
        .draw(|frame| {
            render_overlay_element(frame, area, &element, &sample_theme());
        })
        .expect("draw");
    let screen: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert!(screen.contains("HELM-DSL"), "{screen}");
    assert!(screen.contains("Ascent / Dusa DSL"), "{screen}");
    assert!(
        screen.contains("repaired[synthesize-head-relation]"),
        "{screen}"
    );
    assert!(screen.contains("live_helm_dsl_kernel"), "{screen}");

    // Multi-mark + Embark citation export works identically on DSL candidates.
    overlay.toggle_mark_and_advance();
    assert_eq!(overlay.marked_ids.len(), 1);
    let (should_close, action) = overlay.accept(true);
    assert!(should_close);
    assert_eq!(
        action,
        Some(HelmAction::InsertCitations("@src/kernel.rs:2".to_owned()))
    );

    // Main-thread AOT error delivery clears stale candidates and surfaces fail-closed diagnostic.
    let epoch = overlay.epoch;
    overlay.apply_dsl_result(
        epoch,
        Err("unknown :gerbil-ascent relation 'rust_function'; did you mean: rust_fn?".to_owned()),
    );
    assert!(overlay.search_candidates.is_empty());
    assert!(
        overlay
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("did you mean: rust_fn"))
    );
}

