// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Thin integration test root for Marlin <-> `aitia serve-marlin-grpc` suites.

#[path = "live_weaver_aitia_review/support.rs"]
mod support;
#[path = "live_weaver_aitia_review/offline_core.rs"]
mod offline_core;
#[path = "live_weaver_aitia_review/live_eval.rs"]
mod live_eval;
#[path = "live_weaver_aitia_review/scheme_and_dual_layer.rs"]
mod scheme_and_dual_layer;
#[path = "live_weaver_aitia_review/dynamic_dag_and_trace.rs"]
mod dynamic_dag_and_trace;
#[path = "live_weaver_aitia_review/dual_oracle_and_eight_layer.rs"]
mod dual_oracle_and_eight_layer;
