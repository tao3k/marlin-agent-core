// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Workspace-confined Dired listing/mutation and Org Babel execution helpers
//! for `UnifiedSchemeBridge`.

use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

use tokio::io::AsyncReadExt;


pub(super) const MAX_SCHEME_BRIDGE_FILE_BYTES: u64 = 512 * 1024;
const MAX_ORG_BABEL_OUTPUT_BYTES: usize = 16 * 1024;
const ORG_BABEL_TIMEOUT: Duration = Duration::from_secs(5);
const ORG_BABEL_ALLOWED_ENV: &[&str] = &["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL"];

pub(super) fn read_bounded_scheme_file(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    let lmeta = fs::symlink_metadata(path)
        .map_err(|e| format!("lstat {}: {e}", path.display()))?;
    if lmeta.file_type().is_symlink() {
        return Err(format!(
            "refusing symlink in SchemeBridge read: {}",
            path.display()
        ));
    }
    if !lmeta.is_file() {
        return Err(format!(
            "refusing non-regular file in SchemeBridge read: {}",
            path.display()
        ));
    }
    if lmeta.len() > max_bytes {
        return Err(format!(
            "file exceeds Scheme bridge limit ({} > {} bytes): {}",
            lmeta.len(),
            max_bytes,
            path.display()
        ));
    }
    let file = fs::File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let fmeta = file
        .metadata()
        .map_err(|e| format!("fstat {}: {e}", path.display()))?;
    if !fmeta.is_file() {
        return Err(format!(
            "refusing non-regular file descriptor in SchemeBridge read: {}",
            path.display()
        ));
    }
    let mut buf = Vec::with_capacity(fmeta.len().min(max_bytes) as usize);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!(
            "file grew past Scheme bridge limit (> {} bytes): {}",
            max_bytes,
            path.display()
        ));
    }
    Ok(buf)
}


pub(super) fn canonical_workspace_root_under(workspace_root: &Path) -> Result<PathBuf, String> {
    fs::canonicalize(workspace_root).map_err(|e| {
        format!(
            "canonicalize SchemeBridge workspace root {}: {e}",
            workspace_root.display()
        )
    })
}

/// Confines `raw` strictly inside canonical `workspace_root`, refusing
/// `~/`, control chars, backslashes, `..` traversal, out-of-root absolute
/// paths, and any symlink ancestor or leaf component (SM42).
pub(super) fn confine_scheme_workspace_path_under(workspace_root: &Path, raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("refusing empty SchemeBridge path".to_owned());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("refusing control character in SchemeBridge path".to_owned());
    }
    if trimmed.contains('\\') {
        return Err(format!(
            "refusing backslash separator in SchemeBridge path: {trimmed}"
        ));
    }
    if trimmed == "~" || trimmed.starts_with("~/") {
        return Err(format!(
            "refusing home-directory expansion outside workspace root: {trimmed}"
        ));
    }

    let ws_canon = canonical_workspace_root_under(workspace_root)?;
    let candidate_raw = Path::new(trimmed);
    let rel_path: PathBuf = if candidate_raw.is_absolute() {
        if let Ok(stripped) = candidate_raw.strip_prefix(&ws_canon) {
            stripped.to_path_buf()
        } else if let Ok(stripped) = candidate_raw.strip_prefix(workspace_root) {
            stripped.to_path_buf()
        } else {
            return Err(format!(
                "refusing SchemeBridge absolute path outside workspace root: {trimmed}"
            ));
        }
    } else {
        candidate_raw.to_path_buf()
    };

    let mut cur = ws_canon.clone();
    let mut saw_missing = false;
    for comp in rel_path.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => {
                cur.push(part);
                if !saw_missing {
                    match fs::symlink_metadata(&cur) {
                        Ok(meta) => {
                            if meta.file_type().is_symlink() {
                                return Err(format!(
                                    "refusing symlink component in SchemeBridge path: {}",
                                    cur.display()
                                ));
                            }
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                            saw_missing = true;
                        }
                        Err(err) => {
                            return Err(format!("lstat {}: {err}", cur.display()));
                        }
                    }
                }
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "refusing traversal component in SchemeBridge path: {trimmed}"
                ));
            }
        }
    }

    if !cur.starts_with(&ws_canon) {
        return Err(format!(
            "refusing SchemeBridge path escaping workspace root: {}",
            cur.display()
        ));
    }
    if !saw_missing {
        let canon = fs::canonicalize(&cur)
            .map_err(|e| format!("canonicalize {}: {e}", cur.display()))?;
        if !canon.starts_with(&ws_canon) {
            return Err(format!(
                "refusing SchemeBridge canonical escape outside workspace root: {}",
                canon.display()
            ));
        }
        return Ok(canon);
    }
    Ok(cur)
}


pub(super) fn collect_confined_dired_listing(workspace_root: &Path, raw_dir: &str) -> Result<(String, String, u128), String> {
    let ws_canon = canonical_workspace_root_under(workspace_root)?;
    let trimmed = raw_dir.trim();
    let target_dir = if trimmed.is_empty() || trimmed == "." || trimmed == "*" {
        ws_canon.clone()
    } else {
        confine_scheme_workspace_path_under(workspace_root, trimmed)?
    };
    let meta = fs::symlink_metadata(&target_dir)
        .map_err(|e| format!("lstat {}: {e}", target_dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!("dired requires a workspace directory: {}", target_dir.display()));
    }
    let mut dirs: Vec<(String, u64, u128)> = Vec::new();
    let mut files: Vec<(String, u64, u128)> = Vec::new();
    let entries = fs::read_dir(&target_dir)
        .map_err(|e| format!("read_dir {}: {e}", target_dir.display()))?;
    for entry in entries.flatten().take(256) {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let p = entry.path();
        let rel = p
            .strip_prefix(&ws_canon)
            .unwrap_or(&p)
            .to_string_lossy()
            .replace('\\', "/");
        let m = entry.metadata().ok();
        let sz = m.as_ref().map(|x| x.len()).unwrap_or(0);
        let mt = m
            .and_then(|x| x.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        if ft.is_dir() {
            dirs.push((rel, 0, mt));
        } else if ft.is_file() {
            files.push((rel, sz, mt));
        }
    }
    dirs.sort_by(|a, b| a.0.cmp(&b.0));
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = String::new();
    let mut agg: u128 = (dirs.len() + files.len()) as u128;
    for (rel, _, mt) in dirs {
        agg = agg.wrapping_mul(1099511628211).wrapping_add(mt);
        out.push_str("dir\t");
        out.push_str(&rel);
        out.push_str("\t0\n");
    }
    for (rel, sz, mt) in files {
        agg = agg.wrapping_mul(1099511628211).wrapping_add(mt);
        out.push_str("file\t");
        out.push_str(&rel);
        out.push('\t');
        out.push_str(&sz.to_string());
        out.push('\n');
    }
    let rel_dir = target_dir
        .strip_prefix(&ws_canon)
        .ok()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| ".".to_owned());
    Ok((rel_dir, out, agg))
}


/// Confined workspace-root Dired filesystem mutation helper (`mkdir`, `touch`,
/// `rename`, `delete`). Refuses workspace root, `.git`, traversal, and symlinks;
/// `delete` removes only a regular file or an empty directory (fail-closed).
pub(super) fn execute_confined_dired_command(workspace_root: &Path, action: &str, rest: &str) -> Result<String, String> {
    let ws_canon = canonical_workspace_root_under(workspace_root)?;
    let guard_not_root_or_git = |p: &Path, label: &str| -> Result<(), String> {
        if !p.starts_with(&ws_canon) || p == ws_canon {
            return Err(format!("refusing dired.{action} on workspace root: {label}"));
        }
        if p.components()
            .any(|c| matches!(c, Component::Normal(part) if part == ".git"))
        {
            return Err(format!("refusing dired.{action} inside .git: {label}"));
        }
        Ok(())
    };

    match action {
        "mkdir" => {
            let raw = rest.trim();
            let confined = confine_scheme_workspace_path_under(workspace_root, raw)?;
            guard_not_root_or_git(&confined, raw)?;
            if let Ok(meta) = fs::symlink_metadata(&confined) {
                if meta.file_type().is_symlink() {
                    return Err(format!("refusing dired.mkdir over symlink: {raw}"));
                }
                if !meta.is_dir() {
                    return Err(format!("dired.mkdir target exists as file: {raw}"));
                }
            } else {
                fs::create_dir_all(&confined)
                    .map_err(|e| format!("dired.mkdir {raw}: {e}"))?;
            }
            Ok(format!("Created directory {raw}"))
        }
        "touch" => {
            let raw = rest.trim();
            let confined = confine_scheme_workspace_path_under(workspace_root, raw)?;
            guard_not_root_or_git(&confined, raw)?;
            match fs::symlink_metadata(&confined) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(format!("refusing dired.touch over symlink: {raw}"));
                }
                Ok(meta) if meta.is_dir() => {
                    return Err(format!("dired.touch target is a directory: {raw}"));
                }
                Ok(_) => return Ok(format!("Touched existing file {raw}")),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("lstat {raw}: {e}")),
            }
            let parent = confined
                .parent()
                .ok_or_else(|| format!("invalid dired.touch path: {raw}"))?;
            if !parent.starts_with(&ws_canon) {
                return Err(format!("refusing dired.touch parent outside root: {raw}"));
            }
            if !parent.exists() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("create parent for {raw}: {e}"))?;
            }
            let parent_canon = fs::canonicalize(parent)
                .map_err(|e| format!("canonicalize parent for {raw}: {e}"))?;
            if !parent_canon.starts_with(&ws_canon) {
                return Err(format!("refusing dired.touch canonical parent escape: {raw}"));
            }
            let fname = confined
                .file_name()
                .ok_or_else(|| format!("missing filename for dired.touch: {raw}"))?;
            let target = parent_canon.join(fname);
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                opts.mode(0o600);
            }
            opts.open(&target)
                .map_err(|e| format!("dired.touch {raw}: {e}"))?;
            Ok(format!("Created file {raw}"))
        }
        "rename" => {
            let (src_raw, dst_raw) = if let Some((a, b)) = rest.split_once('\t') {
                (a.trim(), b.trim())
            } else if let Some((a, b)) = rest.split_once(char::is_whitespace) {
                (a.trim(), b.trim())
            } else {
                return Err("dired.rename requires `<src>\\t<dst>`".to_owned());
            };
            if src_raw.is_empty() || dst_raw.is_empty() {
                return Err("dired.rename requires non-empty `<src>` and `<dst>`".to_owned());
            }
            let src = confine_scheme_workspace_path_under(workspace_root, src_raw)?;
            let dst = confine_scheme_workspace_path_under(workspace_root, dst_raw)?;
            guard_not_root_or_git(&src, src_raw)?;
            guard_not_root_or_git(&dst, dst_raw)?;
            let src_meta = fs::symlink_metadata(&src)
                .map_err(|e| format!("dired.rename source {src_raw}: {e}"))?;
            if src_meta.file_type().is_symlink() {
                return Err(format!("refusing dired.rename of symlink: {src_raw}"));
            }
            if let Ok(dst_meta) = fs::symlink_metadata(&dst) {
                if dst_meta.file_type().is_symlink() {
                    return Err(format!("refusing dired.rename over symlink: {dst_raw}"));
                }
                return Err(format!("dired.rename destination already exists: {dst_raw}"));
            }
            let dst_parent = dst
                .parent()
                .ok_or_else(|| format!("invalid dired.rename destination: {dst_raw}"))?;
            if !dst_parent.starts_with(&ws_canon) {
                return Err(format!("refusing dired.rename destination parent outside root: {dst_raw}"));
            }
            if !dst_parent.exists() {
                fs::create_dir_all(dst_parent)
                    .map_err(|e| format!("create dir for {dst_raw}: {e}"))?;
            }
            let dst_parent_canon = fs::canonicalize(dst_parent)
                .map_err(|e| format!("canonicalize destination parent {dst_raw}: {e}"))?;
            if !dst_parent_canon.starts_with(&ws_canon) {
                return Err(format!("refusing dired.rename canonical parent escape: {dst_raw}"));
            }
            let dst_name = dst
                .file_name()
                .ok_or_else(|| format!("missing filename for dired.rename: {dst_raw}"))?;
            let resolved_dst = dst_parent_canon.join(dst_name);
            fs::rename(&src, &resolved_dst)
                .map_err(|e| format!("dired.rename {src_raw} -> {dst_raw}: {e}"))?;
            Ok(format!("Renamed {src_raw} -> {dst_raw}"))
        }
        "delete" => {
            let raw = rest.trim();
            let confined = confine_scheme_workspace_path_under(workspace_root, raw)?;
            guard_not_root_or_git(&confined, raw)?;
            let meta = fs::symlink_metadata(&confined)
                .map_err(|e| format!("dired.delete {raw}: {e}"))?;
            if meta.file_type().is_symlink() {
                return Err(format!("refusing dired.delete on symlink: {raw}"));
            }
            if meta.is_file() {
                fs::remove_file(&confined)
                    .map_err(|e| format!("dired.delete file {raw}: {e}"))?;
                Ok(format!("Deleted file {raw}"))
            } else if meta.is_dir() {
                fs::remove_dir(&confined).map_err(|e| {
                    format!("dired.delete empty directory {raw} (non-empty dirs refused): {e}")
                })?;
                Ok(format!("Deleted directory {raw}"))
            } else {
                Err(format!("refusing dired.delete on special file: {raw}"))
            }
        }
        _ => Err(format!("unsupported dired action: {action}")),
    }
}

async fn read_async_pipe_bounded<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
) -> std::io::Result<Vec<u8>> {
    let mut kept = Vec::new();
    let mut scratch = [0u8; 4096];
    loop {
        let n = reader.read(&mut scratch).await?;
        if n == 0 {
            break;
        }
        if kept.len() < max_bytes {
            let room = max_bytes - kept.len();
            kept.extend_from_slice(&scratch[..n.min(room)]);
        }
    }
    Ok(kept)
}

/// Governed Org Babel runner confined to `workspace_root` with a strict
/// interpreter allowlist, scrubbed env allowlist (SM24), 5-second timeout, and
/// bounded concurrent 16KB pipe drain (SM20).
pub(super) async fn run_confined_org_babel(
    workspace_root: &Path,
    lang: &str,
    code: &str,
) -> Result<String, String> {
    let (program, args): (&str, Vec<&str>) = match lang {
        "sh" | "shell" => ("/bin/sh", vec!["-c", code]),
        "bash" => ("/bin/bash", vec!["-c", code]),
        "python" | "python3" => ("python3", vec!["-c", code]),
        other => {
            return Err(format!(
                "org.babel-run denied unsupported language '{other}' (allowed: sh, bash, python3)"
            ));
        }
    };
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(workspace_root)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    for key in ORG_BABEL_ALLOWED_ENV {
        if let Ok(val) = std::env::var(key) {
            cmd.env(key, val);
        }
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("org.babel-run failed to launch {program}: {e}"))?;
    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| "org.babel-run missing stdout pipe".to_owned())?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| "org.babel-run missing stderr pipe".to_owned())?;

    let (status, stdout, stderr) = tokio::time::timeout(ORG_BABEL_TIMEOUT, async {
        let (wait_res, out_res, err_res) = tokio::join!(
            child.wait(),
            read_async_pipe_bounded(stdout_pipe, MAX_ORG_BABEL_OUTPUT_BYTES),
            read_async_pipe_bounded(stderr_pipe, MAX_ORG_BABEL_OUTPUT_BYTES),
        );
        let status = wait_res.map_err(|e| format!("org.babel-run wait failed: {e}"))?;
        let out = out_res.map_err(|e| format!("org.babel-run stdout read failed: {e}"))?;
        let err = err_res.map_err(|e| format!("org.babel-run stderr read failed: {e}"))?;
        Ok::<_, String>((status, out, err))
    })
    .await
    .map_err(|_| {
        format!(
            "org.babel-run timed out after {}s",
            ORG_BABEL_TIMEOUT.as_secs()
        )
    })??;

    let mut combined = stdout;
    if !stderr.is_empty() && combined.len() < MAX_ORG_BABEL_OUTPUT_BYTES {
        if !combined.is_empty() && !combined.ends_with(b"\n") {
            combined.push(b'\n');
        }
        let room = MAX_ORG_BABEL_OUTPUT_BYTES.saturating_sub(combined.len());
        combined.extend_from_slice(&stderr[..stderr.len().min(room)]);
    }
    let text = String::from_utf8_lossy(&combined).trim_end().to_owned();
    if !status.success() {
        return Err(if text.is_empty() {
            format!("org.babel-run exited with {status}")
        } else {
            format!("org.babel-run failed ({status}): {text}")
        });
    }
    Ok(text)
}

