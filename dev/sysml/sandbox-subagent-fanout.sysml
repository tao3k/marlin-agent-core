// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

package MarlinSandboxSubagentFanout {
    private import ScalarValues::*;

    doc /* OpenSysML v2 architecture and requirement model for RFC 40.186:
           Declarative NONO Sandbox Closure and Dynamic Shared-Context SubAgent
           Fan-Out. Models Nix-style immutable Scheme POO closure declaration,
           capability attenuation inside NONO, workload-aware scheduling
           (parallel smoke tests vs serialized-pinned benchmarks), per-worker
           writable scratch isolation, fencing-epoch receipt reconciliation,
           and taint-gated atomic barrier writeback into Shared Context and
           AITIA Org dossiers. */

    enum def SandboxScheduleMode {
        enum parallelMatrix;
        enum serializedPinned;
    }

    enum def SandboxClosurePhase {
        enum declared;
        enum admitted;
        enum active;
        enum barrierCommitting;
        enum retired;
        enum aborted;
    }

    enum def SubAgentWorkerStatus {
        enum queued;
        enum running;
        enum completed;
        enum failed;
        enum cancelled;
    }

    attribute def SandboxClosureSpec {
        attribute closureDigest : String;
        attribute kvPrefixDigest : String;
        attribute baseContextCut : Integer;
        attribute aclEpoch : Integer;
        attribute maxScopeRank : Integer;
        attribute networkBlocked : Boolean;
        attribute scheduleMode : SandboxScheduleMode;
        attribute maxConcurrency : Integer;
        doc /* Immutable declarative NONO closure specification frozen before
               any dynamic SubAgent spawns. Children may only attenuate scope,
               network, and budget slots; escalation is rejected fail-closed. */
    }

    attribute def SubAgentFanoutState {
        attribute closurePhase : SandboxClosurePhase;
        attribute trunkContextCut : Integer;
        attribute runningWorkers : Integer;
        attribute activeScratchDirs : Integer;
        attribute committedReceipts : Integer;
        attribute quarantinedReceipts : Integer;
        attribute hasFailureDefeater : Boolean;
        attribute disclosureDepth : Integer;
        doc /* Runtime fan-out coordination state enforcing quota bounds,
               serialized benchmark exclusivity, taint quarantine, L3 defeater
               disclosure floor, and zero leaked scratch custody on exit. */
    }

    part <'MAR-SBF-A01'> target {
        part labSandboxLibrary {
            doc /* `tao3k/agentic-ai-lab/modules/sandbox`: single canonical
                   Yuanxu Sandbox library (`identity: 'sandbox`) owning shared
                   POO `sandbox-profile`, resource contracts, closure freeze,
                   capability attenuation, and opt-in features `+nono`,
                   `+docker`, `+cube`, and `+fanout`, replacing the legacy
                   fragmented sandbox directories. */
        }
        part marlinAgentToolingSandbox {
            doc /* `scheme/agent-tooling/` (`(agent-tooling +sandbox)` in
                   `scheme/init.ss`): first-class Marlin Yuanxu module whose
                   `+sandbox` feature inherits `LabSandbox` (`+nono +fanout`),
                   composing `ReproNonoProfile.`, `CompilerSutNonoProfile.`,
                   `SmokeMatrixNonoProfile.`, and `BenchmarkSweepNonoProfile.`
                   and projecting rooted C-ABI vectors (zero JSON in Scheme). */
        }
        part rustProtocolContract {
            doc /* `marlin-agent-protocol`: owns typed domain newtypes for
                   `SandboxClosureDigest`, `SandboxFanoutPlan`, `SubAgentWorkerId`,
                   `SandboxScheduleMode`, `SubAgentReceipt`, and
                   `FanoutBarrierCommitReceipt`. */
        }
        part nonoSandboxHost {
            doc /* Materializes one read-only NONO kernel sandbox closure and
                   enforces Slice 52 Lethal-Trifecta admission and per-worker
                   writable scratch/worktree confinement. */
        }
        part taskActorFanoutScheduler {
            doc /* `marlin-agent-runtime::task_actor` +
                   `marlin-agent-kernel::task_actor_executor`: admits LLM
                   dynamic fan-out proposals under `GovernanceAdmissionGate`,
                   `ExecutionCircuitBreaker`, and `RuntimeProcessBudget`,
                   enforcing `parallelMatrix` vs `serializedPinned` rules. */
        }
        part sharedContextBarrierSink {
            doc /* `marlin-agent-context::shared_scope` +
                   `marlin-agent-graph::governed_context`: binds shared frozen
                   `(kvPrefixDigest, baseContextCut, aclEpoch)`, enforces CaMeL
                   taint and MINJA quarantine, and commits validated receipts
                   atomically to `baseContextCut + 1`. */
        }
        part aitiaOrgWitnessProjector {
            doc /* Projects the committed barrier matrix at L1 summary depth
                   into the parent Agent and AITIA Org dossier, elevating failed
                   scenarios and active defeaters to L3 disclosure. */
        }

        dependency toolingToLabSandbox from marlinAgentToolingSandbox to labSandboxLibrary;
        dependency dslToProtocol from marlinAgentToolingSandbox to rustProtocolContract;
        dependency protocolToNono from rustProtocolContract to nonoSandboxHost;
        dependency protocolToScheduler from rustProtocolContract to taskActorFanoutScheduler;
        dependency schedulerToNono from taskActorFanoutScheduler to nonoSandboxHost;
        dependency schedulerToBarrier from taskActorFanoutScheduler to sharedContextBarrierSink;
        dependency barrierToAitia from sharedContextBarrierSink to aitiaOrgWitnessProjector;
    }

    state def SandboxFanoutLifecycle {
        doc /* Lifecycle of one declarative NONO Sandbox Closure across dynamic SubAgent fan-out and atomic barrier commit. */
        entry; then declared;

        state declared;
        state admitted;
        state active;
        state barrierCommitting;
        state retired;
        state aborted;

        transition admitClosure first declared then admitted;
        transition rejectClosure first declared then aborted;
        transition startFanout first admitted then active;
        transition enterBarrier first active then barrierCommitting;
        transition commitAndRetire first barrierCommitting then retired;
        transition abortActive first active then aborted;
        transition abortAdmitted first admitted then aborted;
    }

    action def ExecuteSandboxFanout {
        in closure : SandboxClosureSpec;
        out finalState : SubAgentFanoutState;

        action freezeClosureDigest;
        action admitNonoAndLethalTrifecta;
        action bindSharedContextReadCut;
        action admitDynamicFanoutPlan;
        action executeAttenuatedSubAgents;
        action reconcileFencingReceipts;
        action quarantineTaintedOutputs;
        action commitBarrierContextCut;
        action reapWorkersAndReleaseScratch;

        first freezeClosureDigest;
        then admitNonoAndLethalTrifecta;
        then bindSharedContextReadCut;
        then admitDynamicFanoutPlan;
        then executeAttenuatedSubAgents;
        then reconcileFencingReceipts;
        then quarantineTaintedOutputs;
        then commitBarrierContextCut;
        then reapWorkersAndReleaseScratch;
    }

    requirement <'MAR-SBF-R01'> declarativeClosureCapabilityAttenuation {
        doc /* The outer NONO Sandbox Closure digest is frozen before fan-out.
               Dynamic child SubAgents may only attenuate FS, network, context
               scope, and timeout budgets; escalation or Slice 52
               Lethal-Trifecta violation is rejected fail-closed. */
    }
    requirement <'MAR-SBF-R02'> zeroCopySharedContextBindingAndAclFencing {
        doc /* All dynamic SubAgents in a fan-out share one immutable frozen
               `(kvPrefixDigest, baseContextCut, aclEpoch)` without duplicating
               trunk state; advancing or revoking `aclEpoch` immediately fences
               stale child context reads and writes. */
    }
    requirement <'MAR-SBF-R03'> boundedFanoutAndBenchmarkExclusivity {
        doc /* Dynamic LLM fan-out proposals are admitted within bounded
               `maxConcurrency` and circuit-breaker quotas. Under
               `serializedPinned` mode for performance benchmarks, at most one
               worker runs per exclusive slot to prevent CPU/cache interference. */
    }
    requirement <'MAR-SBF-R04'> perWorkerScratchIsolationAndFencingReceipts {
        doc /* Each child TaskActor writes solely to an isolated ephemeral
               scratch directory and emits a receipt matched against
               `(closureDigest, workerId, fencingEpoch)`; stale, cancelled, or
               foreign receipts are discarded fail-closed. */
    }
    requirement <'MAR-SBF-R05'> taintGatedAtomicBarrierContextCommit {
        doc /* Child SubAgents never mutate `trunkContextCut` mid-flight. Valid
               receipts pass CaMeL taint and MINJA quarantine before a single
               atomic barrier commit advances `trunkContextCut` by 1 and floors
               parent disclosure at L3 whenever a failure defeater is present. */
    }
    requirement <'MAR-SBF-R06'> boundedTeardownAndScratchCustody {
        doc /* A NONO Sandbox Closure cannot retire while any child worker or
               ephemeral scratch directory remains live, including on timeout
               or operator E-Stop abort. */
    }
}
