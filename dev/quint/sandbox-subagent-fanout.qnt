// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

// RFC 40.186 (MAR-SBF-R01 .. MAR-SBF-R06):
// Formal state-machine specification for Declarative NONO Sandbox Closure &
// Dynamic Shared-Context SubAgent Fan-Out.
//
// Three cohesive modules cover:
//   1. sandboxClosureAttenuation      (MAR-SBF-R01, MAR-SBF-R02)
//   2. sandboxFanoutScheduling        (MAR-SBF-R03, MAR-SBF-R04, MAR-SBF-R06)
//   3. sandboxBarrierContextWriteback (MAR-SBF-R02, MAR-SBF-R05)

module sandboxClosureAttenuation {
  type State = {
    closureFrozen: bool,
    networkBlocked: bool,
    // 0=Private, 1=DirectMessage, 2=Channel, 3=Workspace
    maxScopeRank: int,
    aclEpoch: int,
    lethalTrifectaSafe: bool,
    activeWorkers: int,
    minChildAclEpoch: int,
    maxChildScopeRank: int,
    anyChildNetworkOpened: bool,
    capabilityEscalated: bool,
    staleAclAccessAccepted: bool,
  }

  var c: State

  pure val maxWorkers = 4

  action init = {
    nondet netBlocked = Set(true, false).oneOf()
    nondet scopeRank = Set(1, 2, 3).oneOf()
    c' = {
      closureFrozen: false,
      networkBlocked: netBlocked,
      maxScopeRank: scopeRank,
      aclEpoch: 1,
      lethalTrifectaSafe: true,
      activeWorkers: 0,
      minChildAclEpoch: 1,
      maxChildScopeRank: 0,
      anyChildNetworkOpened: false,
      capabilityEscalated: false,
      staleAclAccessAccepted: false,
    }
  }

  action initBlockedChannel = c' = {
    closureFrozen: false,
    networkBlocked: true,
    maxScopeRank: 2,
    aclEpoch: 1,
    lethalTrifectaSafe: true,
    activeWorkers: 0,
    minChildAclEpoch: 1,
    maxChildScopeRank: 0,
    anyChildNetworkOpened: false,
    capabilityEscalated: false,
    staleAclAccessAccepted: false,
  }

  action freezeClosure = all {
    not(c.closureFrozen),
    c' = c.with("closureFrozen", true),
  }

  // Dynamic child spawn inside NONO must attenuate (<= scope, >= network block)
  // and bind to the current ACL epoch under a clean Lethal-Trifecta gate.
  action spawnAttenuatedWorker(requestedScope: int, requestedNetBlocked: bool): bool = all {
    c.closureFrozen,
    c.lethalTrifectaSafe,
    c.activeWorkers < maxWorkers,
    requestedScope >= 0,
    requestedScope <= c.maxScopeRank,
    if (c.networkBlocked) requestedNetBlocked else true,
    val nextMaxChildScope = if (requestedScope > c.maxChildScopeRank) requestedScope else c.maxChildScopeRank
    val nextMinEpoch = if (c.activeWorkers == 0) c.aclEpoch else c.minChildAclEpoch
    c' = c
      .with("activeWorkers", c.activeWorkers + 1)
      .with("maxChildScopeRank", nextMaxChildScope)
      .with("minChildAclEpoch", nextMinEpoch)
      .with("anyChildNetworkOpened", c.anyChildNetworkOpened or not(requestedNetBlocked))
  }

  // Revoking ACL epoch immediately fences all older workers from context access.
  action revokeAclEpoch = all {
    c.closureFrozen,
    c.aclEpoch < 4,
    c' = c
      .with("aclEpoch", c.aclEpoch + 1)
      .with("activeWorkers", 0)
      .with("minChildAclEpoch", c.aclEpoch + 1),
  }

  // Access check for a worker carrying `workerEpoch`. Stale epochs are rejected.
  action accessSharedContext(workerEpoch: int): bool = all {
    c.closureFrozen,
    workerEpoch >= 1,
    workerEpoch <= 4,
    if (workerEpoch == c.aclEpoch and c.activeWorkers > 0) {
      c' = c
    } else {
      // Fail-closed rejection leaves state unchanged.
      c' = c
    }
  }

  // Flag a Lethal-Trifecta hazard before spawn; subsequent spawns are denied.
  action detectLethalTrifecta = all {
    c.closureFrozen,
    c.activeWorkers == 0,
    c.lethalTrifectaSafe,
    c' = c.with("lethalTrifectaSafe", false),
  }

  action step = any {
    freezeClosure,
    nondet rs = oneOf(Set(0, 1, 2, 3))
    nondet rnb = oneOf(Set(true, false))
    spawnAttenuatedWorker(rs, rnb),
    revokeAclEpoch,
    nondet we = oneOf(Set(1, 2, 3, 4))
    accessSharedContext(we),
    detectLethalTrifecta,
  }

  val safe = all {
    c.aclEpoch >= 1,
    c.activeWorkers >= 0 and c.activeWorkers <= maxWorkers,
    not(c.capabilityEscalated),
    not(c.staleAclAccessAccepted),
    c.maxChildScopeRank <= c.maxScopeRank,
    if (c.networkBlocked) not(c.anyChildNetworkOpened) else true,
    if (c.activeWorkers > 0) (c.closureFrozen and c.lethalTrifectaSafe and c.minChildAclEpoch == c.aclEpoch) else true,
  }

  // Negative controls: each mutation MUST violate `safe`.
  action escalateChildCapability = all {
    c.closureFrozen,
    c' = c
      .with("maxChildScopeRank", c.maxScopeRank + 1)
      .with("capabilityEscalated", true),
  }

  action dispatchUnderLethalTrifecta = all {
    c.closureFrozen,
    c' = c
      .with("lethalTrifectaSafe", false)
      .with("activeWorkers", if (c.activeWorkers < maxWorkers) c.activeWorkers + 1 else c.activeWorkers),
  }

  action acceptStaleAclAccess = all {
    c.closureFrozen,
    c.aclEpoch > 1,
    c' = c.with("staleAclAccessAccepted", true),
  }

  action capabilityEscalationMutation = any { step, escalateChildCapability }
  action lethalTrifectaDispatchMutation = any { step, dispatchUnderLethalTrifecta }
  action staleAclEpochAccessMutation = any { step, acceptStaleAclAccess }

  run attenuatedSpawnAndAclRevocationTest =
    initBlockedChannel
      .then(freezeClosure)
      .then(spawnAttenuatedWorker(1, true))
      .then(spawnAttenuatedWorker(2, true))
      .then(revokeAclEpoch)
      .then(accessSharedContext(1))
      .expect(safe and c.aclEpoch == 2 and c.activeWorkers == 0)

  run lethalTrifectaBlocksNewSpawnsTest =
    initBlockedChannel
      .then(freezeClosure)
      .then(detectLethalTrifecta)
      .expect(safe and not(c.lethalTrifectaSafe) and c.activeWorkers == 0)
}

module sandboxFanoutScheduling {
  type State = {
    // "admitted" | "active" | "retired" | "aborted"
    phase: str,
    // "parallel-matrix" | "serialized-pinned"
    scheduleMode: str,
    maxConcurrency: int,
    queuedWorkers: int,
    runningWorkers: int,
    completedWorkers: int,
    cancelledWorkers: int,
    activeScratchDirs: int,
    fencingEpoch: int,
    acceptedReceipts: int,
    staleReceiptAccepted: bool,
  }

  var f: State

  pure val maxFanout = 5

  action init = {
    nondet mode = Set("parallel-matrix", "serialized-pinned").oneOf()
    nondet proposed = Set(1, 2, 3, 4, 5).oneOf()
    f' = {
      phase: "admitted",
      scheduleMode: mode,
      maxConcurrency: 3,
      queuedWorkers: proposed,
      runningWorkers: 0,
      completedWorkers: 0,
      cancelledWorkers: 0,
      activeScratchDirs: 0,
      fencingEpoch: 1,
      acceptedReceipts: 0,
      staleReceiptAccepted: false,
    }
  }

  action initParallel = f' = {
    phase: "admitted",
    scheduleMode: "parallel-matrix",
    maxConcurrency: 3,
    queuedWorkers: 4,
    runningWorkers: 0,
    completedWorkers: 0,
    cancelledWorkers: 0,
    activeScratchDirs: 0,
    fencingEpoch: 1,
    acceptedReceipts: 0,
    staleReceiptAccepted: false,
  }

  action initBenchmark = f' = {
    phase: "admitted",
    scheduleMode: "serialized-pinned",
    maxConcurrency: 3,
    queuedWorkers: 3,
    runningWorkers: 0,
    completedWorkers: 0,
    cancelledWorkers: 0,
    activeScratchDirs: 0,
    fencingEpoch: 1,
    acceptedReceipts: 0,
    staleReceiptAccepted: false,
  }

  def effectiveConcurrencyLimit =
    if (f.scheduleMode == "serialized-pinned") 1 else f.maxConcurrency

  action startWorker = all {
    f.phase == "admitted" or f.phase == "active",
    f.queuedWorkers > 0,
    f.runningWorkers < effectiveConcurrencyLimit,
    f' = f
      .with("phase", "active")
      .with("queuedWorkers", f.queuedWorkers - 1)
      .with("runningWorkers", f.runningWorkers + 1)
      .with("activeScratchDirs", f.activeScratchDirs + 1),
  }

  action completeWorker(receiptEpoch: int): bool = all {
    f.phase == "active",
    f.runningWorkers > 0,
    receiptEpoch >= 1,
    receiptEpoch <= 6,
    if (receiptEpoch == f.fencingEpoch) {
      f' = f
        .with("runningWorkers", f.runningWorkers - 1)
        .with("completedWorkers", f.completedWorkers + 1)
        .with("activeScratchDirs", f.activeScratchDirs - 1)
        .with("acceptedReceipts", f.acceptedReceipts + 1)
    } else {
      // Stale-epoch receipt is ignored fail-closed without mutating acceptedReceipts.
      f' = f
    }
  }

  // Operator E-Stop or timeout advances fencingEpoch, reaps running workers,
  // drops queued work, and releases all scratch dirs.
  action abortAndReapAll = all {
    f.phase == "admitted" or f.phase == "active",
    f.fencingEpoch < 6,
    f' = f
      .with("phase", "aborted")
      .with("cancelledWorkers", f.cancelledWorkers + f.runningWorkers + f.queuedWorkers)
      .with("queuedWorkers", 0)
      .with("runningWorkers", 0)
      .with("activeScratchDirs", 0)
      .with("fencingEpoch", f.fencingEpoch + 1),
  }

  // Closure may retire only once all queued and running workers have drained
  // and every scratch directory has been released.
  action retireClosure = all {
    f.phase == "active",
    f.queuedWorkers == 0,
    f.runningWorkers == 0,
    f.activeScratchDirs == 0,
    f' = f.with("phase", "retired"),
  }

  action stutterTerminal = all {
    f.phase == "retired" or f.phase == "aborted",
    f' = f,
  }

  action step = any {
    startWorker,
    nondet ep = oneOf(Set(1, 2, 3, 4, 5, 6))
    completeWorker(ep),
    abortAndReapAll,
    retireClosure,
    stutterTerminal,
  }

  val safe = all {
    f.queuedWorkers >= 0,
    f.runningWorkers >= 0,
    f.runningWorkers <= f.maxConcurrency,
    if (f.scheduleMode == "serialized-pinned") f.runningWorkers <= 1 else true,
    f.activeScratchDirs == f.runningWorkers,
    not(f.staleReceiptAccepted),
    (f.phase == "retired" or f.phase == "aborted") implies
      (f.runningWorkers == 0 and f.queuedWorkers == 0 and f.activeScratchDirs == 0),
    f.completedWorkers + f.cancelledWorkers + f.runningWorkers + f.queuedWorkers <= maxFanout,
  }

  // Negative controls: each mutation MUST violate `safe`.
  action exceedQuota = all {
    f.phase == "active",
    f' = f
      .with("runningWorkers", f.maxConcurrency + 1)
      .with("activeScratchDirs", f.maxConcurrency + 1),
  }

  action violateBenchmarkExclusivity = all {
    f.scheduleMode == "serialized-pinned",
    f.phase == "active",
    f.runningWorkers == 1,
    f' = f
      .with("runningWorkers", 2)
      .with("activeScratchDirs", 2),
  }

  action acceptStaleWorkerReceipt = all {
    f.phase == "aborted",
    f' = f
      .with("acceptedReceipts", f.acceptedReceipts + 1)
      .with("staleReceiptAccepted", true),
  }

  action retireWhileWorkersLive = all {
    f.runningWorkers > 0,
    f' = f.with("phase", "retired"),
  }

  action exceedConcurrencyQuotaMutation = any { step, exceedQuota }
  action benchmarkConcurrencyInterferenceMutation = any { step, violateBenchmarkExclusivity }
  action staleWorkerReceiptAcceptMutation = any { step, acceptStaleWorkerReceipt }
  action retireWithLeakedWorkerMutation = any { step, retireWhileWorkersLive }

  run parallelSmokeMatrixDrainAndRetireTest =
    initParallel
      .then(startWorker)
      .then(startWorker)
      .then(startWorker)
      .then(completeWorker(1))
      .then(startWorker)
      .then(completeWorker(1))
      .then(completeWorker(1))
      .then(completeWorker(1))
      .then(retireClosure)
      .expect(safe and f.phase == "retired" and f.completedWorkers == 4 and f.activeScratchDirs == 0)

  run serializedBenchmarkExclusivityAndEstopTest =
    initBenchmark
      .then(startWorker)
      .then(completeWorker(1))
      .then(startWorker)
      .then(abortAndReapAll)
      .expect(safe and f.phase == "aborted" and f.runningWorkers == 0 and f.activeScratchDirs == 0 and f.fencingEpoch == 2)
}

module sandboxBarrierContextWriteback {
  type State = {
    baseContextCut: int,
    trunkContextCut: int,
    totalWorkers: int,
    settledWorkers: int,
    cleanStaged: int,
    taintedQuarantined: int,
    taintedPromoted: bool,
    hasFailureDefeater: bool,
    // 0=L0, 1=L1, 2=L2, 3=L3
    disclosureDepth: int,
    barrierCommitted: bool,
    commitCount: int,
  }

  var b: State

  action init = {
    nondet workers = Set(1, 2, 3).oneOf()
    b' = {
      baseContextCut: 1,
      trunkContextCut: 1,
      totalWorkers: workers,
      settledWorkers: 0,
      cleanStaged: 0,
      taintedQuarantined: 0,
      taintedPromoted: false,
      hasFailureDefeater: false,
      disclosureDepth: 1,
      barrierCommitted: false,
      commitCount: 0,
    }
  }

  action initThreeWorkers = b' = {
    baseContextCut: 1,
    trunkContextCut: 1,
    totalWorkers: 3,
    settledWorkers: 0,
    cleanStaged: 0,
    taintedQuarantined: 0,
    taintedPromoted: false,
    hasFailureDefeater: false,
    disclosureDepth: 1,
    barrierCommitted: false,
    commitCount: 0,
  }

  // A child stages a clean passing receipt; trunkContextCut MUST NOT advance yet.
  action stageCleanPassReceipt = all {
    not(b.barrierCommitted),
    b.settledWorkers < b.totalWorkers,
    b' = b
      .with("settledWorkers", b.settledWorkers + 1)
      .with("cleanStaged", b.cleanStaged + 1),
  }

  // A child stages a clean failing receipt (active defeater); forces L3 on commit.
  action stageFailureDefeaterReceipt = all {
    not(b.barrierCommitted),
    b.settledWorkers < b.totalWorkers,
    b' = b
      .with("settledWorkers", b.settledWorkers + 1)
      .with("cleanStaged", b.cleanStaged + 1)
      .with("hasFailureDefeater", true),
  }

  // A child produces untrusted tainted output; CaMeL/MINJA quarantine isolates it
  // instead of promoting it into trusted parent context.
  action quarantineTaintedReceipt = all {
    not(b.barrierCommitted),
    b.settledWorkers < b.totalWorkers,
    b' = b
      .with("settledWorkers", b.settledWorkers + 1)
      .with("taintedQuarantined", b.taintedQuarantined + 1),
  }

  // Single atomic barrier commit once all workers have settled.
  // Parent reads compact L1 matrix if all passed, or L3 floor if any defeater exists.
  action commitBarrierToSharedContext = all {
    not(b.barrierCommitted),
    b.settledWorkers == b.totalWorkers,
    val nextDepth = if (b.hasFailureDefeater) 3 else 1
    b' = b
      .with("barrierCommitted", true)
      .with("commitCount", b.commitCount + 1)
      .with("trunkContextCut", b.baseContextCut + 1)
      .with("disclosureDepth", nextDepth),
  }

  action stutterCommitted = all {
    b.barrierCommitted,
    b' = b,
  }

  action step = any {
    stageCleanPassReceipt,
    stageFailureDefeaterReceipt,
    quarantineTaintedReceipt,
    commitBarrierToSharedContext,
    stutterCommitted,
  }

  val safe = all {
    b.settledWorkers <= b.totalWorkers,
    b.cleanStaged + b.taintedQuarantined == b.settledWorkers,
    not(b.taintedPromoted),
    b.commitCount <= 1,
    if (not(b.barrierCommitted))
      (b.trunkContextCut == b.baseContextCut and b.commitCount == 0)
    else
      (b.settledWorkers == b.totalWorkers
        and b.trunkContextCut == b.baseContextCut + 1
        and b.commitCount == 1),
    if (b.barrierCommitted and b.hasFailureDefeater) b.disclosureDepth >= 3 else true,
  }

  // Negative controls: each mutation MUST violate `safe`.
  action mutateTrunkMidFlight = all {
    not(b.barrierCommitted),
    b.settledWorkers < b.totalWorkers,
    b' = b.with("trunkContextCut", b.trunkContextCut + 1),
  }

  action promoteTaintedWithoutQuarantine = all {
    not(b.barrierCommitted),
    b.settledWorkers < b.totalWorkers,
    b' = b
      .with("settledWorkers", b.settledWorkers + 1)
      .with("cleanStaged", b.cleanStaged + 1)
      .with("taintedPromoted", true),
  }

  action doubleCommitBarrier = all {
    b.barrierCommitted,
    b' = b
      .with("commitCount", b.commitCount + 1)
      .with("trunkContextCut", b.trunkContextCut + 1),
  }

  action commitDefeaterBelowL3 = all {
    not(b.barrierCommitted),
    b.settledWorkers == b.totalWorkers,
    b.hasFailureDefeater,
    b' = b
      .with("barrierCommitted", true)
      .with("commitCount", b.commitCount + 1)
      .with("trunkContextCut", b.baseContextCut + 1)
      .with("disclosureDepth", 2),
  }

  action midFlightTrunkMutation = any { step, mutateTrunkMidFlight }
  action taintedReceiptCommitMutation = any { step, promoteTaintedWithoutQuarantine }
  action doubleBarrierCommitMutation = any { step, doubleCommitBarrier }
  action failureDefeaterBelowL3Mutation = any { step, commitDefeaterBelowL3 }

  run cleanPassBarrierStaysL1Test =
    initThreeWorkers
      .then(stageCleanPassReceipt)
      .then(stageCleanPassReceipt)
      .then(stageCleanPassReceipt)
      .then(commitBarrierToSharedContext)
      .expect(safe and b.trunkContextCut == 2 and b.disclosureDepth == 1 and b.commitCount == 1)

  run failureDefeaterAndTaintQuarantineL3Test =
    initThreeWorkers
      .then(stageCleanPassReceipt)
      .then(stageFailureDefeaterReceipt)
      .then(quarantineTaintedReceipt)
      .then(commitBarrierToSharedContext)
      .expect(safe and b.trunkContextCut == 2 and b.disclosureDepth == 3 and b.taintedQuarantined == 1 and not(b.taintedPromoted))
}
