// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Resident single-threaded Gerbil Scheme Bridge Actor (`SchemeBridgeActor`)
//! implementing `marlin_agent_app_server::mygo_host::SchemeBridgeBackend`.
//!
//! Runs strictly on the OS thread that owns the embedded Gambit/Gerbil VM and
//! resolves ONE single-shot bootstrap entrypoint at startup:
//!   - `:marlin-agent-core/ui-bridge/funcs#marlin-scheme-bridge-bootstrap`
//!
//! which returns static UI surface projections (`commands`, `keymap`, `transients`,
//! `modes`, `consult-sources`), dynamically discovered Scheme namespaces
//! (`org`, `markdown`, `doc`, `emacs`, `roam`, ...), and the live rooted
//! `dispatch-proc` & `command-proc` closures in one pass (~5x faster boot).
//!
//! Scheme <-> Rust type conversion flows exclusively through the shared
//! `scheme_types` native projection layer (`GerbilSchemeValue::to_rooted_object`
//! and `project_rooted_scheme_object`) — zero manual `decode_*` helpers, zero
//! JSON/text serialization, and zero per-package Rust bridge files.

#![cfg(not(feature = "external-program"))]

use std::{
    collections::HashMap,
    fs,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, mpsc},
};

use gerbil_scheme::{
    CollectionKind, GerbilRuntime, IdentifierKind, RootedObjectBatch, RootedSchemeObject,
};
use marlin_agent_app_server::{
    mygo_host::{SchemeBridgeBackend, SchemeCommandResult},
    wire::marlin::projection::v1::{GraphRecordView, GraphVisibleSurface},
};
use serde::Deserialize;
use tokio::sync::oneshot;

use crate::{
    scheme_types::{GerbilSchemeValue, project_rooted_scheme_object},
    scheme_ui_keymap::{
        ProjectedSchemeUiSurface, decode_consult_sources_vector, decode_modes_registry_vector,
        decode_projected_surface_vector,
    },
};

/// Hard bounded mailbox depth for `SchemeBridgeActor` (SM42).
pub const MAX_BRIDGE_ACTOR_QUEUE: usize = 64;

/// Hard payload byte ceiling accepted by `SchemeBridgeActorHandle` (SM42).
pub const MAX_SCHEME_ACTOR_PAYLOAD_BYTES: usize = 512 * 1024;

const MAX_ACTOR_IDENTIFIER_BYTES: usize = 128;

/// Validates that `dir` is an existing non-symlink directory containing a
/// regular non-symlink `gerbil.pkg` file and returns its canonical path.
pub fn validate_non_symlink_scheme_dir(dir: &Path) -> Result<PathBuf, String> {
    let raw_str = dir.to_string_lossy();
    if raw_str.trim().is_empty() || raw_str.chars().any(char::is_control) {
        return Err("refusing empty or control-character Scheme directory path".to_owned());
    }
    let dir_meta = fs::symlink_metadata(dir)
        .map_err(|e| format!("scheme directory {} unavailable: {e}", dir.display()))?;
    if dir_meta.file_type().is_symlink() {
        return Err(format!(
            "refusing symlinked Scheme directory: {}",
            dir.display()
        ));
    }
    if !dir_meta.is_dir() {
        return Err(format!(
            "Scheme path is not a directory: {}",
            dir.display()
        ));
    }
    let pkg = dir.join("gerbil.pkg");
    let pkg_meta = fs::symlink_metadata(&pkg)
        .map_err(|e| format!("scheme package manifest {} unavailable: {e}", pkg.display()))?;
    if pkg_meta.file_type().is_symlink() {
        return Err(format!(
            "refusing symlinked gerbil.pkg manifest: {}",
            pkg.display()
        ));
    }
    if !pkg_meta.is_file() {
        return Err(format!(
            "gerbil.pkg manifest is not a regular file: {}",
            pkg.display()
        ));
    }
    let canon = fs::canonicalize(dir)
        .map_err(|e| format!("canonicalize Scheme directory {}: {e}", dir.display()))?;
    let canon_pkg_meta = fs::symlink_metadata(canon.join("gerbil.pkg")).map_err(|e| {
        format!(
            "canonical gerbil.pkg under {} unavailable: {e}",
            canon.display()
        )
    })?;
    if canon_pkg_meta.file_type().is_symlink() || !canon_pkg_meta.is_file() {
        return Err(format!(
            "refusing non-regular or symlinked canonical gerbil.pkg under {}",
            canon.display()
        ));
    }
    Ok(canon)
}

/// Resolves the trusted Scheme package directory for `marlin-app-server`:
/// - An explicit operator `MARLIN_SCHEME_DIR` override MUST be a non-symlink
///   directory containing a regular `gerbil.pkg` (fails closed on symlinks/errors).
/// - Otherwise uses the compiled binary-owned `trusted_root` without consulting
///   untrusted workspace or CWD `./scheme` directories (SM42).
pub fn resolve_trusted_scheme_dir(
    explicit_env: Option<&str>,
    trusted_root: &Path,
) -> Result<PathBuf, String> {
    if let Some(explicit) = explicit_env {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return validate_non_symlink_scheme_dir(Path::new(trimmed));
        }
    }
    validate_non_symlink_scheme_dir(trusted_root)
}

/// Returns `<scheme_dir>/.gerbil/lib` only when neither `.gerbil` nor `lib` is
/// a symlink and `lib` is an existing directory.
pub fn non_symlink_gerbil_lib_dir(scheme_dir: &Path) -> Option<PathBuf> {
    let dot_gerbil = scheme_dir.join(".gerbil");
    let dot_meta = fs::symlink_metadata(&dot_gerbil).ok()?;
    if dot_meta.file_type().is_symlink() || !dot_meta.is_dir() {
        return None;
    }
    let lib_dir = dot_gerbil.join("lib");
    let lib_meta = fs::symlink_metadata(&lib_dir).ok()?;
    if lib_meta.file_type().is_symlink() || !lib_meta.is_dir() {
        return None;
    }
    Some(lib_dir)
}

fn validate_actor_dispatch_inputs(namespace: &str, op: &str, payload: &str) -> Result<(), String> {
    if namespace.trim().is_empty()
        || namespace.len() > MAX_ACTOR_IDENTIFIER_BYTES
        || namespace.chars().any(char::is_control)
    {
        return Err("refusing invalid Scheme bridge actor namespace".to_owned());
    }
    if op.trim().is_empty()
        || op.len() > MAX_ACTOR_IDENTIFIER_BYTES
        || op.chars().any(char::is_control)
    {
        return Err("refusing invalid Scheme bridge actor operation".to_owned());
    }
    if payload.len() > MAX_SCHEME_ACTOR_PAYLOAD_BYTES {
        return Err(format!(
            "Scheme bridge actor payload exceeds ceiling ({} > {} bytes)",
            payload.len(),
            MAX_SCHEME_ACTOR_PAYLOAD_BYTES
        ));
    }
    Ok(())
}

/// Typed Rust projection for the uniform 8-slot Scheme bridge record vector:
/// `#(record-id kind title summary source-path start-line end-line #(#(k v) ...))`.
#[derive(Debug, Deserialize)]
struct SchemeBridgeRecordRow(
    String,
    String,
    String,
    String,
    String,
    u32,
    u32,
    Vec<(String, String)>,
);

impl From<SchemeBridgeRecordRow> for GraphRecordView {
    fn from(row: SchemeBridgeRecordRow) -> Self {
        let SchemeBridgeRecordRow(
            record_id,
            kind,
            title,
            summary,
            path,
            start_line,
            end_line,
            facets_vec,
        ) = row;
        let facets: HashMap<String, String> = facets_vec.into_iter().collect();
        GraphRecordView {
            record_id,
            surface: GraphVisibleSurface::Workspace as i32,
            kind,
            title,
            summary,
            source_path: if path.is_empty() { None } else { Some(path) },
            start_line: (start_line > 0).then_some(start_line),
            end_line: (end_line > 0).then_some(end_line),
            facets,
        }
    }
}

/// Typed Rust projection for the uniform 4-slot Scheme command outcome vector:
/// `#(ok? summary updated-content target-path)`.
#[derive(Debug, Deserialize)]
struct SchemeCommandResultRow(bool, String, String, String);

impl From<SchemeCommandResultRow> for SchemeCommandResult {
    fn from(row: SchemeCommandResultRow) -> Self {
        let SchemeCommandResultRow(ok, summary, updated, target) = row;
        Self {
            ok,
            summary,
            updated_content: if updated.is_empty() {
                None
            } else {
                Some(updated)
            },
            target_path: if target.is_empty() {
                None
            } else {
                Some(target)
            },
        }
    }
}

enum BridgeActorReq {
    Query {
        namespace: String,
        verb: String,
        arg: String,
        payload: String,
        reply: oneshot::Sender<Result<Vec<GraphRecordView>, String>>,
    },
    Command {
        namespace: String,
        action: String,
        arg: String,
        extra: String,
        payload: String,
        reply: oneshot::Sender<Result<SchemeCommandResult, String>>,
    },
}

/// Opaque receiver guard holding a bounded test channel open so integration
/// tests can verify `SchemeBridgeActorHandle` backpressure and payload caps
/// without booting the embedded Gambit VM.
pub struct SchemeBridgeActorTestDrain {
    _rx: mpsc::Receiver<BridgeActorReq>,
}

/// Async, thread-safe handle registered once into `MyGoBridgeHost::register_scheme_backend`.
#[derive(Clone)]
pub struct SchemeBridgeActorHandle {
    namespaces: Arc<Vec<String>>,
    tx: mpsc::SyncSender<BridgeActorReq>,
}

impl SchemeBridgeActorHandle {
    /// Creates a bounded (`MAX_BRIDGE_ACTOR_QUEUE`) test handle paired with an
    /// opaque receiver drain guard for deterministic backpressure verification.
    pub fn new_bounded_test_handle(namespaces: Vec<String>) -> (Self, SchemeBridgeActorTestDrain) {
        let (tx, rx) = mpsc::sync_channel(MAX_BRIDGE_ACTOR_QUEUE);
        (
            Self {
                namespaces: Arc::new(namespaces),
                tx,
            },
            SchemeBridgeActorTestDrain { _rx: rx },
        )
    }
}

impl SchemeBridgeBackend for SchemeBridgeActorHandle {
    fn namespaces(&self) -> Vec<String> {
        (*self.namespaces).clone()
    }

    fn dispatch_query(
        &self,
        namespace: &str,
        verb: &str,
        arg: Option<&str>,
        payload: &str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<GraphRecordView>, String>> + Send + 'static>> {
        if let Err(err) = validate_actor_dispatch_inputs(namespace, verb, payload) {
            return Box::pin(async move { Err(err) });
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        let send_res = self.tx.try_send(BridgeActorReq::Query {
            namespace: namespace.to_owned(),
            verb: verb.to_owned(),
            arg: arg.unwrap_or("").to_owned(),
            payload: payload.to_owned(),
            reply: reply_tx,
        });
        Box::pin(async move {
            send_res.map_err(|err| match err {
                mpsc::TrySendError::Full(_) => {
                    "resident Scheme bridge actor queue saturated".to_owned()
                }
                mpsc::TrySendError::Disconnected(_) => {
                    "resident Scheme bridge actor stopped".to_owned()
                }
            })?;
            reply_rx
                .await
                .map_err(|_| "resident Scheme bridge actor dropped reply".to_owned())?
        })
    }

    fn dispatch_command(
        &self,
        namespace: &str,
        action: &str,
        arg: Option<&str>,
        extra: &str,
        payload: &str,
    ) -> Pin<Box<dyn Future<Output = Result<SchemeCommandResult, String>> + Send + 'static>> {
        if let Err(err) = validate_actor_dispatch_inputs(namespace, action, payload) {
            return Box::pin(async move { Err(err) });
        }
        if extra.len() > MAX_SCHEME_ACTOR_PAYLOAD_BYTES {
            let len = extra.len();
            return Box::pin(async move {
                Err(format!(
                    "Scheme bridge actor command extra exceeds ceiling ({len} > {MAX_SCHEME_ACTOR_PAYLOAD_BYTES} bytes)"
                ))
            });
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        let send_res = self.tx.try_send(BridgeActorReq::Command {
            namespace: namespace.to_owned(),
            action: action.to_owned(),
            arg: arg.unwrap_or("").to_owned(),
            extra: extra.to_owned(),
            payload: payload.to_owned(),
            reply: reply_tx,
        });
        Box::pin(async move {
            send_res.map_err(|err| match err {
                mpsc::TrySendError::Full(_) => {
                    "resident Scheme bridge actor queue saturated".to_owned()
                }
                mpsc::TrySendError::Disconnected(_) => {
                    "resident Scheme bridge actor stopped".to_owned()
                }
            })?;
            reply_rx
                .await
                .map_err(|_| "resident Scheme bridge actor dropped reply".to_owned())?
        })
    }
}

/// Resident Gambit/Gerbil VM loop running on the owning OS thread.
pub struct SchemeBridgeActor<'rt> {
    runtime: &'rt GerbilRuntime,
    dispatch_proc: RootedSchemeObject<'rt>,
    command_proc: RootedSchemeObject<'rt>,
    rx: mpsc::Receiver<BridgeActorReq>,
}

impl<'rt> SchemeBridgeActor<'rt> {
    /// Single-shot bootstrap resolving `:marlin-agent-core/ui-bridge/funcs#marlin-scheme-bridge-bootstrap`
    /// ONCE (collapsing 5 separate `resolve_package_export` calls into 1 for ~5x faster VM boot).
    /// Returns the resident actor, thread-safe handle, and projected authoritative UI surface.
    pub fn bootstrap(
        runtime: &'rt GerbilRuntime,
        scheme_package_dir: &str,
    ) -> Result<(Self, SchemeBridgeActorHandle, ProjectedSchemeUiSurface), String> {
        let verified_dir = validate_non_symlink_scheme_dir(Path::new(scheme_package_dir))?;
        let verified_dir_str = verified_dir
            .to_str()
            .ok_or_else(|| "Scheme package directory is not valid UTF-8".to_owned())?;
        let module = runtime
            .intern_identifier(IdentifierKind::Symbol, ":marlin-agent-core/ui-bridge/funcs")
            .map_err(|e| format!("intern ui-bridge module: {e}"))?;
        let boot_sym = runtime
            .intern_identifier(IdentifierKind::Symbol, "marlin-scheme-bridge-bootstrap")
            .map_err(|e| format!("intern bootstrap export: {e}"))?;
        let boot_proc = runtime
            .resolve_package_export(verified_dir_str, &module, &boot_sym)
            .map_err(|e| format!("resolve marlin-scheme-bridge-bootstrap: {e}"))?;
        let dummy = GerbilSchemeValue::boolean(false)
            .to_rooted_object(runtime)
            .map_err(|e| format!("project bootstrap input: {e}"))?;
        let raw_boot = runtime
            .call_rooted(&boot_proc, &dummy)
            .map_err(|e| format!("call marlin-scheme-bridge-bootstrap: {e}"))?;
        let boot_vec = raw_boot
            .into_collection(CollectionKind::Vector)
            .map_err(|e| format!("bootstrap result not vector: {e}"))?;
        if boot_vec.len() != 6 {
            return Err(format!(
                "marlin-scheme-bridge-bootstrap: expected 6 elements, got {}",
                boot_vec.len()
            ));
        }

        let mut boot_batch = RootedObjectBatch::default();
        boot_vec
            .copy_into(&mut boot_batch)
            .map_err(|e| format!("copy bootstrap vector into batch: {e}"))?;

        let mut surface = decode_projected_surface_vector(
            boot_batch.root_element(0).map_err(|e| format!("boot[0]: {e}"))?,
        )?;
        let mut mode_records = decode_modes_registry_vector(
            boot_batch.root_element(1).map_err(|e| format!("boot[1]: {e}"))?,
        )?;
        let consult_records = decode_consult_sources_vector(
            boot_batch.root_element(2).map_err(|e| format!("boot[2]: {e}"))?,
        )?;
        mode_records.extend(consult_records);
        surface.mode_records = mode_records;

        let mut namespaces: Vec<String> = project_rooted_scheme_object(
            boot_batch.root_element(3).map_err(|e| format!("boot[3]: {e}"))?,
        )
        .map_err(|e| format!("project bridge namespaces: {e}"))?;
        namespaces.retain(|ns| !ns.is_empty());
        namespaces.sort();

        let dispatch_proc = boot_batch
            .root_element(4)
            .map_err(|e| format!("boot[4]: {e}"))?;
        let command_proc = boot_batch
            .root_element(5)
            .map_err(|e| format!("boot[5]: {e}"))?;

        let (tx, rx) = mpsc::sync_channel(MAX_BRIDGE_ACTOR_QUEUE);
        let handle = SchemeBridgeActorHandle {
            namespaces: Arc::new(namespaces),
            tx,
        };
        Ok((
            Self {
                runtime,
                dispatch_proc,
                command_proc,
                rx,
            },
            handle,
            surface,
        ))
    }

    /// Warm Phase-2 bootstrap invoking the in-VM loader closure returned by
    /// `project_scheme_ui_surface_with_phase2_loader` (`#(namespaces dispatch-proc command-proc)`),
    /// eliminating a second `resolve_package_export` pass and duplicate UI projection decoding.
    pub fn bootstrap_from_phase2_loader(
        runtime: &'rt GerbilRuntime,
        loader_proc: &RootedSchemeObject<'rt>,
    ) -> Result<(Self, SchemeBridgeActorHandle), String> {
        let dummy = GerbilSchemeValue::boolean(false)
            .to_rooted_object(runtime)
            .map_err(|e| format!("phase2 dummy: {e}"))?;
        let boot_vec = runtime
            .call_rooted(loader_proc, &dummy)
            .map_err(|e| format!("call marlin-ui-load-bridge-phase2: {e}"))?
            .into_collection(CollectionKind::Vector)
            .map_err(|e| format!("phase2 loader result not vector: {e}"))?;
        if boot_vec.len() != 3 {
            return Err(format!(
                "marlin-ui-load-bridge-phase2: expected 3 elements, got {}",
                boot_vec.len()
            ));
        }
        let mut boot_batch = RootedObjectBatch::default();
        boot_vec
            .copy_into(&mut boot_batch)
            .map_err(|e| format!("copy phase2 vector into batch: {e}"))?;

        let mut namespaces: Vec<String> = project_rooted_scheme_object(
            boot_batch.root_element(0).map_err(|e| format!("phase2[0]: {e}"))?,
        )
        .map_err(|e| format!("project phase2 namespaces: {e}"))?;
        namespaces.retain(|ns| !ns.is_empty());
        namespaces.sort();

        let dispatch_proc = boot_batch
            .root_element(1)
            .map_err(|e| format!("phase2[1]: {e}"))?;
        let command_proc = boot_batch
            .root_element(2)
            .map_err(|e| format!("phase2[2]: {e}"))?;

        let (tx, rx) = mpsc::sync_channel(MAX_BRIDGE_ACTOR_QUEUE);
        let handle = SchemeBridgeActorHandle {
            namespaces: Arc::new(namespaces),
            tx,
        };
        Ok((
            Self {
                runtime,
                dispatch_proc,
                command_proc,
                rx,
            },
            handle,
        ))
    }

    /// Runs the resident single-threaded Gambit dispatch loop until all handles
    /// are dropped (or process exit).
    pub fn run_loop(self) {
        while let Ok(req) = self.rx.recv() {
            match req {
                BridgeActorReq::Query {
                    namespace,
                    verb,
                    arg,
                    payload,
                    reply,
                } => {
                    let res = self.dispatch_once(&namespace, &verb, &arg, &payload);
                    let _ = reply.send(res);
                }
                BridgeActorReq::Command {
                    namespace,
                    action,
                    arg,
                    extra,
                    payload,
                    reply,
                } => {
                    let res = self.command_once(&namespace, &action, &arg, &extra, &payload);
                    let _ = reply.send(res);
                }
            }
        }
    }

    /// Synchronously invokes `marlin-scheme-bridge-dispatch` on the owning VM thread.
    pub fn dispatch_once(
        &self,
        namespace: &str,
        verb: &str,
        arg: &str,
        payload: &str,
    ) -> Result<Vec<GraphRecordView>, String> {
        let req_vec = GerbilSchemeValue::vector([
            GerbilSchemeValue::text(namespace),
            GerbilSchemeValue::text(verb),
            GerbilSchemeValue::text(arg),
            GerbilSchemeValue::text(payload),
        ])
        .to_rooted_object(self.runtime)
        .map_err(|e| format!("project dispatch request: {e}"))?;

        let raw = self
            .runtime
            .call_rooted(&self.dispatch_proc, &req_vec)
            .map_err(|e| format!("scheme bridge dispatch({namespace}:{verb}): {e}"))?;
        let rows: Vec<SchemeBridgeRecordRow> = project_rooted_scheme_object(raw)
            .map_err(|e| format!("project scheme bridge records: {e}"))?;
        Ok(rows.into_iter().map(GraphRecordView::from).collect())
    }

    /// Synchronously invokes `marlin-scheme-bridge-command` on the owning VM thread.
    pub fn command_once(
        &self,
        namespace: &str,
        action: &str,
        arg: &str,
        extra: &str,
        payload: &str,
    ) -> Result<SchemeCommandResult, String> {
        let req_vec = GerbilSchemeValue::vector([
            GerbilSchemeValue::text(namespace),
            GerbilSchemeValue::text(action),
            GerbilSchemeValue::text(arg),
            GerbilSchemeValue::text(extra),
            GerbilSchemeValue::text(payload),
        ])
        .to_rooted_object(self.runtime)
        .map_err(|e| format!("project command request: {e}"))?;

        let raw = self
            .runtime
            .call_rooted(&self.command_proc, &req_vec)
            .map_err(|e| format!("scheme bridge command({namespace}.{action}): {e}"))?;
        let row: SchemeCommandResultRow = project_rooted_scheme_object(raw)
            .map_err(|e| format!("project scheme command result: {e}"))?;
        Ok(SchemeCommandResult::from(row))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
