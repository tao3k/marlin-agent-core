// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Direct native Gerbil Scheme -> Rust C-ABI FFI projection for `marlin.ui.v1`
//! commands, dual keymap (`SPC` <-> `C-x`/`C-c`/`C-h`/`M-`), Magit transients,
//! Major/Minor/Polymode registries, and Consult virtual sources.
//!
//! All Gambit/Gerbil -> Rust decoding flows through the shared `scheme_types`
//! native projection bridge (`project_rooted_scheme_object::<T>`) — zero
//! hand-rolled `decode_string`/`decode_bool`/`decode_vector` boilerplate.

use std::collections::HashMap;

use gerbil_scheme::{GerbilRuntime, IdentifierKind, RootedSchemeObject};
use marlin_agent_app_server::wire::marlin::{
    projection::v1::{GraphRecordView, GraphVisibleSurface},
    ui::v1::{
        UiCommand, UiCommandArguments, UiElement, UiKeyBinding, UiKeyScope, UiSpan, UiTextNode,
        UiTone, UiTransient, UiTransientForeign, UiTransientHead, ui_element,
    },
};
use serde::Deserialize;

#[cfg(not(feature = "external-program"))]
use crate::scheme_types::{GerbilSchemeValue, project_rooted_scheme_object};

/// Native projection output decoded directly from Gerbil Scheme objects.
#[derive(Clone, Debug, Default)]
pub struct ProjectedSchemeUiSurface {
    pub commands: Vec<UiCommand>,
    pub keymap: Vec<UiKeyBinding>,
    pub transients: Vec<UiTransient>,
    pub mode_records: Vec<GraphRecordView>,
}

// --- Declarative Serde tuple projections matching Scheme native vectors ---

#[derive(Deserialize)]
struct SchemeCommandRow(String, String, String);

#[derive(Deserialize)]
struct SchemeKeyBindingRow(String, Vec<String>, String);

#[derive(Deserialize)]
struct SchemeTransientHeadRow(String, String, String, bool);

#[derive(Deserialize)]
struct SchemeTransientRow(String, String, Vec<SchemeTransientHeadRow>);

#[derive(Deserialize)]
struct SchemeSurfaceRoot(
    Vec<SchemeCommandRow>,
    Vec<SchemeKeyBindingRow>,
    Vec<SchemeTransientRow>,
);

#[derive(Deserialize)]
struct SchemeConsultSourceRow(String, String, String, String, i64, bool);

#[derive(Deserialize)]
struct SchemeModeBindRow(String, String, String, bool);

#[derive(Deserialize)]
struct SchemeMajorModeRow(
    String,
    String,
    String,
    bool,
    String,
    bool,
    Vec<SchemeModeBindRow>,
    Vec<String>,
    Vec<String>,
    Vec<String>,
);

#[derive(Deserialize)]
struct SchemeMinorModeRow(String, String, String, i64, Vec<SchemeModeBindRow>);

#[derive(Deserialize)]
struct SchemePolyRuleRow(String, String, String);

#[derive(Deserialize)]
struct SchemePolymodeRow(String, String, Vec<SchemePolyRuleRow>);

#[derive(Deserialize)]
struct SchemeBufferRuleRow(String, String, bool, String, String);

#[derive(Deserialize)]
struct SchemeModesRegistryRoot(
    Vec<SchemeMajorModeRow>,
    Vec<SchemeMinorModeRow>,
    Vec<SchemeMajorModeRow>,
    Vec<SchemePolymodeRow>,
    Vec<SchemeBufferRuleRow>,
);

fn hint_text(title: &str) -> UiElement {
    UiElement {
        node: Some(ui_element::Node::Text(UiTextNode {
            spans: vec![UiSpan {
                text: title.to_owned(),
                tone: UiTone::Accent as i32,
            }],
        })),
    }
}

fn format_mode_bindings(bindings: Vec<SchemeModeBindRow>) -> String {
    bindings
        .into_iter()
        .map(|SchemeModeBindRow(k, c, l, ex)| format!("{k}\t{c}\t{l}\t{ex}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn make_mode_record(
    kind: &str,
    id: &str,
    title: &str,
    facets: HashMap<String, String>,
) -> GraphRecordView {
    GraphRecordView {
        record_id: format!("{kind}:{id}"),
        surface: GraphVisibleSurface::Workspace as i32,
        kind: kind.to_owned(),
        title: title.to_owned(),
        summary: String::new(),
        source_path: None,
        start_line: None,
        end_line: None,
        facets,
    }
}

#[cfg(not(feature = "external-program"))]
fn invoke_zero_arg_export<'rt>(
    runtime: &'rt GerbilRuntime,
    scheme_package_dir: &str,
    module_name: &str,
    export_symbol: &str,
) -> Result<RootedSchemeObject<'rt>, String> {
    let module = runtime
        .intern_identifier(IdentifierKind::Symbol, module_name)
        .map_err(|e| format!("intern {module_name}: {e}"))?;
    let export = runtime
        .intern_identifier(IdentifierKind::Symbol, export_symbol)
        .map_err(|e| format!("intern {export_symbol}: {e}"))?;
    let proc_obj = runtime
        .resolve_package_export(scheme_package_dir, &module, &export)
        .map_err(|e| format!("resolve {export_symbol}: {e}"))?;
    let dummy = GerbilSchemeValue::boolean(false)
        .to_rooted_object(runtime)
        .map_err(|e| format!("project dummy input: {e}"))?;
    runtime
        .call_rooted(&proc_obj, &dummy)
        .map_err(|e| format!("call {export_symbol}: {e}"))
}

/// Single-shot Phase-1 UI projection calling
/// `:marlin-agent-core/ui-bridge/fast-surface#marlin-ui-fast-surface-bootstrap`
/// over the in-process Gerbil VM (zero `orgize`/`markdown`/`dired` load) to project
/// commands, dual keymap, Magit transients, modes, and Consult sources in ONE FFI call,
/// returning the warm in-VM Phase-2 bridge loader closure when present.
#[cfg(not(feature = "external-program"))]
pub fn project_scheme_ui_surface_with_phase2_loader<'rt>(
    runtime: &'rt GerbilRuntime,
    scheme_package_dir: &str,
) -> Result<(ProjectedSchemeUiSurface, Option<RootedSchemeObject<'rt>>), String> {
    let raw = invoke_zero_arg_export(
        runtime,
        scheme_package_dir,
        ":marlin-agent-core/ui-bridge/fast-surface",
        "marlin-ui-fast-surface-bootstrap",
    )?;
    decode_fast_surface_bootstrap_vector(raw)
}

#[cfg(not(feature = "external-program"))]
fn decode_fast_surface_bootstrap_vector<'rt>(
    raw: RootedSchemeObject<'rt>,
) -> Result<(ProjectedSchemeUiSurface, Option<RootedSchemeObject<'rt>>), String> {
    use gerbil_scheme::{CollectionKind, RootedObjectBatch};

    let root = raw
        .into_collection(CollectionKind::Vector)
        .map_err(|e| format!("fast-surface bootstrap expected vector: {e}"))?;
    let slot_count = root.len();
    if slot_count != 3 && slot_count != 4 {
        return Err(format!(
            "fast-surface bootstrap expected 3 or 4 slots, got {slot_count}"
        ));
    }
    let mut batch = RootedObjectBatch::default();
    root.copy_into(&mut batch)
        .map_err(|e| format!("copy fast-surface vector into batch: {e}"))?;
    let surface_obj = batch
        .root_element(0)
        .map_err(|e| format!("fast-surface slot 0: {e}"))?;
    let modes_obj = batch
        .root_element(1)
        .map_err(|e| format!("fast-surface slot 1: {e}"))?;
    let consult_obj = batch
        .root_element(2)
        .map_err(|e| format!("fast-surface slot 2: {e}"))?;
    let phase2_loader = (slot_count == 4)
        .then(|| {
            batch
                .root_element(3)
                .map_err(|e| format!("fast-surface slot 3: {e}"))
        })
        .transpose()?;

    let mut surface = decode_projected_surface_vector(surface_obj)?;
    if let Ok(records) = decode_modes_registry_vector(modes_obj) {
        surface.mode_records = records;
    }
    if let Ok(consult_records) = decode_consult_sources_vector(consult_obj) {
        surface.mode_records.extend(consult_records);
    }
    Ok((surface, phase2_loader))
}

/// Convenience wrapper returning only the Phase-1 `ProjectedSchemeUiSurface`.
#[cfg(not(feature = "external-program"))]
pub fn project_scheme_ui_surface(
    runtime: &GerbilRuntime,
    scheme_package_dir: &str,
) -> Result<ProjectedSchemeUiSurface, String> {
    let (surface, _) = project_scheme_ui_surface_with_phase2_loader(runtime, scheme_package_dir)?;
    Ok(surface)
}

/// Call `:marlin-agent-core/emacs/core/funcs#marlin-emacs-project-consult-sources`
/// and project Consult virtual sources into typed `GraphRecordView` records.
#[cfg(not(feature = "external-program"))]
pub fn project_scheme_consult_sources(
    runtime: &GerbilRuntime,
    scheme_package_dir: &str,
) -> Result<Vec<GraphRecordView>, String> {
    let raw = invoke_zero_arg_export(
        runtime,
        scheme_package_dir,
        ":marlin-agent-core/emacs/core/funcs",
        "marlin-emacs-project-consult-sources",
    )?;
    decode_consult_sources_vector(raw)
}

/// Project `#(#(id label narrow-key engine priority async?) ...)` from `scheme/ui-emacs`.
#[cfg(not(feature = "external-program"))]
pub fn decode_consult_sources_vector(
    raw: RootedSchemeObject<'_>,
) -> Result<Vec<GraphRecordView>, String> {
    let rows: Vec<SchemeConsultSourceRow> =
        project_rooted_scheme_object(raw).map_err(|e| format!("project consult-sources: {e}"))?;
    Ok(rows
        .into_iter()
        .map(
            |SchemeConsultSourceRow(id, label, narrow, engine, prio, is_async)| {
                let mut facets = HashMap::with_capacity(6);
                facets.insert("id".to_owned(), id.clone());
                facets.insert("label".to_owned(), label.clone());
                facets.insert("narrow_key".to_owned(), narrow);
                facets.insert("engine".to_owned(), engine);
                facets.insert("priority".to_owned(), prio.to_string());
                facets.insert("async".to_owned(), is_async.to_string());
                make_mode_record("ui.consult_source", &id, &label, facets)
            },
        )
        .collect())
}

/// Call `:marlin-agent-core/emacs/modes/funcs#marlin-modes-project-grpc-registry`
/// and project Major/Minor/Inner/Polymode & buffer routing rules.
#[cfg(not(feature = "external-program"))]
pub fn project_scheme_modes_records(
    runtime: &GerbilRuntime,
    scheme_package_dir: &str,
) -> Result<Vec<GraphRecordView>, String> {
    let raw = invoke_zero_arg_export(
        runtime,
        scheme_package_dir,
        ":marlin-agent-core/emacs/modes/funcs",
        "marlin-modes-project-grpc-registry",
    )?;
    decode_modes_registry_vector(raw)
}

/// Project `#(major-modes minor-modes inner-modes polymodes buffer-rules)` from Scheme.
#[cfg(not(feature = "external-program"))]
pub fn decode_modes_registry_vector(
    raw: RootedSchemeObject<'_>,
) -> Result<Vec<GraphRecordView>, String> {
    let SchemeModesRegistryRoot(majors, minors, inners, polys, rules) =
        project_rooted_scheme_object(raw).map_err(|e| format!("project modes-registry: {e}"))?;
    let mut records = Vec::new();

    for (kind, group) in [("ui.mode.major", majors), ("ui.mode.inner", inners)] {
        for SchemeMajorModeRow(
            id,
            title,
            parent,
            read_only,
            display,
            dedicated,
            keymap,
            default_minors,
            modeline,
            actions,
        ) in group
        {
            let mut facets = HashMap::with_capacity(10);
            facets.insert("id".to_owned(), id.clone());
            facets.insert("parent".to_owned(), parent);
            facets.insert("read_only".to_owned(), read_only.to_string());
            facets.insert("display_action".to_owned(), display);
            facets.insert("dedicated".to_owned(), dedicated.to_string());
            facets.insert("keymap".to_owned(), format_mode_bindings(keymap));
            facets.insert("default_minors".to_owned(), default_minors.join(","));
            facets.insert("modeline_segments".to_owned(), modeline.join(","));
            facets.insert("new_actions".to_owned(), actions.join(","));
            records.push(make_mode_record(kind, &id, &title, facets));
        }
    }

    for SchemeMinorModeRow(id, title, lighter, priority, keymap) in minors {
        let mut facets = HashMap::with_capacity(5);
        facets.insert("id".to_owned(), id.clone());
        facets.insert("lighter".to_owned(), lighter);
        facets.insert("priority".to_owned(), priority.to_string());
        facets.insert("keymap".to_owned(), format_mode_bindings(keymap));
        records.push(make_mode_record("ui.mode.minor", &id, &title, facets));
    }

    for SchemePolymodeRow(id, host, poly_rules) in polys {
        let rules_lines = poly_rules
            .into_iter()
            .map(|SchemePolyRuleRow(span, inner, lighter)| format!("{span}\t{inner}\t{lighter}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut facets = HashMap::with_capacity(3);
        facets.insert("id".to_owned(), id.clone());
        facets.insert("host_mode".to_owned(), host.clone());
        facets.insert("inner_rules".to_owned(), rules_lines);
        records.push(make_mode_record("ui.polymode", &id, &host, facets));
    }

    for SchemeBufferRuleRow(prefix, mode, creatable, label, action) in rules {
        let mut facets = HashMap::with_capacity(5);
        facets.insert("prefix".to_owned(), prefix.clone());
        facets.insert("major_mode".to_owned(), mode);
        facets.insert("creatable".to_owned(), creatable.to_string());
        facets.insert("create_label".to_owned(), label.clone());
        facets.insert("create_action".to_owned(), action);
        records.push(make_mode_record("ui.buffer_rule", &prefix, &label, facets));
    }

    Ok(records)
}

/// Project `#(commands-vec keymap-vec transients-vec)` returned by Scheme.
#[cfg(not(feature = "external-program"))]
pub fn decode_projected_surface_vector(
    raw: RootedSchemeObject<'_>,
) -> Result<ProjectedSchemeUiSurface, String> {
    let SchemeSurfaceRoot(cmd_rows, km_rows, tr_rows) =
        project_rooted_scheme_object(raw).map_err(|e| format!("project ui surface: {e}"))?;

    let commands = cmd_rows
        .into_iter()
        .map(
            |SchemeCommandRow(name, description, capability)| UiCommand {
                name,
                description,
                arguments: UiCommandArguments::None as i32,
                capability,
                fixed_value: None,
            },
        )
        .collect();

    let keymap = km_rows
        .into_iter()
        .map(|SchemeKeyBindingRow(scope_str, sequence, command_name)| {
            let scope = match scope_str.as_str() {
                "global" => UiKeyScope::Global as i32,
                "insert" => UiKeyScope::Insert as i32,
                _ => UiKeyScope::Normal as i32,
            };
            UiKeyBinding {
                scope,
                sequence,
                action_kind: "invoke".to_owned(),
                command_name: Some(command_name),
            }
        })
        .collect();

    let transients = tr_rows
        .into_iter()
        .map(|SchemeTransientRow(id, title, head_rows)| {
            let heads = head_rows
                .into_iter()
                .map(
                    |SchemeTransientHeadRow(key, cmd, label, exit)| UiTransientHead {
                        key,
                        command_name: if cmd.is_empty() { None } else { Some(cmd) },
                        label,
                        exit,
                    },
                )
                .collect();
            UiTransient {
                id,
                hint: Some(hint_text(&title)),
                warning_hint: Some(hint_text(&format!("{title} — press a listed key or q"))),
                foreign: UiTransientForeign::Exit as i32,
                heads,
            }
        })
        .collect();

    Ok(ProjectedSchemeUiSurface {
        commands,
        keymap,
        transients,
        mode_records: Vec::new(),
    })
}
