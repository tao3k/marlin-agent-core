// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

#[path = "unit/grpc_search.rs"]
mod grpc_search;
#[path = "unit/grpc_search_concurrency.rs"]
mod grpc_search_concurrency;
#[cfg(feature = "grpc")]
#[path = "unit/kontinuum_bridge.rs"]
mod kontinuum_bridge;
#[cfg(feature = "grpc")]
#[path = "unit/kontinuum_component_audit.rs"]
mod kontinuum_component_audit;
#[cfg(feature = "grpc")]
#[path = "unit/kontinuum_consult_pipeline.rs"]
mod kontinuum_consult_pipeline;
#[cfg(feature = "grpc")]
#[path = "unit/kontinuum_frontier_governor.rs"]
mod kontinuum_frontier_governor;
#[cfg(feature = "grpc")]
#[path = "unit/kontinuum_grounded_executor.rs"]
mod kontinuum_grounded_executor;
#[cfg(feature = "grpc")]
#[path = "unit/kontinuum_grounding_gate.rs"]
mod kontinuum_grounding_gate;
#[cfg(feature = "grpc")]
#[path = "unit/kontinuum_peer_coordinator.rs"]
mod kontinuum_peer_coordinator;
#[path = "unit/l0_search.rs"]
mod l0_search;
#[path = "unit/policy.rs"]
mod policy;
#[path = "unit/projection.rs"]
mod projection;
