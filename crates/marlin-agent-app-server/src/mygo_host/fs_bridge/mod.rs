// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Workspace filesystem, ASP+Tantivy search, and Emacs bookmarks bridge (`fs:*`).

pub mod bookmarks;
mod common;
mod core;
mod search;

pub(crate) use common::register_resident_search_index;
pub use core::{FsPackageBridge, query_fs_records};
