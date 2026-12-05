// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Quint resolver and live ITF trace generation helpers.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use super::itf_json::{JsonVal, parse_json};

static QUINT_APALACHE_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn workspace_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root two levels above crate")
        .to_path_buf()
}

pub(crate) fn find_quint_tooling() -> Option<(PathBuf, PathBuf)> {
    let root = workspace_root();
    if let (Ok(cli), Ok(models)) = (
        env::var("MARLIN_QUINT_RESOLVER_CLI"),
        env::var("MARLIN_QUINT_MODELS_DIR"),
    ) {
        let cli_path = PathBuf::from(cli);
        let models_path = PathBuf::from(models);
        if cli_path.exists() && models_path.exists() {
            return Some((cli_path, models_path));
        }
    }

    let candidate_node_modules = [
        root.join("node_modules/@deterministic-engineering"),
        root.join(".data/marlin-mygo/node_modules/@deterministic-engineering"),
    ];
    for base in candidate_node_modules {
        let cli = base.join("quint-modules-resolver/src/cli.ts");
        let models = base.join("quint-models");
        if cli.exists() && models.exists() {
            return Some((cli, models));
        }
    }
    None
}

pub(crate) fn generate_itf_traces(
    model_path: &Path,
    main_module: &str,
    countermodel_steps: &[&str],
) -> Vec<(String, Vec<JsonVal>)> {
    let _apalache_guard = QUINT_APALACHE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (resolver_cli, models_dir) = find_quint_tooling()
        .expect("quint-modules-resolver and quint-models must be installed under node_modules or .data/marlin-mygo/node_modules");
    let resolve_root = models_dir
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .expect("project root containing node_modules");

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let out_dir =
        env::temp_dir().join(format!("marlin-context-mbt-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&out_dir).expect("create temp ITF dir");

    let output = Command::new("bun")
        .arg(&resolver_cli)
        .arg("mbt-audit")
        .arg(model_path)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--min-coverage=0.8")
        .env("QUINT_RESOLVE_ROOT", resolve_root)
        .output()
        .expect("execute bun quint-modules-resolver mbt-audit");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "quint mbt-audit failed for {}:\nSTDOUT:\n{}\nSTDERR:\n{}",
        model_path.display(),
        stdout,
        stderr
    );

    let mut traces = Vec::new();
    let mut entries: Vec<_> = fs::read_dir(&out_dir)
        .expect("read ITF dir")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|name| name.ends_with(".itf.json"))
        })
        .collect();
    entries.sort();

    for path in entries {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("trace")
            .to_owned();
        let raw = fs::read_to_string(&path).expect("read ITF file");
        let parsed = parse_json(&raw);
        let states = parsed
            .get("states")
            .and_then(JsonVal::as_arr)
            .expect("ITF states array")
            .to_vec();
        traces.push((name, states));
    }

    // Generate live Quint countermodel ITF traces for each adversarial step action.
    for step_action in countermodel_steps {
        let cm_file = out_dir.join(format!("cm_{step_action}.itf.json"));
        let cm_out = Command::new("bun")
            .arg(&resolver_cli)
            .arg("run")
            .arg(model_path)
            .arg(format!("--main={main_module}"))
            .arg(format!("--step={step_action}"))
            .arg("--invariant=safety")
            .arg("--max-steps=12")
            .arg("--max-samples=50000")
            .arg("--seed=7")
            .arg(format!("--out-itf={}", cm_file.display()))
            .env("QUINT_RESOLVE_ROOT", resolve_root)
            .output()
            .expect("execute bun quint-modules-resolver run for countermodel");

        assert!(
            !cm_out.status.success() && cm_file.exists(),
            "Quint did not emit violating countermodel ITF for {} ({step_action}):\nSTDOUT:\n{}\nSTDERR:\n{}",
            model_path.display(),
            String::from_utf8_lossy(&cm_out.stdout),
            String::from_utf8_lossy(&cm_out.stderr),
        );
        let raw = fs::read_to_string(&cm_file).expect("read countermodel ITF file");
        let parsed = parse_json(&raw);
        let states = parsed
            .get("states")
            .and_then(JsonVal::as_arr)
            .expect("countermodel ITF states array")
            .to_vec();
        traces.push((format!("cm_{step_action}.itf.json"), states));
    }

    let _ = fs::remove_dir_all(&out_dir);
    assert!(
        !traces.is_empty(),
        "mbt-audit produced zero ITF trace files for {}",
        model_path.display()
    );
    traces
}
