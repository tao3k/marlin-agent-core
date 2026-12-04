// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Thin native OS effect runner bridging Scheme-admitted NONO sandbox fan-out
//! dispatches into Marlin's existing Context Engine (`TaskActorRuntimeRegistry`
//! + `AdmittedGovernedContext`).
//!
//! Policy validation (closure freeze, Lethal Trifecta, capability attenuation,
//! schedule-mode rules) is owned by Gerbil Scheme (`(sandbox +nono +fanout)`).
//! Shared Context ownership (`kv_prefix_digest`, `context_cut`, L3 defeater
//! disclosure floor) is owned by `marlin-agent-graph` / `TaskActorRuntimeRegistry`.
//! Rust owns ONLY native OS subprocess scheduling, scratch dir isolation, E-Stop
//! cancellation, and committing the resulting next cut into the Context Engine.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use marlin_agent_graph::{AdmittedGovernedContext, DisclosureDepth, TaskActorId};
use marlin_agent_protocol::{
    LinearTokenSavingsReceipt, SandboxFanoutDispatch, SandboxScheduleMode, SandboxWorkerEffectSpec,
    SubAgentWorkerId, SubAgentWorkerReceipt,
};
use thiserror::Error;
use tokio::process::Command;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::{TaskActorRuntimeError, TaskActorRuntimeRegistry};

/// Native runtime error for [`execute_sandbox_fanout_for_actor`].
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum SandboxFanoutRuntimeError {
    #[error("actor {task_id} has no bound GovernedContextCapsule in Context Engine")]
    MissingGovernedContext { task_id: TaskActorId },
    #[error("dispatch kv_prefix_digest mismatch against actor's Context Engine capsule")]
    KvPrefixDigestMismatch,
    #[error("E-Stop active; fan-out aborted with zero Context Engine advancement")]
    EstopAborted,
    #[error("failed to create isolated scratch directory {scratch_dir}: {reason}")]
    ScratchIo { scratch_dir: String, reason: String },
    #[error("worker join failed: {detail}")]
    WorkerJoin { detail: String },
    #[error("Context Engine rejected barrier commit: {0}")]
    ContextEngine(#[from] TaskActorRuntimeError),
}

/// Native execution result returned alongside the Context Engine's updated capsule.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SandboxFanoutExecutionResult {
    pub updated_context: AdmittedGovernedContext,
    pub peak_active_workers: usize,
    pub receipts: Vec<SubAgentWorkerReceipt>,
    pub token_savings: LinearTokenSavingsReceipt,
}

/// Executes a Scheme-admitted [`SandboxFanoutDispatch`] for `task_id` using
/// Marlin's existing [`TaskActorRuntimeRegistry`] Context Engine capsule.
pub async fn execute_sandbox_fanout_for_actor(
    registry: &TaskActorRuntimeRegistry,
    task_id: &TaskActorId,
    dispatch: &SandboxFanoutDispatch,
    estop: Arc<AtomicBool>,
) -> Result<SandboxFanoutExecutionResult, SandboxFanoutRuntimeError> {
    if estop.load(Ordering::Acquire) {
        return Err(SandboxFanoutRuntimeError::EstopAborted);
    }

    // 1. Bind directly to the existing Context Engine capsule (no duplicate store).
    let current_ctx = registry
        .governed_context(task_id)
        .ok_or_else(|| SandboxFanoutRuntimeError::MissingGovernedContext {
            task_id: task_id.clone(),
        })?;
    if current_ctx.capsule().kv_prefix_digest.as_str() != dispatch.kv_prefix_digest {
        return Err(SandboxFanoutRuntimeError::KvPrefixDigestMismatch);
    }

    // 2. Materialize disjoint per-worker scratch directories.
    for worker in &dispatch.workers {
        std::fs::create_dir_all(Path::new(&worker.scratch_dir)).map_err(|err| {
            SandboxFanoutRuntimeError::ScratchIo {
                scratch_dir: worker.scratch_dir.clone(),
                reason: err.to_string(),
            }
        })?;
    }

    // 3. Execute OS processes under Tokio Semaphore (ParallelMatrix) or strict 1-by-1 (SerializedPinned).
    let active_now = Arc::new(AtomicUsize::new(0));
    let peak_active = Arc::new(AtomicUsize::new(0));
    let mut receipts_by_id: BTreeMap<SubAgentWorkerId, SubAgentWorkerReceipt> = BTreeMap::new();

    match dispatch.schedule_mode {
        SandboxScheduleMode::SerializedPinned => {
            for worker in &dispatch.workers {
                if estop.load(Ordering::Acquire) {
                    cleanup_scratch(dispatch);
                    return Err(SandboxFanoutRuntimeError::EstopAborted);
                }
                let cur = active_now.fetch_add(1, Ordering::AcqRel) + 1;
                update_peak(&peak_active, cur);
                let receipt = run_os_worker(dispatch, worker, Arc::clone(&estop)).await;
                active_now.fetch_sub(1, Ordering::AcqRel);
                receipts_by_id.insert(receipt.worker_id.clone(), receipt);
            }
        }
        SandboxScheduleMode::ParallelMatrix => {
            let concurrency = dispatch.max_concurrency.max(1);
            let permits = Arc::new(Semaphore::new(concurrency));
            let mut join_set = JoinSet::new();
            for worker in dispatch.workers.clone() {
                let permits = Arc::clone(&permits);
                let dispatch_clone = dispatch.clone();
                let estop = Arc::clone(&estop);
                let active_now = Arc::clone(&active_now);
                let peak_active = Arc::clone(&peak_active);
                join_set.spawn(async move {
                    let _permit = permits.acquire_owned().await.expect("semaphore open");
                    let cur = active_now.fetch_add(1, Ordering::AcqRel) + 1;
                    update_peak(&peak_active, cur);
                    let receipt = run_os_worker(&dispatch_clone, &worker, estop).await;
                    active_now.fetch_sub(1, Ordering::AcqRel);
                    receipt
                });
            }
            while let Some(joined) = join_set.join_next().await {
                let receipt = joined.map_err(|err| SandboxFanoutRuntimeError::WorkerJoin {
                    detail: err.to_string(),
                })?;
                receipts_by_id.insert(receipt.worker_id.clone(), receipt);
            }
        }
    }

    if estop.load(Ordering::Acquire) || receipts_by_id.values().any(|r| r.aborted_estop) {
        cleanup_scratch(dispatch);
        return Err(SandboxFanoutRuntimeError::EstopAborted);
    }

    let mut ordered_receipts = Vec::with_capacity(dispatch.workers.len());
    let mut total_delta_tokens = 0u64;
    let mut any_failed = false;
    for worker in &dispatch.workers {
        if let Some(receipt) = receipts_by_id.remove(&worker.worker_id) {
            if !receipt.passed {
                any_failed = true;
            }
            total_delta_tokens = total_delta_tokens.saturating_add(receipt.delta_input_tokens);
            ordered_receipts.push(receipt);
        }
    }

    // 4. Advance the actor's Context Engine capsule atomically (`context_cut + 1`),
    //    delegating L3 defeater anti-suppression enforcement to `bind_governed_context`!
    let mut next_capsule = current_ctx.with_next_cut().into_capsule();
    next_capsule.has_active_defeater = any_failed;
    if any_failed {
        next_capsule.disclosure_depth = DisclosureDepth::L3;
    }
    let updated_context = registry.bind_governed_context(next_capsule)?;

    let token_savings = LinearTokenSavingsReceipt::compute(
        ordered_receipts.len() as u64,
        dispatch.base_prefix_tokens,
        total_delta_tokens,
    );

    Ok(SandboxFanoutExecutionResult {
        updated_context,
        peak_active_workers: peak_active.load(Ordering::Acquire),
        receipts: ordered_receipts,
        token_savings,
    })
}

async fn run_os_worker(
    dispatch: &SandboxFanoutDispatch,
    worker: &SandboxWorkerEffectSpec,
    estop: Arc<AtomicBool>,
) -> SubAgentWorkerReceipt {
    let started = Instant::now();
    if estop.load(Ordering::Acquire) {
        return SubAgentWorkerReceipt {
            worker_id: worker.worker_id.clone(),
            scenario_id: worker.scenario_id.clone(),
            exit_code: None,
            passed: false,
            timed_out: false,
            aborted_estop: true,
            summary: "aborted pre-spawn by E-Stop".to_owned(),
            defeater_detail: Some("estop".to_owned()),
            cpu_pin_core: worker.cpu_pin_core,
            duration_ms: 0,
            delta_input_tokens: 0,
        };
    }

    let mut cmd = Command::new(&worker.command);
    cmd.args(&worker.args)
        .kill_on_drop(true)
        .env("TMPDIR", &worker.scratch_dir)
        .env("MARLIN_SANDBOX_SCRATCH_DIR", &worker.scratch_dir)
        .env("MARLIN_SANDBOX_CLOSURE_DIGEST", dispatch.closure_digest.as_str())
        .env("MARLIN_SANDBOX_KV_PREFIX_DIGEST", &dispatch.kv_prefix_digest)
        .env("MARLIN_SANDBOX_ACL_EPOCH", dispatch.acl_epoch.to_string())
        .env("MARLIN_SANDBOX_WORKER_ID", worker.worker_id.as_str());
    if let Some(core) = worker.cpu_pin_core {
        cmd.env("MARLIN_SANDBOX_CPU_PIN_CORE", core.to_string());
    }

    let out = tokio::time::timeout(Duration::from_millis(worker.timeout_ms), cmd.output()).await;
    let duration_ms = started.elapsed().as_millis() as u64;

    if estop.load(Ordering::Acquire) {
        return SubAgentWorkerReceipt {
            worker_id: worker.worker_id.clone(),
            scenario_id: worker.scenario_id.clone(),
            exit_code: None,
            passed: false,
            timed_out: false,
            aborted_estop: true,
            summary: "aborted in-flight by E-Stop".to_owned(),
            defeater_detail: Some("estop".to_owned()),
            cpu_pin_core: worker.cpu_pin_core,
            duration_ms,
            delta_input_tokens: 500,
        };
    }

    match out {
        Ok(Ok(output)) => {
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            let passed = output.status.success();
            SubAgentWorkerReceipt {
                worker_id: worker.worker_id.clone(),
                scenario_id: worker.scenario_id.clone(),
                exit_code: output.status.code(),
                passed,
                timed_out: false,
                aborted_estop: false,
                summary: stdout,
                defeater_detail: if passed { None } else { Some(stderr) },
                cpu_pin_core: worker.cpu_pin_core,
                duration_ms,
                delta_input_tokens: 500,
            }
        }
        Ok(Err(err)) => SubAgentWorkerReceipt {
            worker_id: worker.worker_id.clone(),
            scenario_id: worker.scenario_id.clone(),
            exit_code: None,
            passed: false,
            timed_out: false,
            aborted_estop: false,
            summary: String::new(),
            defeater_detail: Some(err.to_string()),
            cpu_pin_core: worker.cpu_pin_core,
            duration_ms,
            delta_input_tokens: 500,
        },
        Err(_) => SubAgentWorkerReceipt {
            worker_id: worker.worker_id.clone(),
            scenario_id: worker.scenario_id.clone(),
            exit_code: None,
            passed: false,
            timed_out: true,
            aborted_estop: false,
            summary: String::new(),
            defeater_detail: Some("timeout".to_owned()),
            cpu_pin_core: worker.cpu_pin_core,
            duration_ms,
            delta_input_tokens: 500,
        },
    }
}

fn cleanup_scratch(dispatch: &SandboxFanoutDispatch) {
    for worker in &dispatch.workers {
        let _ = std::fs::remove_dir_all(&worker.scratch_dir);
    }
}

fn update_peak(peak: &AtomicUsize, observed: usize) {
    let mut cur = peak.load(Ordering::Acquire);
    while observed > cur {
        match peak.compare_exchange_weak(cur, observed, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(actual) => cur = actual,
        }
    }
}
