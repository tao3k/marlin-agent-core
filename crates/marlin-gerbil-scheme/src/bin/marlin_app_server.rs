// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Desktop & Mobile Authority Host (`marlin-app-server`) thin CLI launcher.

#[cfg(not(feature = "external-program"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    marlin_gerbil_scheme::app_server_launcher::run_dynamic_app_server()?;
    Ok(())
}

#[cfg(feature = "external-program")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    Err("marlin-app-server requires dynamic Gerbil VM mode (without `external-program`)".into())
}
