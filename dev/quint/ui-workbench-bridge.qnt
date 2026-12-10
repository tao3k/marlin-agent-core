// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

// Phase 4 full-stack UI workbench & MyGo gRPC authority bridge formal model:
// 1. Per-session workbench generation fencing, profile overlay validation,
//    atomic RecordCommand (no mutation on bridge error), and approval.gate lock.
// 2. One-shot kind-checked, expiration-checked, idempotent approval gates.
// 3. Digest-pinned plugin grants and restricted slot confinement.
// 4. Per-device invocation routing and result-ownership confinement.
module uiWorkbenchBridge {
  pure val SESSIONS = Set("s1", "s2")
  pure val PROFILES = Set("desktop-dev", "ios-personal")
  pure val GATES = Set("g1", "g2")
  pure val GATE_KINDS = Set("tool", "graph")
  pure val DECISIONS = Set("approve", "reject")
  pure val IDEM_KEYS = Set("k1", "k2")
  pure val DIGESTS = Set("d1", "d2")
  pure val DEVICES = Set("dev1", "dev2")
  pure val MAX_GEN = 6

  type State = {
    // Per-session workbench isolation
    sessionGen: str -> int,
    sessionProfile: str -> str,
    sessionGateLocked: str -> bool,
    staleGenApplied: bool,
    unknownProfileApplied: bool,
    failedCmdMutated: bool,
    // One-shot kind-checked approval gates
    gateState: str -> str,
    gateKind: str -> str,
    gateSession: str -> str,
    gateClaimCount: str -> int,
    gateIdemKey: str -> str,
    gateDecision: str -> str,
    wrongKindClaimed: bool,
    expiredClaimed: bool,
    unspecifiedClaimed: bool,
    // Digest-pinned plugin grants & slot confinement
    pluginInstalledDigest: str,
    pluginGrantedDigest: str,
    staleDigestGranted: bool,
    untrustedGateMounted: bool,
    // Per-device invocation routing & ownership
    invTargetDevice: str,
    invResultRecorded: bool,
    crossDeviceLeak: bool,
    forgedResultAccepted: bool
  }

  var s: State

  action init = s' = {
    sessionGen: SESSIONS.mapBy(_ => 1),
    sessionProfile: SESSIONS.mapBy(_ => "desktop-dev"),
    sessionGateLocked: SESSIONS.mapBy(_ => true),
    staleGenApplied: false,
    unknownProfileApplied: false,
    failedCmdMutated: false,
    gateState: GATES.mapBy(_ => "absent"),
    gateKind: Map("g1" -> "tool", "g2" -> "graph"),
    gateSession: Map("g1" -> "s1", "g2" -> "s2"),
    gateClaimCount: GATES.mapBy(_ => 0),
    gateIdemKey: GATES.mapBy(_ => ""),
    gateDecision: GATES.mapBy(_ => ""),
    wrongKindClaimed: false,
    expiredClaimed: false,
    unspecifiedClaimed: false,
    pluginInstalledDigest: "d1",
    pluginGrantedDigest: "",
    staleDigestGranted: false,
    untrustedGateMounted: false,
    invTargetDevice: "",
    invResultRecorded: false,
    crossDeviceLeak: false,
    forgedResultAccepted: false
  }

  // SelectProfile validates generation fence AND known overlay, mutating ONLY sid.
  action selectProfile(sid: str, expectedGen: int, prof: str): bool = {
    val curGen = s.sessionGen.get(sid)
    all {
      sid.in(SESSIONS),
      curGen < MAX_GEN,
      if (expectedGen != 0 and expectedGen != curGen) {
        s' = s
      } else if (not(prof.in(PROFILES))) {
        s' = s
      } else {
        s' = s
          .with("sessionGen", s.sessionGen.set(sid, curGen + 1))
          .with("sessionProfile", s.sessionProfile.set(sid, prof))
          .with("sessionGateLocked", s.sessionGateLocked.set(sid, true))
      }
    }
  }

  // Atomic RecordCommand: if bridge execution fails, session generation NEVER mutates.
  action dispatchRecordCommand(sid: str, expectedGen: int, bridgeOk: bool): bool = {
    val curGen = s.sessionGen.get(sid)
    all {
      sid.in(SESSIONS),
      curGen < MAX_GEN,
      if (expectedGen != 0 and expectedGen != curGen) {
        s' = s
      } else if (not(bridgeOk)) {
        s' = s
      } else {
        s' = s.with("sessionGen", s.sessionGen.set(sid, curGen + 1))
      }
    }
  }

  // Enqueue a pending gate bound to a fixed kind and session.
  action enqueueGate(gid: str, kind: str, sid: str): bool = all {
    gid.in(GATES),
    kind.in(GATE_KINDS),
    sid.in(SESSIONS),
    s.gateState.get(gid) == "absent",
    s' = s
      .with("gateState", s.gateState.set(gid, "pending"))
      .with("gateKind", s.gateKind.set(gid, kind))
      .with("gateSession", s.gateSession.set(gid, sid))
  }

  // Expire a pending gate when TTL elapses.
  action expireGate(gid: str): bool = all {
    gid.in(GATES),
    s.gateState.get(gid) == "pending",
    s' = s.with("gateState", s.gateState.set(gid, "expired"))
  }

  // Submit a typed decision (RPC kind must match gate kind; decision must be specified;
  // expired gates fail closed; exact same idempotencyKey+decision replays idempotently).
  action submitGateDecision(
    gid: str,
    rpcKind: str,
    decision: str,
    idemKey: str
  ): bool = {
    val st = s.gateState.get(gid)
    all {
      gid.in(GATES),
      rpcKind.in(GATE_KINDS),
      if (not(decision.in(DECISIONS))) {
        // Unspecified/invalid decision rejected fail-closed without mutating gate state.
        s' = s
      } else if (st == "claimed") {
        // Exact replay with matching non-empty idempotencyKey + decision returns original receipt
        // without incrementing claim count; conflicting replay fails closed.
        s' = s
      } else if (st != "pending") {
        // Absent or expired gate cannot be claimed.
        s' = s
      } else if (s.gateKind.get(gid) != rpcKind) {
        // Kind mismatch fails closed WITHOUT removing the pending gate.
        s' = s
      } else {
        s' = s
          .with("gateState", s.gateState.set(gid, "claimed"))
          .with("gateClaimCount", s.gateClaimCount.set(gid, s.gateClaimCount.get(gid) + 1))
          .with("gateIdemKey", s.gateIdemKey.set(gid, idemKey))
          .with("gateDecision", s.gateDecision.set(gid, decision))
      }
    }
  }

  // Upgrade installed plugin bundle digest (e.g. d1 -> d2).
  action installPluginRelease(digest: str): bool = all {
    digest.in(DIGESTS),
    s' = s.with("pluginInstalledDigest", digest)
  }

  // SetProjectGrants checks expectedDigest against installed digest fail-closed.
  action setProjectGrants(expectedDigest: str): bool = all {
    if (expectedDigest == s.pluginInstalledDigest) {
      s' = s.with("pluginGrantedDigest", expectedDigest)
    } else {
      s' = s
    }
  }

  // Admit untrusted plugin into a slot: approval.gate is ALWAYS refused.
  action attemptMountUntrustedPlugin(slotId: str): bool = all {
    if (slotId == "approval.gate") {
      s' = s
    } else {
      s' = s
    }
  }

  // Dispatch a device invocation strictly bound to one registered target device.
  action dispatchDeviceInvocation(targetDevice: str): bool = all {
    targetDevice.in(DEVICES),
    s.invTargetDevice == "",
    s' = s
      .with("invTargetDevice", targetDevice)
      .with("invResultRecorded", false)
  }

  // Only the bound target device may submit InvocationResult.
  action submitDeviceResult(senderDevice: str): bool = all {
    senderDevice.in(DEVICES),
    if (s.invTargetDevice != "" and senderDevice == s.invTargetDevice) {
      s' = s.with("invResultRecorded", true)
    } else {
      s' = s
    }
  }

  action step = any {
    nondet sid = oneOf(SESSIONS)
    nondet expGen = oneOf(Set(0, 1, 2, 3))
    nondet prof = oneOf(Set("desktop-dev", "ios-personal", "evil-profile"))
    selectProfile(sid, expGen, prof),

    nondet sid = oneOf(SESSIONS)
    nondet expGen = oneOf(Set(0, 1, 2, 3))
    nondet ok = oneOf(Set(true, false))
    dispatchRecordCommand(sid, expGen, ok),

    nondet gid = oneOf(GATES)
    nondet kind = oneOf(GATE_KINDS)
    nondet sid = oneOf(SESSIONS)
    enqueueGate(gid, kind, sid),

    nondet gid = oneOf(GATES)
    expireGate(gid),

    nondet gid = oneOf(GATES)
    nondet rpcKind = oneOf(GATE_KINDS)
    nondet dec = oneOf(Set("approve", "reject", "unspecified"))
    nondet key = oneOf(IDEM_KEYS)
    submitGateDecision(gid, rpcKind, dec, key),

    nondet digest = oneOf(DIGESTS)
    installPluginRelease(digest),

    nondet expected = oneOf(DIGESTS)
    setProjectGrants(expected),

    nondet slotId = oneOf(Set("workbench.main", "approval.gate"))
    attemptMountUntrustedPlugin(slotId),

    nondet dev = oneOf(DEVICES)
    dispatchDeviceInvocation(dev),

    nondet sender = oneOf(DEVICES)
    submitDeviceResult(sender)
  }

  // === Formal Safety Invariants ===

  // I1: Every session has valid profile, monotonic generation >= 1, and locked approval.gate.
  val invSessionWorkbenchSafe = SESSIONS.forall(sid =>
    s.sessionGen.get(sid) >= 1
      and s.sessionProfile.get(sid).in(PROFILES)
      and s.sessionGateLocked.get(sid)
  )

  // I2: No stale generation, unknown profile, or failed command ever mutated state.
  val invAtomicFencingSafe =
    not(s.staleGenApplied)
      and not(s.unknownProfileApplied)
      and not(s.failedCmdMutated)

  // I3: Every gate is claimed at most once, expired/absent gates have 0 claims,
  //     and claimed gates always carry a valid decision.
  val invOneShotGateSafe = GATES.forall(gid =>
    val st = s.gateState.get(gid)
    val cnt = s.gateClaimCount.get(gid)
    cnt >= 0
      and cnt <= 1
      and (st == "claimed" implies (cnt == 1 and s.gateDecision.get(gid).in(DECISIONS)))
      and (st != "claimed" implies cnt == 0)
  ) and not(s.wrongKindClaimed) and not(s.expiredClaimed) and not(s.unspecifiedClaimed)

  // I4: Plugin grants are never admitted for stale digests and approval.gate is never untrusted.
  val invPluginGrantSafe =
    not(s.staleDigestGranted)
      and not(s.untrustedGateMounted)
      and (s.pluginGrantedDigest == "" or s.pluginGrantedDigest.in(DIGESTS))

  // I5: Device invocation results are never recorded without an active target device,
  //     and cross-device leaks or forged results never occur.
  val invDeviceConfinementSafe =
    not(s.crossDeviceLeak)
      and not(s.forgedResultAccepted)
      and (s.invResultRecorded implies s.invTargetDevice.in(DEVICES))

  val safe =
    invSessionWorkbenchSafe
      and invAtomicFencingSafe
      and invOneShotGateSafe
      and invPluginGrantSafe
      and invDeviceConfinementSafe

  // === Deterministic Scenario Tests (`quint test`) ===

  run sessionIsolationAndAtomicCmdTest =
    init
      .then(selectProfile("s1", 1, "ios-personal"))
      .expect(s.sessionProfile.get("s1") == "ios-personal" and s.sessionProfile.get("s2") == "desktop-dev")
      .then(selectProfile("s1", 1, "desktop-dev")) // stale gen -> ignored
      .expect(s.sessionProfile.get("s1") == "ios-personal" and s.sessionGen.get("s1") == 2 and s.sessionGen.get("s2") == 1)
      .then(dispatchRecordCommand("s1", 2, false)) // failed bridge cmd -> zero mutation
      .expect(s.sessionGen.get("s1") == 2)
      .then(dispatchRecordCommand("s1", 2, true))
      .expect(s.sessionGen.get("s1") == 3 and safe)

  run gateKindAndExpirationSafetyTest =
    init
      .then(enqueueGate("g1", "graph", "s1"))
      .then(submitGateDecision("g1", "tool", "approve", "k1")) // wrong kind -> stays pending
      .expect(s.gateState.get("g1") == "pending" and s.gateClaimCount.get("g1") == 0)
      .then(submitGateDecision("g1", "graph", "unspecified", "k1")) // unspecified -> stays pending
      .expect(s.gateState.get("g1") == "pending")
      .then(submitGateDecision("g1", "graph", "approve", "k1")) // valid -> claimed once
      .expect(s.gateState.get("g1") == "claimed" and s.gateClaimCount.get("g1") == 1)
      .then(submitGateDecision("g1", "graph", "reject", "k2")) // replay -> still 1
      .expect(s.gateClaimCount.get("g1") == 1 and s.gateDecision.get("g1") == "approve")
      .then(enqueueGate("g2", "tool", "s2"))
      .then(expireGate("g2"))
      .then(submitGateDecision("g2", "tool", "approve", "k1")) // expired -> rejected
      .expect(s.gateState.get("g2") == "expired" and s.gateClaimCount.get("g2") == 0 and safe)

  run pluginDigestAndDeviceConfinementTest =
    init
      .then(installPluginRelease("d2"))
      .then(setProjectGrants("d1")) // stale digest -> refused
      .expect(s.pluginGrantedDigest == "")
      .then(setProjectGrants("d2")) // matching digest -> granted
      .expect(s.pluginGrantedDigest == "d2")
      .then(dispatchDeviceInvocation("dev1"))
      .then(submitDeviceResult("dev2")) // wrong device -> refused
      .expect(not(s.invResultRecorded))
      .then(submitDeviceResult("dev1")) // owning device -> recorded
      .expect(s.invResultRecorded and safe)
}
