// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Desktop & Mobile Authority Host (`marlin-app-server`) projecting live
//! Gerbil Scheme keymaps, transients, and Major/Minor/Polymode registries
//! over native C-ABI FFI directly into `MyGoBridgeHost` gRPC snapshots.
//!
//! Startup architecture (zero-wait sidecar boot):
//! 1. Starts the multi-threaded Tokio HTTP/2 gRPC server immediately and prints
//!    `READY <addr>` in < 25ms so Desktop/Mobile clients connect without blocking.
//! 2. Initializes the embedded Gambit/Gerbil Scheme VM strictly on the main OS
//!    thread, projects authoritative Scheme keymaps, transients, commands, and
//!    mode records over native C-ABI FFI, and hot-publishes them live onto the
//!    open `WatchWorkbench` gRPC stream.

#[cfg(not(feature = "external-program"))]
fn resolve_scheme_dir() -> Result<std::path::PathBuf, String> {
    let explicit = std::env::var("MARLIN_SCHEME_DIR").ok();
    let trusted_root = marlin_gerbil_scheme::gerbil_package_root();
    marlin_gerbil_scheme::scheme_bridge_actor::resolve_trusted_scheme_dir(
        explicit.as_deref(),
        &trusted_root,
    )
}

#[cfg(not(feature = "external-program"))]
fn configure_gerbil_loadpath_before_threads(scheme_dir: &std::path::Path) {
    let loadpath_missing = match std::env::var("GERBIL_LOADPATH") {
        Ok(v) => v.trim().is_empty(),
        Err(_) => true,
    };
    if loadpath_missing
        && let Some(lib_dir) =
            marlin_gerbil_scheme::scheme_bridge_actor::non_symlink_gerbil_lib_dir(scheme_dir)
    {
        // SAFETY: Called strictly on the main thread before spawning any background threads.
        unsafe {
            std::env::set_var("GERBIL_LOADPATH", &lib_dir);
        }
    }
}

#[cfg(not(feature = "external-program"))]
fn resolve_workspace_root() -> Result<std::path::PathBuf, String> {
    if let Ok(raw) = std::env::var("MARLIN_BRIDGE_WORKSPACE_ROOT") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Ok(std::path::PathBuf::from(trimmed));
        }
    }
    std::env::current_dir().map_err(|e| format!("resolve current working directory: {e}"))
}

#[cfg(not(feature = "external-program"))]
fn run_scheme_vm_plane(
    scheme_dir: &std::path::Path,
    host: marlin_agent_app_server::ui_grpc::MyGoBridgeHost,
) -> Result<(), String> {
    use gerbil_scheme::{GerbilRuntime, PackageResolutionProgress};
    use std::{sync::Arc, time::Instant};

    let verified_dir =
        marlin_gerbil_scheme::scheme_bridge_actor::validate_non_symlink_scheme_dir(scheme_dir)?;
    let scheme_dir_str = verified_dir
        .to_str()
        .ok_or_else(|| "marlin-app-server: scheme dir path is not valid UTF-8".to_owned())?;

    let t0 = Instant::now();
    let runtime = GerbilRuntime::initialize()
        .map_err(|err| format!("marlin-app-server: failed to initialize embedded Gerbil VM: {err}"))?;
    let _ = runtime.set_package_resolution_progress(PackageResolutionProgress::Quiet);

    // Phase 1 (fast UI surface): ONE single `resolve_package_export` call loads
    // lightweight Emacs keymap/modes/core (zero orgize / dired / markdown) and
    // returns an in-VM Phase-2 loader closure so Phase 2 avoids a second
    // `gerbil.pkg` resolution pass completely.
    let mut phase1_counts = (0usize, 0usize, 0usize, 0usize);
    let phase2_loader = match marlin_gerbil_scheme::scheme_ui_keymap::project_scheme_ui_surface_with_phase2_loader(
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

    // Phase 2 (resident SchemeBridge): invoke the warm in-VM loader closure when
    // available (zero second `resolve_package_export`), falling back to full
    // `SchemeBridgeActor::bootstrap` only if Phase 1 was skipped.
    let ws_root = resolve_workspace_root()?;
    let (actor, handle) = if let Some(loader) = phase2_loader.as_ref() {
        let (actor, handle) =
            marlin_gerbil_scheme::scheme_bridge_actor::SchemeBridgeActor::bootstrap_from_phase2_loader(
                &runtime,
                loader,
            )
            .map_err(|err| format!("marlin-app-server: phase-2 warm SchemeBridge load failed: {err}"))?;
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
            marlin_gerbil_scheme::scheme_bridge_actor::SchemeBridgeActor::bootstrap(
                &runtime,
                scheme_dir_str,
            )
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

#[cfg(not(feature = "external-program"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let scheme_dir = resolve_scheme_dir().map_err(|err| format!("marlin-app-server: {err}"))?;
    configure_gerbil_loadpath_before_threads(&scheme_dir);

    // 1. Launch the multi-threaded Tokio HTTP/2 gRPC server immediately so `READY <addr>`
    //    is emitted in milliseconds without blocking sidecar handshake on Gerbil VM boot.
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let server_thread = std::thread::Builder::new()
        .name("marlin-grpc-server".to_owned())
        .spawn(move || -> Result<(), String> {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("tokio runtime: {e}"))?;
            let res = rt
                .block_on(marlin_agent_app_server::mygo_host::run_cli_with_host_ready(
                    None,
                    Some(ready_tx),
                ))
                .map_err(|e| e.to_string());
            if res.is_ok() {
                // Exit cleanly once graceful gRPC & Turso flush completes, even while
                // the resident Gambit Scheme actor is waiting on the main OS thread.
                std::process::exit(0);
            }
            res
        })?;

    // 2. Once the HTTP/2 listener is bound and live, boot the embedded Gerbil VM
    //    strictly on the main OS thread: project keymaps/modes, then serve live
    //    unified SchemeBridge requests (`org`, `markdown`, `doc`, ...) indefinitely.
    if let Ok(host) = ready_rx.recv()
        && let Err(err) = run_scheme_vm_plane(&scheme_dir, host)
    {
        return Err(err.into());
    }

    match server_thread.join() {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(err.into()),
        Err(_) => Err("marlin-grpc-server thread panicked".into()),
    }
}

#[cfg(feature = "external-program")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    Err("marlin-app-server requires dynamic Gerbil VM mode (without `external-program`)".into())
}
