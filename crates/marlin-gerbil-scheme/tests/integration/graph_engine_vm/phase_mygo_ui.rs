// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Live embedded Gerbil VM verification for `scheme/ui-mygo` -> `marlin-agent-ui`
//! -> `MyGoBridgeHost` -> `marlin.ui.v1.UiWorkbenchSnapshot` over live HTTP/2 gRPC.

use gerbil_scheme::GerbilRuntime;
use marlin_agent_app_server::{
    ui_grpc::MyGoBridgeHost,
    wire::marlin::{
        primitives::v1::TargetKind,
        ui::v1::{OpenWorkbenchRequest, ui_workbench_service_client::UiWorkbenchServiceClient},
    },
};
use marlin_agent_ui::{UiMyGoPluginRuntime, UiMyGoTargetKind};
use marlin_gerbil_scheme::mygo_ui_projection::{
    project_scheme_mygo_overlays, project_scheme_mygo_workbench,
};
use tokio::net::TcpListener;

pub(super) fn run_phase_mygo_ui(runtime: &GerbilRuntime, scheme_dir_str: &str) {
    // 1. Project all 6 authoritative Target Profile Overlays directly from `scheme/ui-mygo`.
    let overlays = project_scheme_mygo_overlays(runtime, scheme_dir_str)
        .expect("project all 6 scheme/ui-mygo overlays over native C-ABI");
    assert_eq!(overlays.len(), 6);
    let ios = overlays
        .iter()
        .find(|o| o.target_kind == UiMyGoTargetKind::MobileIos)
        .expect("mobile-ios overlay present");
    assert_eq!(ios.allowed_runtimes, vec![UiMyGoPluginRuntime::Declarative]);
    assert!(ios.slots.iter().any(|s| {
        s.slot_id.as_str() == "approval.gate"
            && s.fallback_renderer.as_str() == "host.gate"
            && !s.allow_untrusted_plugin
    }));

    // 2. Project both desktop and mobile canonical `UiWorkbench` IR trees directly from Scheme.
    let desktop_wb =
        project_scheme_mygo_workbench(runtime, scheme_dir_str, UiMyGoTargetKind::DesktopMacos)
            .expect("project desktop-macos UiWorkbench from scheme/ui-mygo");
    let mobile_wb =
        project_scheme_mygo_workbench(runtime, scheme_dir_str, UiMyGoTargetKind::MobileIos)
            .expect("project mobile-ios UiWorkbench from scheme/ui-mygo");
    assert!(!desktop_wb.regions.is_empty());
    assert!(!mobile_wb.regions.is_empty());

    // 3. Mount real Scheme overlays + workbench onto MyGoBridgeHost and verify OpenWorkbench over HTTP/2.
    let host = MyGoBridgeHost::new_default_trust(|_| Ok(()));
    host.set_scheme_profile_overlays(overlays)
        .expect("mount validated Scheme MyGo overlays on MyGoBridgeHost");
    host.set_scheme_workbench(desktop_wb);

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let snap = rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let srv = tokio::spawn(async move {
            let _ = host.serve_standalone_on(listener).await;
        });
        let mut client = UiWorkbenchServiceClient::connect(format!("http://{addr}"))
            .await
            .expect("connect ui client");
        let snap = client
            .open_workbench(OpenWorkbenchRequest {
                session_id: "vm-mygo-e2e".to_owned(),
                client_target_kind: TargetKind::DesktopMacos as i32,
                preferred_profile: None,
            })
            .await
            .expect("open workbench")
            .into_inner()
            .workbench
            .expect("workbench snapshot");
        srv.abort();
        snap
    });

    assert_eq!(snap.profile_name, "desktop-dev");
    assert!(snap.theme.is_some(), "real Scheme theme must be projected");
    assert!(snap.frame.is_some(), "real Scheme frame must be projected");
    let layout = snap.layout.expect("real Scheme layout must be projected");
    assert!(
        layout.frame_tree.is_some(),
        "real Scheme frame_tree must be projected"
    );
    assert!(
        !layout.role_regions.is_empty(),
        "real Scheme role_regions must be projected"
    );
    assert!(
        layout.transcript_policy.is_some(),
        "real Scheme transcript_policy must be projected"
    );
    assert!(
        !snap.commands.is_empty(),
        "real Scheme commands must be projected"
    );
    assert!(
        !snap.keymap.is_empty(),
        "real Scheme keymap must be projected"
    );
    assert!(snap.slots.iter().any(|s| {
        s.slot_id == "approval.gate"
            && s.fallback_renderer == "host.gate"
            && !s.allow_untrusted_plugin
    }));
}
