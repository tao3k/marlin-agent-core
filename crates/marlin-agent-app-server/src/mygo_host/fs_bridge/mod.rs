// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Workspace filesystem, ASP+Tantivy search, and Emacs bookmarks bridge (`fs:*`).

pub mod bookmarks;
mod confinement;
mod core;
mod search;

pub(crate) use confinement::register_resident_search_index;
pub use core::{FsPackageBridge, query_fs_records};
