// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Single process-wide thread-affine Gerbil Scheme policy bridge for headless
//! live harness evaluations (zero dependency on `marlin-agent-tui`).

mod bridge;
mod decode;
mod types;
mod vm_ops;
mod vm_worker;

pub use bridge::HarnessSchemeBridge;
pub use types::{
    OrgContextEvidenceFact, OrgContextSessionProjection, ProjectedCheckpoint,
    ProjectedHarnessScenario, ProjectedHarnessSuite, TemporalCausalityVerdict,
};
