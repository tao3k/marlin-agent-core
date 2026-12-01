// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! The optional Marlin App Server transport for external clients.

#[cfg(feature = "grpc")]
mod grpc;
#[cfg(feature = "grpc")]
pub use grpc::AppServer;
#[cfg(feature = "grpc")]
mod session;
#[cfg(feature = "grpc")]
pub use session::{SessionBinding, SessionOpen};
#[cfg(feature = "grpc")]
pub mod atomic_effect_substrate;
#[cfg(feature = "grpc")]
pub use atomic_effect_substrate::{
    AllowlistSandboxRunner, AtomicSandboxRunner, BoundedTokioSandboxRunner,
    CompositeAtomicEffectConfig, CompositeAtomicEffectExecutor, DenySandboxRunner, StorageCasStore,
};
#[cfg(feature = "grpc")]
pub use marlin_agent_runtime::{RuntimeTask, TokioAgentRuntime};
#[cfg(feature = "grpc")]
pub use marlin_agent_stream::{OpenAiCompatibleHttpClient, OpenAiHttpConfig};
#[cfg(feature = "grpc")]
pub mod task_actors;
#[cfg(feature = "grpc")]
pub use task_actors::{
    RegisterTaskActorRequest, TaskActorControlPlane, TaskActorPersistenceHandle,
    TaskActorStorageSaveRequest,
};

#[cfg(feature = "client")]
pub mod v1;

#[cfg(feature = "ui-grpc")]
pub mod wire;

#[cfg(feature = "ui-grpc")]
pub mod scheme_host_client;
#[cfg(feature = "ui-grpc")]
pub use scheme_host_client::{
    CedarProbeResultView, CedarProbeWaitRequest, FleetAuditCapsuleView, FleetTaskAction,
    GovernanceAuthoritySnapshotView, GovernanceFactAction, GrpcCode, GrpcStatus,
    HostStatusSnapshot, MarlinSchemeHostClient, ProjectionRecordKind, RegisterDerivationAction,
    SchemeWireCommand,
};
#[cfg(feature = "ui-grpc")]
pub mod mygo_host;
#[cfg(feature = "ui-grpc")]
pub mod scheme_ctl;
#[cfg(feature = "ui-grpc")]
pub mod ui_grpc;
