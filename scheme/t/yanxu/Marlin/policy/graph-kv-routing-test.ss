;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Qualification suite for Marlin's single-source-of-truth Graph-KV policy
;;; (`scheme/policy/graph-kv-routing.ss`):
;;;   1. Difficulty & local-model trust routing (M1 bypass, restricted 0.5B, verified 3B, cloud)
;;;   2. Deterministic verbatim grounding + immutable raw-evidence pull (fail-closed)
;;;   3. Open-EDB weak connected-component partitioning (3-hop intact, decoys isolated, missing-edge split)
;;;   4. Bounded global-coupling fallback triggers (periodic, suspect, combined, single-component bypass)
;;;   5. Epoch R* compaction & Arm 2-centric break-even / non-substitutable disposition
;;;   6. Zero-JSON rooted Gambit heap vector projections (`marlin-graph-kv-project-*`)

(import :std/test
        (only-in :clan/poo/object .ref)
        (only-in :std/string/misc string-contains)
        (only-in :marlin-agent-core/policy/config PolicyScope)
        "../../../../policy/graph-kv-routing")

(export marlin-graph-kv-routing-test)

(def (error-thrown? thunk)
  (with-catch (lambda (_exn) #t)
              (lambda () (thunk) #f)))

(def marlin-graph-kv-routing-test
  (test-suite "Marlin Graph-KV Policy (Routing x Grounding x EDB Partition x Fallback x Vector ABI)"

    ;; -----------------------------------------------------------------------
    ;; 1. PolicyScope Yuanxu registration & difficulty routing
    ;; -----------------------------------------------------------------------
    (test-case "PolicyScope publishes GraphKvRoutingPolicy bundle and routes 3 tiers cleanly"
      (let* ((bundle (.ref PolicyScope 'graph-kv-routing))
             (r-m1 ((.ref bundle 'select-difficulty-route) 'deterministic-check 'disabled #f))
             (r-05b (select-difficulty-route 'local-synthesis 'restricted-verified-extraction #t))
             (r-3b (select-difficulty-route 'local-synthesis 'full-verified #t))
             (r-cloud (select-difficulty-route 'cross-module-reasoning 'full-verified #t)))
        (check (.ref r-m1 'route) => 'deterministic-m1-bypass)
        (check (.ref r-m1 'requires-raw-evidence?) => #f)
        (check (.ref r-05b 'route) => 'restricted-source-verified-extraction)
        (check (.ref r-05b 'allow-silent-drop?) => #f)
        (check (.ref r-3b 'route) => 'local-verified-synthesis)
        (check (.ref r-3b 'requires-verbatim-verification?) => #t)
        (check (.ref r-cloud 'route) => 'direct-cloud-with-raw-evidence)
        ;; Fail-closed: synthesis or cloud without raw evidence must be rejected
        (check (error-thrown?
                (lambda () (select-difficulty-route 'local-synthesis 'full-verified #f))) => #t)
        (check (error-thrown?
                (lambda () (select-difficulty-route 'unknown-tier 'full-verified #t))) => #t)))

    ;; -----------------------------------------------------------------------
    ;; 2. Verbatim Grounding & Immutable Raw-Evidence Pull
    ;; -----------------------------------------------------------------------
    (test-case "verify-and-pull-raw accepts complete critical facts and pulls immutable spans on omission"
      (let* ((crit '(("CF-1" "131072" "mod-05") ("CF-2" "2000ms" "mod-21")))
             (sec '(("SF-1" "mod-05") ("SF-2" "mod-21") ("SF-3" "epoch-2")))
             (spans '(("mod-05" . "RAW mod-05: kv_slab_limit=131072")
                      ("mod-21" . "RAW mod-21: drain_timeout=2000ms")))
             (ok (verify-and-pull-raw
                  "Summary: mod-05 kv_slab_limit=131072 and mod-21 drain_timeout=2000ms at epoch-2."
                  crit sec 0.90 spans '("mod-05")))
             (miss-crit (verify-and-pull-raw
                         "Summary: mod-05 kv_slab_limit=131072 at epoch-2."
                         crit sec 0.90 spans '("mod-05"))))
        (check (.ref ok 'decision) => 'accept-local)
        (check (.ref ok 'critical-recalled) => 2)
        (check (.ref ok 'pulled-spans) => '())
        ;; Omission of CF-2 must escalate AND pull immutable raw span for mod-21
        (check (.ref miss-crit 'decision) => 'escalate-with-raw-evidence)
        (check (.ref miss-crit 'missing-critical-ids) => '("CF-2"))
        (check (map car (.ref miss-crit 'pulled-spans)) => '("mod-05" "mod-21"))
        (check (and (string-contains (.ref miss-crit 'escalation-prompt) "RAW mod-21: drain_timeout=2000ms") #t) => #t)
        ;; Fail-closed: escalation with missing raw span must raise an error
        (check (error-thrown?
                (lambda ()
                  (verify-and-pull-raw "empty" crit '() 0.90 '(("mod-05" . "RAW")) '("mod-05")))) => #t)))

    ;; -----------------------------------------------------------------------
    ;; 3. Open-EDB Connected-Component Partitioning (3-hop + decoy + missing-edge)
    ;; -----------------------------------------------------------------------
    (test-case "EDB BFS partition keeps 3-hop chain intact, isolates decoys, and reflects missing-edge split"
      (let* ((entity-mods '(("fn:slab_alloc" . "mod-05")
                            ("fn:kv_reclaim" . "mod-21")
                            ("fn:reclaim_zombie_kv" . "mod-18")
                            ("fn:mark_slab_bit" . "mod-10")
                            ("fn:commit_epoch" . "mod-34")))
             (entity-edges '(("fn:slab_alloc" "shares_limit" "fn:kv_reclaim")
                             ("fn:commit_epoch" "calls" "fn:reclaim_zombie_kv")
                             ("fn:reclaim_zombie_kv" "calls" "fn:mark_slab_bit")))
             (mod-edges (extract-module-edges-from-edb entity-mods entity-edges))
             (mods '("mod-05" "mod-21" "mod-10" "mod-18" "mod-34" "mod-decoy-1"))
             (plan-full (build-partitioned-audit-plan mods mod-edges 'on-suspect-unmodeled-edges 1 '()))
             ;; Adversarial missing-edge EDB: remove mod-18 -> mod-10 bridge
             (edges-missing '(("mod-05" "shares_limit" "mod-21")
                              ("mod-34" "calls" "mod-18")))
             (plan-split (build-partitioned-audit-plan
                          mods edges-missing '(periodic-or-suspect . 4) 1 '("mod-10" "mod-18"))))
        (check (.ref plan-full 'component-count) => 3)
        (check (.ref plan-full 'cross-component-edges-dropped) => 0)
        (check (.ref plan-full 'isolated-singletons) => 1)
        (check (map (lambda (c) (.ref c 'module-ids)) (.ref plan-full 'components))
               => '(("mod-05" "mod-21") ("mod-10" "mod-18" "mod-34") ("mod-decoy-1")))
        (check (.ref (.ref plan-full 'fallback) 'trigger?) => #f)
        ;; Missing-edge splits 3-hop chain into 4 components and suspect trigger fires fallback!
        (check (.ref plan-split 'component-count) => 4)
        (check (.ref (.ref plan-split 'fallback) 'trigger?) => #t)
        (check (.ref (.ref plan-split 'fallback) 'reason) => 'suspect-unmodeled-edges)))

    ;; -----------------------------------------------------------------------
    ;; 4. Bounded Global-Coupling Fallback Policy Matrix & Fail-Closed Validation
    ;; -----------------------------------------------------------------------
    (test-case "global fallback enforces periodic/suspect triggers and fails closed on invalid inputs"
      (let ((fb-per-miss (evaluate-global-fallback-trigger '(periodic . 3) 2 '() 6))
            (fb-per-hit (evaluate-global-fallback-trigger '(periodic . 3) 3 '() 6))
            (fb-both (evaluate-global-fallback-trigger '(periodic-or-suspect . 3) 3 '("mod-10") 6))
            (fb-single (evaluate-global-fallback-trigger '(periodic-or-suspect . 1) 1 '("mod-10") 1)))
        (check (.ref fb-per-miss 'trigger?) => #f)
        (check (.ref fb-per-hit 'trigger?) => #t)
        (check (.ref fb-per-hit 'reason) => 'periodic-cadence)
        (check (.ref fb-both 'reason) => 'periodic-and-suspect)
        (check (.ref fb-single 'trigger?) => #f)
        (check (.ref fb-single 'reason) => 'already-single-component)
        (check (error-thrown?
                (lambda () (evaluate-global-fallback-trigger '(periodic . 0) 1 '() 6))) => #t)
        (check (error-thrown?
                (lambda () (evaluate-global-fallback-trigger 'on-suspect-unmodeled-edges 0 '() 6))) => #t)
        (check (error-thrown?
                (lambda () (evaluate-global-fallback-trigger 'on-suspect-unmodeled-edges 1 '("  ") 6))) => #t)))

    ;; -----------------------------------------------------------------------
    ;; 5. Epoch R* Compaction & Arm 2-Centric Non-Substitutable Disposition
    ;; -----------------------------------------------------------------------
    (test-case "epoch R* compaction and Arm 2 disposition enforce non-substitutable quality & cost gates"
      (let ((act-append (evaluate-epoch-compaction-action 2 3))
            (act-compact (evaluate-epoch-compaction-action 3 3))
            (disp-adopt (evaluate-campaign-disposition
                         infra-checks-ok?: #t
                         critical-recalled: 32 critical-total: 32
                         secondary-recalled: 32 secondary-total: 32
                         known-defects-detected: 4 known-defects-total: 4
                         decoy-false-positives: 0
                         hybrid-cloud-usd: 0.0082
                         hybrid-local-gpu-hours: 0.0045
                         arm2-baseline-usd: 0.0250
                         hybrid-wall-ms: 35000.0
                         arm2-wall-ms: 69000.0
                         local-gpu-rate-usd-per-hr: 0.50))
            (disp-high-gpu (evaluate-campaign-disposition
                            infra-checks-ok?: #t
                            critical-recalled: 32 critical-total: 32
                            secondary-recalled: 32 secondary-total: 32
                            known-defects-detected: 4 known-defects-total: 4
                            decoy-false-positives: 0
                            hybrid-cloud-usd: 0.0120
                            hybrid-local-gpu-hours: 0.0080
                            arm2-baseline-usd: 0.0240
                            hybrid-wall-ms: 40000.0
                            arm2-wall-ms: 69000.0
                            local-gpu-rate-usd-per-hr: 2.00))
            (disp-bad-qual (evaluate-campaign-disposition
                            infra-checks-ok?: #t
                            critical-recalled: 3 critical-total: 32
                            secondary-recalled: 3 secondary-total: 32
                            known-defects-detected: 2 known-defects-total: 4
                            decoy-false-positives: 1
                            hybrid-cloud-usd: 0.0010
                            hybrid-local-gpu-hours: 0.0010
                            arm2-baseline-usd: 0.0250
                            hybrid-wall-ms: 10000.0
                            arm2-wall-ms: 69000.0)))
        (check (.ref act-append 'action) => 'append-delta-tail)
        (check (.ref act-compact 'action) => 'compact-epoch)
        (check (.ref disp-adopt 'disposition) => 'adopt-within-envelope)
        (check (< (.ref disp-adopt 'cost-delta-pct-vs-arm2) 0.0) => #t)
        ;; High GPU rate ($2.00/hr) exceeds break-even ($1.50/hr) -> prefer cloud Arm 2
        (check (.ref disp-high-gpu 'disposition) => 'prefer-cloud-arm2-at-rate)
        (check (> (.ref disp-high-gpu 'cost-delta-pct-vs-arm2) 0.0) => #t)
        ;; Quality gate failure overrides green infra + lower cost (non-substitutable!)
        (check (.ref disp-bad-qual 'disposition) => 'reject-quality-gate)))

    ;; -----------------------------------------------------------------------
    ;; 6. Zero-JSON Rooted Gambit Heap Vector Projections (Scheme -> Rust ABI)
    ;; -----------------------------------------------------------------------
    (test-case "zero-JSON vector projections encode route, grounding, and audit plans for thin Rust decoding"
      (let* ((route-vec (marlin-graph-kv-project-route-vector
                         '#("local-synthesis" "restricted-verified-extraction" #t)))
             (ground-vec (marlin-graph-kv-project-grounding-vector
                          (vector "partial summary"
                                  '#(#("CF-1" "131072" "mod-05"))
                                  '#()
                                  900
                                  '#(#("mod-05" "RAW mod-05: 131072"))
                                  '#("mod-05"))))
             (plan-vec (marlin-graph-kv-project-audit-plan-vector
                        (vector '#("mod-05" "mod-21" "mod-decoy")
                                '#(#("mod-05" "shares" "mod-21"))
                                'periodic-or-suspect
                                4
                                1
                                '#("mod-05")))))
        (check (vector-ref route-vec 0) => 1)
        (check (vector-ref route-vec 1) => 'restricted-source-verified-extraction)
        (check (vector-ref route-vec 4) => #f)
        (check (vector-ref ground-vec 1) => 'escalate-with-raw-evidence)
        (check (vector-ref ground-vec 6) => '#("CF-1"))
        (check (vector-ref plan-vec 1) => 2)
        (check (vector-ref plan-vec 3) => #t)
        (check (vector-ref plan-vec 4) => 'suspect-unmodeled-edges)
        (check (vector-ref plan-vec 5) => 0)))))
