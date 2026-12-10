// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Production Marlin Scheme Authority Host daemon (`marlin-scheme-host`).

mod effects;
mod entry;
mod fleet_vm;
mod server_thread;

pub use effects::{
    AtomicEffectExecutionContext, ParsedSchemeUiCommand, is_reserved_governance_cas_key,
    run_one_atomic_effect,
};
#[doc(hidden)]
pub use effects::{
    parse_detour_mode_or_mainline, parse_scheme_ui_command, resolve_bridge_auth_header,
};
#[cfg(not(feature = "external-program"))]
pub use entry::run_dynamic_scheme_host;
pub use entry::{SchemeHostError, run_linked_scheme_host};
pub use fleet_vm::LinkedSchemeHostExports;
