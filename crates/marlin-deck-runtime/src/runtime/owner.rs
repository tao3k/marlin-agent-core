// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! One OS thread owns the VM; Tokio workers never enter Scheme.

#[cfg(test)]
use super::config::{DEFAULT_MAX_ACTIVE_MODULES, DEFAULT_MAX_ACTIVE_TIMERS};
use super::config::MAX_TIMER_DELAY_US;
use super::vm::{Completion, DeckVm, MessageId};
use super::{
    DeckMailboxMetrics, DeckModuleInstanceId, DeckRuntimeConfig, DeckRuntimeMetrics,
    DeckRuntimeRejection, DeckRuntimeShutdownReceipt, DeckRuntimeStartupError,
    DeckRuntimeStopReason, DeckTimerId, DeckTimerReceipt, Job, Outcome, OwnerMessage,
    SchemeVmError,
};
use crate::DeckRuntimeMetadata;
use gerbil_scheme::{GerbilRuntime, LinkedGerbilProgram};
use marlin_agent_context::CONTEXT_BATCH_MAX_TEXT_BYTES;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{mpsc, watch};

pub(super) fn run(
    config: DeckRuntimeConfig,
    mut jobs: mpsc::Receiver<OwnerMessage>,
    stopping: Arc<AtomicBool>,
    wake: Arc<super::wake::Wake>,
    ready: std::sync::mpsc::SyncSender<Result<DeckRuntimeMetadata, DeckRuntimeStartupError>>,
    finished: watch::Sender<Option<DeckRuntimeShutdownReceipt>>,
) {
    let mut state = OwnerLoopState::new(&config);
    let mut observed_processors = 0;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let runtime = initialize_gerbil_runtime(&ready)?;
        let (mut vm, processors) = open_owner_vm(&runtime, &wake, &ready)?;
        observed_processors = processors;
        let protocol_failure = run_owner_loop(&config, &mut jobs, &stopping, &mut vm, &mut state);
        let failure = protocol_failure
            .clone()
            .unwrap_or(DeckRuntimeRejection::Unavailable);
        drain_remaining_jobs(&mut state.active, &mut state.pending, failure, &mut state.metrics);
        let (context_service_closed, mailbox) = match vm.close() {
            Ok(mailbox) => (true, mailbox),
            Err(_) => (false, Default::default()),
        };
        drop(vm);
        drop(runtime);
        Some(DeckRuntimeShutdownReceipt {
            reason: if protocol_failure.is_some() {
                DeckRuntimeStopReason::ProtocolFailed
            } else if context_service_closed {
                DeckRuntimeStopReason::Drained
            } else {
                DeckRuntimeStopReason::SchemeCloseFailed
            },
            vm_processors: processors,
            context_service_closed,
            mailbox,
            metrics: state.metrics,
        })
    }));
    let receipt = match result {
        Ok(receipt) => receipt,
        Err(_) => {
            drain_remaining_jobs(
                &mut state.active,
                &mut state.pending,
                DeckRuntimeRejection::Unavailable,
                &mut state.metrics,
            );
            Some(DeckRuntimeShutdownReceipt {
                reason: DeckRuntimeStopReason::OwnerPanicked,
                vm_processors: observed_processors,
                context_service_closed: false,
                mailbox: DeckMailboxMetrics::default(),
                metrics: state.metrics,
            })
        }
    };
    wake.close();
    for (_, slot) in state.control.timers.drain() {
        let _ = slot.reply.send(Err(DeckRuntimeRejection::Unavailable));
    }
    #[cfg(feature = "context-profiling")]
    {
        eprintln!("CONTEXT-TRACE truncated_turns={}", state.trace_dropped);
        for turn in state.trace {
            turn.emit();
        }
    }
    if let Some(receipt) = receipt {
        let _ = finished.send(Some(receipt));
    }
}

struct OwnerLoopState {
    metrics: DeckRuntimeMetrics,
    pending: VecDeque<Job>,
    active: HashMap<MessageId, Job>,
    control: Controls,
    #[cfg(feature = "context-profiling")]
    trace: Vec<super::profile::Turn>,
    #[cfg(feature = "context-profiling")]
    trace_dropped: usize,
}

impl OwnerLoopState {
    fn new(config: &DeckRuntimeConfig) -> Self {
        Self {
            metrics: DeckRuntimeMetrics::default(),
            pending: VecDeque::new(),
            active: HashMap::new(),
            control: Controls::with_limits(
                usize::from(config.max_active_modules.get()),
                usize::from(config.max_active_timers.get()),
            ),
            #[cfg(feature = "context-profiling")]
            trace: Vec::new(),
            #[cfg(feature = "context-profiling")]
            trace_dropped: 0,
        }
    }
}

fn initialize_gerbil_runtime(
    ready: &std::sync::mpsc::SyncSender<Result<DeckRuntimeMetadata, DeckRuntimeStartupError>>,
) -> Option<GerbilRuntime> {
    // SAFETY: this owner is the only entry point into the linked program.
    let program =
        unsafe { LinkedGerbilProgram::from_linker(super::vm::___LNK_marlin__deck__actor) };
    match GerbilRuntime::initialize_program_single_processor(program) {
        Ok(runtime) => Some(runtime),
        Err(error) => {
            let _ = ready.send(Err(error.into()));
            None
        }
    }
}

fn open_owner_vm<'a>(
    runtime: &'a GerbilRuntime,
    wake: &super::wake::Wake,
    ready: &std::sync::mpsc::SyncSender<Result<DeckRuntimeMetadata, DeckRuntimeStartupError>>,
) -> Option<(DeckVm<'a>, u32)> {
    let processors = match runtime.active_processors() {
        Ok(processors @ 1) => processors,
        Ok(_) => {
            let _ = ready.send(Err(SchemeVmError::Status {
                operation: "Deck single processor",
                code: -1,
            }
            .into()));
            return None;
        }
        Err(error) => {
            let _ = ready.send(Err(error.into()));
            return None;
        }
    };
    let (vm, metadata) = match DeckVm::open(runtime, wake.descriptors()) {
        Ok(vm) => vm,
        Err(error) => {
            let _ = ready.send(Err(error));
            return None;
        }
    };
    if ready.send(Ok(metadata)).is_err() {
        return None;
    }
    Some((vm, processors))
}

fn run_owner_loop(
    config: &DeckRuntimeConfig,
    jobs: &mut mpsc::Receiver<OwnerMessage>,
    stopping: &AtomicBool,
    vm: &mut DeckVm<'_>,
    state: &mut OwnerLoopState,
) -> Option<DeckRuntimeRejection> {
    loop {
        if stopping.load(Ordering::Acquire) {
            jobs.close();
        }
        if let Err(error) = drain_incoming_messages(config, jobs, vm, state) {
            return Some(error);
        }
        match run_owner_turn(config, jobs, vm, state) {
            OwnerTurnControl::Continue => {}
            OwnerTurnControl::Drained => return None,
            OwnerTurnControl::Failed(error) => return Some(error),
        }
    }
}

enum OwnerTurnControl {
    Continue,
    Drained,
    Failed(DeckRuntimeRejection),
}

fn drain_incoming_messages(
    config: &DeckRuntimeConfig,
    jobs: &mut mpsc::Receiver<OwnerMessage>,
    vm: &DeckVm<'_>,
    state: &mut OwnerLoopState,
) -> Result<(), DeckRuntimeRejection> {
    let queue_cap = usize::from(config.queue_capacity.get());
    let batch_cap = usize::from(config.batch_capacity.get());
    let mut control_turn = 0;
    while control_turn < queue_cap
        && state.pending.len() < batch_cap
        && state.active.len() + state.pending.len() < queue_cap
    {
        let Ok(message) = jobs.try_recv() else {
            break;
        };
        control_turn += 1;
        receive(
            message,
            &mut state.pending,
            &mut state.metrics,
            jobs,
            vm,
            &mut state.control,
        )?;
    }
    Ok(())
}

fn run_owner_turn(
    config: &DeckRuntimeConfig,
    jobs: &mpsc::Receiver<OwnerMessage>,
    vm: &mut DeckVm<'_>,
    state: &mut OwnerLoopState,
) -> OwnerTurnControl {
    #[cfg(feature = "context-profiling")]
    let turn_begin = std::time::Instant::now();
    #[cfg(feature = "context-profiling")]
    let gc_before = vm.gc_snapshot().expect("diagnostic snapshot");
    #[cfg(feature = "context-profiling")]
    {
        vm.profile = super::profile::VmStages::default();
    }
    state.metrics.largest_request_batch = state.metrics.largest_request_batch.max(state.pending.len());
    let batch = prepare(&mut state.pending, &mut state.metrics);
    #[cfg(feature = "context-profiling")]
    let submitted_count = batch.len();
    if let Err(failure) = submit_prepared_batch(vm, batch, &mut state.active, &mut state.metrics) {
        return OwnerTurnControl::Failed(failure);
    }
    if let Err(error) = state.control.retire_ready(vm, &state.active, &state.pending) {
        return OwnerTurnControl::Failed(error);
    }
    if jobs.is_closed() && jobs.is_empty() && state.active.is_empty() && state.pending.is_empty() {
        return OwnerTurnControl::Drained;
    }
    let completed = vm.receive(config.batch_capacity);
    #[cfg(feature = "context-profiling")]
    let completed_ages = completed.as_ref().map_or_else(
        |_| Vec::new(),
        |replies| {
            replies
                .completions
                .iter()
                .filter_map(|reply| {
                    state
                        .active
                        .get(&reply.id)
                        .map(|job| (reply.id.0, job.enqueued_at.elapsed().as_micros()))
                })
                .collect()
        },
    );
    let poll_result = completed.and_then(|poll| {
        state.control.validate_timers(&poll.timers)?;
        retire(&mut state.active, poll.completions, &mut state.metrics)?;
        state.control.publish_timers(poll.timers);
        Ok(())
    });
    if let Err(failure) = poll_result {
        return OwnerTurnControl::Failed(failure);
    }
    #[cfg(feature = "context-profiling")]
    {
        let gc_after = vm.gc_snapshot().expect("diagnostic snapshot");
        if state.trace.len() < 65536 {
            state.trace.push(super::profile::Turn {
                elapsed_us: turn_begin.elapsed().as_micros(),
                submitted: submitted_count,
                completed: completed_ages,
                gc_count: gc_after[0] - gc_before[0],
                gc_wall_us: (gc_after[1] - gc_before[1]) * 1e6,
                heap_live_bytes: gc_after[2],
                stages: std::mem::take(&mut vm.profile),
            });
        } else {
            state.trace_dropped += 1;
        }
    }
    OwnerTurnControl::Continue
}

fn submit_prepared_batch(
    vm: &mut DeckVm<'_>,
    batch: Vec<Job>,
    active: &mut HashMap<MessageId, Job>,
    metrics: &mut DeckRuntimeMetrics,
) -> Result<(), DeckRuntimeRejection> {
    if batch.is_empty() {
        return Ok(());
    }
    let requests: Vec<_> = batch.iter().map(|job| (job.module, &job.request)).collect();
    match vm.submit(&requests) {
        Ok(ids) if valid_ids(&ids, active) => {
            active.extend(ids.into_iter().zip(batch));
            Ok(())
        }
        result => {
            let failure = result
                .err()
                .unwrap_or(DeckRuntimeRejection::InvalidProjection);
            for job in batch {
                finish(job, Err(failure.clone()), metrics);
            }
            Err(failure)
        }
    }
}

fn drain_remaining_jobs(
    active: &mut HashMap<MessageId, Job>,
    pending: &mut VecDeque<Job>,
    failure: DeckRuntimeRejection,
    metrics: &mut DeckRuntimeMetrics,
) {
    for (_, job) in active.drain() {
        finish(job, Err(failure.clone()), metrics);
    }
    for job in pending.drain(..) {
        finish(job, Err(failure.clone()), metrics);
    }
}

struct TimerSlot {
    module: DeckModuleInstanceId,
    reply: tokio::sync::oneshot::Sender<Result<DeckTimerReceipt, DeckRuntimeRejection>>,
}
struct Controls {
    next_module: u64,
    next_timer: u64,
    max_active_modules: usize,
    max_active_timers: usize,
    modules: HashSet<DeckModuleInstanceId>,
    timers: HashMap<DeckTimerId, TimerSlot>,
    retiring: Vec<Arc<super::ModuleState>>,
}
impl Controls {
    #[cfg(test)]
    fn new() -> Self {
        Self::with_limits(DEFAULT_MAX_ACTIVE_MODULES, DEFAULT_MAX_ACTIVE_TIMERS)
    }
    fn with_limits(max_active_modules: usize, max_active_timers: usize) -> Self {
        Self {
            next_module: 2,
            next_timer: 1,
            max_active_modules: max_active_modules.max(1),
            max_active_timers: max_active_timers.max(1),
            modules: HashSet::from([DeckModuleInstanceId(std::num::NonZeroU64::MIN)]),
            timers: HashMap::new(),
            retiring: Vec::new(),
        }
    }
    fn retire_ready(
        &mut self,
        vm: &DeckVm<'_>,
        active: &HashMap<MessageId, Job>,
        pending: &VecDeque<Job>,
    ) -> Result<(), DeckRuntimeRejection> {
        let mut index = 0;
        while index < self.retiring.len() {
            let module = self.retiring[index].id;
            if active
                .values()
                .chain(pending.iter())
                .any(|job| job.module == module)
            {
                index += 1;
                continue;
            }
            let receipt = vm.retire_module(module)?;
            let timer_count = self
                .timers
                .values()
                .filter(|slot| slot.module == module)
                .count();
            if receipt.timers_retired != timer_count as u64 {
                return Err(DeckRuntimeRejection::InvalidProjection);
            }
            let timers: Vec<_> = self
                .timers
                .iter()
                .filter_map(|(id, slot)| (slot.module == module).then_some(*id))
                .collect();
            for timer in timers {
                let slot = self.timers.remove(&timer).expect("owned Module timer");
                let _ = slot.reply.send(Err(DeckRuntimeRejection::ModuleRetired));
            }
            // Native clocks/Actors have joined before the receipt becomes observable.
            self.modules.remove(&module);
            self.retiring
                .swap_remove(index)
                .finished
                .send_replace(Some(receipt));
        }
        Ok(())
    }
    fn validate_timers(&self, receipts: &[DeckTimerReceipt]) -> Result<(), DeckRuntimeRejection> {
        let unique: HashSet<_> = receipts.iter().map(|receipt| receipt.timer).collect();
        if unique.len() != receipts.len()
            || receipts.iter().any(|receipt| {
                self.timers
                    .get(&receipt.timer)
                    .is_none_or(|slot| slot.module != receipt.module)
            })
        {
            return Err(DeckRuntimeRejection::InvalidProjection);
        }
        Ok(())
    }
    fn publish_timers(&mut self, receipts: Vec<DeckTimerReceipt>) {
        for receipt in receipts {
            let slot = self
                .timers
                .remove(&receipt.timer)
                .expect("validated timer ownership");
            let _ = slot.reply.send(Ok(receipt));
        }
    }
}
fn receive(
    message: OwnerMessage,
    pending: &mut VecDeque<Job>,
    metrics: &mut DeckRuntimeMetrics,
    jobs: &mut mpsc::Receiver<OwnerMessage>,
    vm: &DeckVm<'_>,
    control: &mut Controls,
) -> Result<(), DeckRuntimeRejection> {
    match message {
        OwnerMessage::Admit(job) => {
            metrics.requests_received += 1;
            if !control.modules.contains(&job.module) {
                finish(job, Err(DeckRuntimeRejection::InvalidProjection), metrics);
                return Err(DeckRuntimeRejection::InvalidProjection);
            }
            pending.push_back(job);
        }
        OwnerMessage::Stop => jobs.close(),
        OwnerMessage::Activate(reply) => {
            if reply.is_closed() {
                return Ok(());
            }
            if control.modules.len() >= control.max_active_modules {
                let _ = reply.send(Err(DeckRuntimeRejection::Backpressure));
                return Ok(());
            }
            let id = DeckModuleInstanceId(
                std::num::NonZeroU64::new(control.next_module)
                    .ok_or(DeckRuntimeRejection::InvalidProjection)?,
            );
            control.next_module = control
                .next_module
                .checked_add(1)
                .ok_or(DeckRuntimeRejection::InvalidProjection)?;
            vm.activate(id)?;
            if reply.send(Ok(super::ModuleState::new(id))).is_err() {
                vm.retire_module(id)?;
            } else {
                control.modules.insert(id);
            }
        }
        OwnerMessage::Retire(state) => {
            if !control.modules.contains(&state.id)
                || control.retiring.iter().any(|old| old.id == state.id)
            {
                return Err(DeckRuntimeRejection::InvalidProjection);
            }
            control.retiring.push(state);
        }
        OwnerMessage::Timer {
            module,
            delay_us,
            reply,
        } => {
            if !control.modules.contains(&module) {
                let _ = reply.send(Err(DeckRuntimeRejection::ModuleRetired));
                return Ok(());
            }
            if delay_us == 0 || delay_us > MAX_TIMER_DELAY_US {
                let _ = reply.send(Err(DeckRuntimeRejection::TimerDelay));
                return Ok(());
            }
            if control.timers.len() >= control.max_active_timers {
                let _ = reply.send(Err(DeckRuntimeRejection::Backpressure));
                return Ok(());
            }
            let timer = DeckTimerId(
                std::num::NonZeroU64::new(control.next_timer)
                    .ok_or(DeckRuntimeRejection::InvalidProjection)?,
            );
            control.next_timer = control
                .next_timer
                .checked_add(1)
                .ok_or(DeckRuntimeRejection::InvalidProjection)?;
            vm.arm(module, timer, delay_us)?;
            control.timers.insert(timer, TimerSlot { module, reply });
        }
    }
    Ok(())
}

/// Prepare a text-bounded FIFO prefix and retire cancellation before VM entry.
pub(super) fn prepare(pending: &mut VecDeque<Job>, metrics: &mut DeckRuntimeMetrics) -> Vec<Job> {
    let mut batch = Vec::<Job>::new();
    let mut bytes = 0;
    while let Some(job) = pending.front() {
        if let Err(error) = job.check_active() {
            finish(pending.pop_front().unwrap(), Err(error), metrics);
            continue;
        }
        // Match DeckVm::submit: only consecutive requests for the same Module
        // and the same immutable Scope allocation share one wire envelope.
        let additional = if batch.last().is_some_and(|previous| {
            previous.module == job.module
                && Arc::ptr_eq(previous.request.scope(), job.request.scope())
        }) {
            job.request.turn().text_bytes()
        } else {
            job.request.text_bytes()
        };
        if bytes + additional > CONTEXT_BATCH_MAX_TEXT_BYTES {
            break;
        }
        bytes += additional;
        batch.push(pending.pop_front().unwrap());
    }
    if !batch.is_empty() {
        metrics.scheme_batches += 1;
        metrics.scheme_items += batch.len() as u64;
        metrics.largest_scheme_batch = metrics.largest_scheme_batch.max(batch.len());
    }
    batch
}

fn valid_ids(ids: &[MessageId], active: &HashMap<MessageId, Job>) -> bool {
    let unique: HashSet<_> = ids.iter().collect();
    unique.len() == ids.len() && ids.iter().all(|id| id.0 != 0 && !active.contains_key(id))
}

/// Validate the complete reply window before publishing any client outcome.
pub(super) fn retire(
    active: &mut HashMap<MessageId, Job>,
    replies: Vec<Completion>,
    metrics: &mut DeckRuntimeMetrics,
) -> Result<(), DeckRuntimeRejection> {
    let unique: HashSet<_> = replies.iter().map(|reply| reply.id).collect();
    if unique.len() != replies.len() || replies.iter().any(|reply| !active.contains_key(&reply.id))
    {
        return Err(DeckRuntimeRejection::InvalidProjection);
    }
    for reply in replies {
        let job = active.remove(&reply.id).expect("validated reply identity");
        finish(job, reply.outcome, metrics);
    }
    Ok(())
}

fn finish(job: Job, result: Outcome, metrics: &mut DeckRuntimeMetrics) {
    let result = job.check_active().and(result);
    match &result {
        Ok(_) => metrics.requests_succeeded += 1,
        Err(DeckRuntimeRejection::Cancelled) => metrics.requests_cancelled += 1,
        Err(DeckRuntimeRejection::Deadline) => metrics.requests_expired += 1,
        Err(_) => metrics.requests_failed += 1,
    }
    let _ = job.reply.send(result);
}

#[cfg(test)]
#[path = "../../tests/unit/module_events.rs"]
mod tests;
