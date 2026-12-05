// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Dispatches registered `HookRuntime` handlers and returns protocol-owned hook receipts.

mod engine;
mod registry;

pub use engine::{HookDispatchPolicy, HookDispatchReport, HookDispatcher};
pub use registry::{
    HookActionContext, HookActionProvider, HookInvocation, HookRegistration, HookRegistry,
    RegisteredHookActionProvider, RegisteredHookRegistrationCatalog, RegisteredHookRuntime,
};
