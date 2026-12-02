// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Thin integration test root for `marlin-agent-tooling` Aitia review suites.

#[path = "integration/aitia_review_tool/support.rs"]
mod support;
#[path = "integration/aitia_review_tool/magit_and_binder.rs"]
mod magit_and_binder;
#[path = "integration/aitia_review_tool/grpc_and_open_edb.rs"]
mod grpc_and_open_edb;
#[path = "integration/aitia_review_tool/stage_c_benchmark.rs"]
mod stage_c_benchmark;
