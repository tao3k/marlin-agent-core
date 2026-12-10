// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Desktop & Mobile Authority Host (`marlin-app-server`) launcher module.
//!
//! Startup architecture (zero-wait sidecar boot):
//! 1. Starts the multi-threaded Tokio HTTP/2 gRPC server immediately and prints
//!    `READY <addr>` in < 25ms so Desktop/Mobile clients connect without blocking.
//! 2. Initializes the embedded Gambit/Gerbil Scheme VM strictly on the main OS
//!    thread, projects authoritative Scheme keymaps, transients, commands, and
//!    mode records over native C-ABI FFI, and hot-publishes them live onto the
//!    open `WatchWorkbench` gRPC stream.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use gerbil_scheme::{GerbilRuntime, PackageResolutionProgress};
use marlin_agent_app_server::ui_grpc::MyGoBridgeHost;

fn resolve_scheme_dir() -> Result<PathBuf, String> {
    let explicit = std::env::var("MARLIN_SCHEME_DIR").ok();
    let trusted_root = crate::gerbil_package_root();
    crate::scheme_bridge_actor::resolve_trusted_scheme_dir(explicit.as_deref(), &trusted_root)
}

fn configure_gerbil_loadpath_before_threads(scheme_dir: &Path) {
    let loadpath_missing = match std::env::var("GERBIL_LOADPATH") {
        Ok(v) => v.trim().is_empty(),
        Err(_) => true,
    };
    if loadpath_missing
        && let Some(lib_dir) = crate::scheme_bridge_actor::non_symlink_gerbil_lib_dir(scheme_dir)
    {
        // SAFETY: Called strictly on the main thread before spawning any background threads.
        unsafe {
            std::env::set_var("GERBIL_LOADPATH", &lib_dir);
        }
    }
}

fn resolve_workspace_root() -> Result<PathBuf, String> {
    if let Ok(raw) = std::env::var("MARLIN_BRIDGE_WORKSPACE_ROOT") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    std::env::current_dir().map_err(|e| format!("resolve current working directory: {e}"))
}

fn run_scheme_vm_plane(scheme_dir: &Path, host: MyGoBridgeHost) -> Result<(), String> {
    let verified_dir = crate::scheme_bridge_actor::validate_non_symlink_scheme_dir(scheme_dir)?;
    let scheme_dir_str = verified_dir
        .to_str()
        .ok_or_else(|| "marlin-app-server: scheme dir path is not valid UTF-8".to_owned())?;

    let t0 = Instant::now();
    let runtime = GerbilRuntime::initialize().map_err(|err| {
        format!("marlin-app-server: failed to initialize embedded Gerbil VM: {err}")
    })?;
    let _ = runtime.set_package_resolution_progress(PackageResolutionProgress::Quiet);

    let mut phase1_counts = (0usize, 0usize, 0usize, 0usize);
    let phase2_loader = match crate::scheme_ui_keymap::project_scheme_ui_surface_with_phase2_loader(
        &runtime,
        scheme_dir_str,
    ) {
        Ok((fast_surface, loader)) => {
            phase1_counts = (
                fast_surface.commands.len(),
                fast_surface.keymap.len(),
                fast_surface.transients.len(),
                fast_surface.mode_records.len(),
            );
            eprintln!(
                "marlin-app-server: phase-1 fast UI surface online in {:.1}ms (commands={}, keymap={}, transients={}, mode_records={})",
                t0.elapsed().as_secs_f64() * 1000.0,
                phase1_counts.0,
                phase1_counts.1,
                phase1_counts.2,
                phase1_counts.3,
            );
            host.set_scheme_mode_records(fast_surface.mode_records);
            host.set_scheme_ui_surface(
                fast_surface.commands,
                fast_surface.keymap,
                fast_surface.transients,
            );
            loader
        }
        Err(err) => {
            eprintln!(
                "marlin-app-server: phase-1 fast UI surface skipped ({err}); proceeding to full SchemeBridge bootstrap"
            );
            None
        }
    };

    match crate::mygo_ui_projection::project_scheme_mygo_overlays(&runtime, scheme_dir_str) {
        Ok(overlays) => {
            if let Err(err) = host.set_scheme_profile_overlays(overlays) {
                return Err(format!(
                    "marlin-app-server: Scheme MyGo overlay invariant violation: {err}"
                ));
            }
        }
        Err(err) => {
            return Err(format!(
                "marlin-app-server: Scheme MyGo overlay projection failed: {err}"
            ));
        }
    }
    let host_target = crate::mygo_ui_projection::host_mygo_target_kind();
    match crate::mygo_ui_projection::project_scheme_mygo_workbench(
        &runtime,
        scheme_dir_str,
        host_target,
    ) {
        Ok(workbench) => host.set_scheme_workbench(workbench),
        Err(err) => {
            return Err(format!(
                "marlin-app-server: Scheme MyGo workbench projection failed: {err}"
            ));
        }
    }

    let ws_root = resolve_workspace_root()?;
    let (actor, handle) = if let Some(loader) = phase2_loader.as_ref() {
        let (actor, handle) =
            crate::scheme_bridge_actor::SchemeBridgeActor::bootstrap_from_phase2_loader(
                &runtime, loader,
            )
            .map_err(|err| {
                format!("marlin-app-server: phase-2 warm SchemeBridge load failed: {err}")
            })?;
        let mounted = host.register_scheme_backend(ws_root, Arc::new(handle.clone()));
        eprintln!(
            "marlin-app-server: single-shot Scheme bootstrap online in {:.1}ms (commands={}, keymap={}, transients={}, mode_records={}, namespaces={mounted:?})",
            t0.elapsed().as_secs_f64() * 1000.0,
            phase1_counts.0,
            phase1_counts.1,
            phase1_counts.2,
            phase1_counts.3,
        );
        (actor, handle)
    } else {
        let (actor, handle, surface) =
            crate::scheme_bridge_actor::SchemeBridgeActor::bootstrap(&runtime, scheme_dir_str)
                .map_err(|err| {
                    format!(
                        "marlin-app-server: single-shot Scheme bootstrap failed (build `just scheme-build`?): {err}"
                    )
                })?;
        let mounted = host.register_scheme_backend(ws_root, Arc::new(handle.clone()));
        eprintln!(
            "marlin-app-server: single-shot Scheme bootstrap online in {:.1}ms (commands={}, keymap={}, transients={}, mode_records={}, namespaces={mounted:?})",
            t0.elapsed().as_secs_f64() * 1000.0,
            surface.commands.len(),
            surface.keymap.len(),
            surface.transients.len(),
            surface.mode_records.len(),
        );
        host.set_scheme_mode_records(surface.mode_records);
        host.set_scheme_ui_surface(surface.commands, surface.keymap, surface.transients);
        (actor, handle)
    };
    let _ = handle;
    actor.run_loop();
    Ok(())
}

/// Error returned when launching or running the dynamic `marlin-app-server` host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppServerLaunchError(pub String);

impl std::fmt::Display for AppServerLaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AppServerLaunchError {}

impl From<String> for AppServerLaunchError {
    fn from(message: String) -> Self {
        Self(message)
    }
}

impl From<std::io::Error> for AppServerLaunchError {
    fn from(error: std::io::Error) -> Self {
        Self(error.to_string())
    }
}

/// Runs the dynamic embedded-VM `marlin-app-server` binary.
pub fn run_dynamic_app_server() -> Result<(), AppServerLaunchError> {
    let scheme_dir = resolve_scheme_dir().map_err(|err| format!("marlin-app-server: {err}"))?;
    configure_gerbil_loadpath_before_threads(&scheme_dir);

    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let server_thread = std::thread::Builder::new()
        .name("marlin-grpc-server".to_owned())
        .spawn(move || -> Result<(), String> {
            let rt =
                marlin_agent_app_server::TokioAgentRuntime::build_multi_thread_tokio_runtime(None)
                    .map_err(|e| format!("tokio runtime: {e}"))?;
            let res = rt
                .block_on(
                    marlin_agent_app_server::mygo_host::run_mygo_host_with_ready_hook(
                        None,
                        Some(ready_tx),
                    ),
                )
                .map_err(|e| e.to_string());
            if res.is_ok() {
                std::process::exit(0);
            }
            res
        })?;

    if let Ok(host) = ready_rx.recv()
        && let Err(err) = run_scheme_vm_plane(&scheme_dir, host)
    {
        return Err(AppServerLaunchError(err));
    }

    match server_thread.join() {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(AppServerLaunchError(err)),
        Err(_) => Err(AppServerLaunchError(
            "marlin-grpc-server thread panicked".to_owned(),
        )),
    }
}
