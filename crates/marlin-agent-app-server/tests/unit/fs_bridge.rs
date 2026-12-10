// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Unit tests for `marlin_agent_app_server::mygo_host::fs_bridge`.

use std::path::{Path, PathBuf};

use marlin_agent_app_server::mygo_host::fs_bridge::{
    bookmarks::{delete_bookmark_record, list_bookmark_records, set_bookmark_record},
    query_fs_records,
};

#[test]
fn fs_bridge_asp_tantivy_grep_imenu_projects_and_bookmarks() {
    let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf();

    let grep_recs = query_fs_records("fs:grep?q=query_fs_records", &ws)
        .expect("grep handled")
        .expect("grep ok");
    assert!(
        grep_recs.iter().any(|r| r.kind == "fs.grep_hit"),
        "expected live ASP+Tantivy grep hits for query_fs_records"
    );

    let imenu_recs = query_fs_records("fs:imenu?q=query_fs_records", &ws)
        .expect("imenu handled")
        .expect("imenu ok");
    assert!(
        imenu_recs.iter().any(|r| r.kind == "fs.symbol_hit"),
        "expected live ASP Imenu symbol hit for query_fs_records"
    );

    let proj_recs = query_fs_records("fs:projects", &ws)
        .expect("projects handled")
        .expect("projects ok");
    assert!(proj_recs.iter().any(|r| r.kind == "fs.project"));

    let tmp = tempfile::tempdir().expect("tempdir");
    let bm_store = tmp.path().join("emacs-bookmarks.toml");
    let saved = set_bookmark_record(
        &bm_store,
        "entry|crates/marlin-agent-app-server/src/lib.rs|12",
        &ws,
    )
    .expect("save bookmark");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].title, "entry");
    let reloaded = list_bookmark_records(&bm_store, &ws).expect("reload bookmarks");
    assert_eq!(reloaded.len(), 1);
    assert_eq!(reloaded[0].start_line, Some(12));
    let after_del = delete_bookmark_record(&bm_store, "entry", &ws).expect("delete bookmark");
    assert!(after_del.is_empty());
}
