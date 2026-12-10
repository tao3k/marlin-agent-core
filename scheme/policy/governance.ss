;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Higher-Order AI Governance Plane facade, Layer 6 zero-JSON rooted Gambit
;;; heap vector projection (Scheme -> Rust C-ABI), and contract-validated POO
;;; `GovernancePolicy` bundle.
;;;
;;; Layer decomposition:
;;;   - `governance-profiles.ss`: Layer 1 Atomic POO Governance Profiles & SHA-256 digest
;;;   - `governance-ascent.ss`:   Layer 2 ASCENT Higher-Order Fixpoint & Stratified Taint
;;;   - `governance-temporal.ss`: Layer 3 Bi-Temporal Causality Cuts & Truth Maintenance
;;;   - `governance-cedar.ss`:    Layers 4-5 Strict Effect Token Mediation & Cedar Synthesis
;;;   - `governance.ss`:          Layer 6 Vector Projection + unified public facade

(import (only-in :clan/poo/object .cc .o .ref)
        (only-in :clan/poo/type Type. validate)
        (only-in :clan/poo/types/object-contract ObjectContract.)
        (only-in :std/list/list append-map delete-duplicates/hash)
        (only-in :tao3k/agentic-ai-lab/modules/governance/interface
                 agentic-ai-lab-governance-precondition
                 agentic-ai-lab-governance-threat)
        (only-in "./governance-profiles.ss"
                 make-marlin-governance-profile
                 compose-governance-profiles
                 evaluate-marlin-governance-profile)
        (only-in "./governance-ascent.ss"
                 solve-ascent-transitive-closure
                 solve-ascent-camel-taint-paths
                 solve-ascent-delegation-and-scope-governance
                 run-ascent-incremental-retraction-session)
        (only-in "./governance-temporal.ss"
                 make-temporal-governance-event
                 evaluate-temporal-causal-governance
                 verify-temporal-causal-governance
                 make-governance-evidence-revision
                 evaluate-bitemporal-truth-maintenance)
        (only-in "./governance-cedar.ss"
                 mint-governed-effect-token
                 mediate-governed-effect-token
                 synthesize-cedar-policies-from-ascent
                 synthesize-marlin-cedar-authority-snapshot
                 make-marlin-cedar-effect-request))

(export ;; Layer 1: Atomic POO Governance Profiles & Combinators
        make-marlin-governance-profile
        compose-governance-profiles
        evaluate-marlin-governance-profile
        ;; Layer 2: ASCENT Higher-Order Fixpoint, Stratified Taint & Incremental Retraction
        solve-ascent-transitive-closure
        solve-ascent-camel-taint-paths
        solve-ascent-delegation-and-scope-governance
        run-ascent-incremental-retraction-session
        ;; Layer 3: Bi-Temporal Causality Cuts & Truth Maintenance Reverse-Dependency Blast Radius
        make-temporal-governance-event
        evaluate-temporal-causal-governance
        verify-temporal-causal-governance
        make-governance-evidence-revision
        evaluate-bitemporal-truth-maintenance
        ;; Layer 4: Strict One-Shot AuthorizedEffectToken Mediation
        mint-governed-effect-token
        mediate-governed-effect-token
        ;; Layer 5: Higher-Order Cedar Synthesis & Proof-Bound Runtime Snapshot
        synthesize-cedar-policies-from-ascent
        synthesize-marlin-cedar-authority-snapshot
        make-marlin-cedar-effect-request
        ;; Layer 6: Zero-JSON Rooted Gambit Heap Vector Projection (Scheme -> Rust C-ABI)
        marlin-governance-project-vector
        ;; Contract-validated POO Governance Policy Bundle
        GovernancePolicyContract
        GovernancePolicy)

;; ===========================================================================
;; Layer 6: Zero-JSON Rooted Gambit Heap Vector Projection (Scheme -> Rust C-ABI)
;; ===========================================================================

(def (scalar->sym v)
  (cond ((symbol? v) v)
        ((string? v) (string->symbol v))
        (else (error "expected symbol or string in governance vector" v))))

(def (scalar->str v)
  (cond ((string? v) v)
        ((symbol? v) (symbol->string v))
        (else (error "expected string or symbol in governance vector" v))))

(def (vec->pair-rows v)
  (map (lambda (pair-vec)
         (list (scalar->sym (vector-ref pair-vec 0))
               (scalar->sym (vector-ref pair-vec 1))))
       (vector->list v)))

(def (vec->singleton-rows v)
  (map (lambda (item) (list (scalar->sym item)))
       (vector->list v)))

(def (vec->derivation-specs v)
  (map (lambda (spec-vec)
         (unless (and (vector? spec-vec) (= (vector-length spec-vec) 4))
           (error "derivation spec must be a 4-slot vector #(id policy premises parents)" spec-vec))
         (list (scalar->str (vector-ref spec-vec 0))
               (scalar->str (vector-ref spec-vec 1))
               (map scalar->str (vector->list (vector-ref spec-vec 2)))
               (map scalar->str (vector->list (vector-ref spec-vec 3)))))
       (vector->list v)))

;;; Evaluates the entire 5-layer Higher-Order Governance Plane from a single
;;; zero-JSON 15-or-16-slot rooted Gambit Scheme input vector and returns a canonical
;;; 14-slot rooted Scheme output vector consumed directly by Rust `marlin-gerbil-scheme`
;;; and `marlin-agent-kernel::governance_admission`.
(def (marlin-governance-project-vector req-vec)
  (unless (and (vector? req-vec)
               (or (= (vector-length req-vec) 15)
                   (= (vector-length req-vec) 16)))
    (error "governance projection request must be a 15-or-16-slot rooted vector" req-vec))
  (let* ((del-edges (vec->pair-rows (vector-ref req-vec 0)))
         (rev-actors (vec->singleton-rows (vector-ref req-vec 1)))
         (taint-edges (vec->pair-rows (vector-ref req-vec 2)))
         (taint-sources (vec->singleton-rows (vector-ref req-vec 3)))
         (taint-sinks (vec->singleton-rows (vector-ref req-vec 4)))
         (taint-sanitizers (vec->singleton-rows (vector-ref req-vec 5)))
         (ctx-entries (vec->pair-rows (vector-ref req-vec 6)))
         (ctx-flows (vec->pair-rows (vector-ref req-vec 7)))
         (tgt-scopes (vec->pair-rows (vector-ref req-vec 8)))
         (declass-entries (vec->singleton-rows (vector-ref req-vec 9)))
         (tripped-brks (vec->singleton-rows (vector-ref req-vec 10)))
         (brk-tools (vec->pair-rows (vector-ref req-vec 11)))
         (retracted-subs (map scalar->str (vector->list (vector-ref req-vec 12))))
         (rev-epoch (vector-ref req-vec 13))
         (pol-rev (vector-ref req-vec 14))
         (custom-derivs
          (if (= (vector-length req-vec) 16)
            (vec->derivation-specs (vector-ref req-vec 15))
            '()))
         ;; 1. Atomic POO Governance Profile assessment
         (base-profile
          (make-marlin-governance-profile
           "marlin.profile.governance-vm" "1.0.0" "tao3k-security"
           "tm.governance-vm"
           (list (agentic-ai-lab-governance-threat
                  "marlin.breaker.latch" 'critical 'mitigated
                  (list (agentic-ai-lab-governance-precondition
                         "marlin.breaker.latch.pre" #t "verified-by-quint"))
                  mitigations: '("rust-execution-circuit-breaker")))))
         (gov-receipt (evaluate-marlin-governance-profile base-profile (.o scene: 'vm-bridge)))
         ;; 2. ASCENT CaMeL taint-path fixpoint
         (taint-receipt (solve-ascent-camel-taint-paths
                         taint-edges taint-sources taint-sinks taint-sanitizers))
         ;; 3. ASCENT multi-hop delegation / 5-scope / breaker fixpoint
         (fix-receipt (solve-ascent-delegation-and-scope-governance
                       delegation-edges: del-edges
                       revoked-actors: rev-actors
                       context-entries: ctx-entries
                       context-flows: ctx-flows
                       target-scopes: tgt-scopes
                       declassified-entries: declass-entries
                       tripped-breakers: tripped-brks
                       breaker-tools: brk-tools))
         ;; 4. Bi-Temporal Causality cut
         (temporal-receipt
          (evaluate-temporal-causal-governance
           (list (make-temporal-governance-event "E-AUTH" 'auth 0 '() 0 0)
                 (make-temporal-governance-event "E-EXEC" 'exec 1 '("E-AUTH") 1 1))
           "E-AUTH" 1 0 5 4 3
           forbidden-event-syms: '(revoked)))
         ;; 5. Bi-Temporal Truth Maintenance reverse-dependency blast radius
         (effective-derivs
          (if (pair? custom-derivs)
            custom-derivs
            '(("D-OBO-TICKET" "pol.obo" ("human-session-alice") ())
              ("D-TOOL-EXEC" "pol.tool" ("channel-cleanliness") ("D-OBO-TICKET"))
              ("D-PUBLIC-DOC" "pol.public" ("public-workspace-policy") ()))))
         (all-subjects
          (delete-duplicates/hash
           (append (append-map caddr effective-derivs) retracted-subs)))
         (base-revs
          (map (lambda (subj)
                 (make-governance-evidence-revision
                  (string-append "rev-assert-" subj) subj 'assert #f 1
                  valid-start: 0 valid-end: 100))
               all-subjects))
         (retract-revs
          (map (lambda (subj)
                 (make-governance-evidence-revision
                  (string-append "rev-retract-" subj) subj 'retract
                  (string-append "rev-assert-" subj) 2))
               (delete-duplicates/hash retracted-subs)))
         (tm-receipt
          (evaluate-bitemporal-truth-maintenance
           "marlin-vm-evidence-journal"
           (append base-revs retract-revs)
           effective-derivs
           1 2 10))
         (retracted-conclusions (.ref tm-receipt 'affected-conclusions))
         ;; 6. Cedar Authority Snapshot synthesis (fail-closed if ANY layer rejects)
         (cedar-synth (synthesize-marlin-cedar-authority-snapshot
                       "marlin.governance.vm-bridge"
                       '("marlin.profile.governance-vm")
                       gov-receipt taint-receipt fix-receipt temporal-receipt
                       revocation-epoch: rev-epoch
                       policy-revision: pol-rev))
         (synth-policies (synthesize-cedar-policies-from-ascent fix-receipt))
         (base-reasons (.ref cedar-synth 'rejection-reasons))
         (all-reasons
          (append (map symbol->string base-reasons)
                  (if (pair? retracted-conclusions)
                    '("bitemporal-premise-retracted")
                    '())
                  (if (pair? (.ref fix-receipt 'breaker-blocked-tools))
                    '("ascent-breaker-blocked-tool")
                    '())))
         (admitted-final (and (.ref cedar-synth 'admitted?)
                              (null? retracted-conclusions)
                              (null? (.ref fix-receipt 'breaker-blocked-tools))))
         (fenced-strs (map (lambda (r) (scalar->str (car r)))
                           (.ref fix-receipt 'fenced-actors)))
         (blocked-strs (map (lambda (r) (scalar->str (car r)))
                            (.ref fix-receipt 'breaker-blocked-tools)))
         (cedar-pairs (map (lambda (p) (vector (.ref p 'identity) (.ref p 'source)))
                           synth-policies)))
    (vector
     1
     admitted-final
     rev-epoch
     pol-rev
     (.ref gov-receipt 'assessment-digest)
     (.ref taint-receipt 'proof-digest)
     (.ref fix-receipt 'proof-digest)
     (.ref temporal-receipt 'proof-digest)
     (.ref tm-receipt 'invalidation-digest)
     (list->vector all-reasons)
     (list->vector fenced-strs)
     (list->vector blocked-strs)
     (list->vector retracted-conclusions)
     (list->vector cedar-pairs))))

;; ===========================================================================
;; Contract-Validated Higher-Order Governance POO Scope
;; ===========================================================================

(def GovernanceProc (.cc Type. '.element? procedure?))

(def GovernancePolicyContract
  (.cc ObjectContract.
       responsibilities: (.o make-profile: GovernanceProc
                             compose-profiles: GovernanceProc
                             evaluate-profile: GovernanceProc
                             solve-ascent-closure: GovernanceProc
                             solve-camel-taint: GovernanceProc
                             solve-delegation-scope-fixpoint: GovernanceProc
                             run-incremental-retraction: GovernanceProc
                             evaluate-temporal-cut: GovernanceProc
                             verify-temporal-cut: GovernanceProc
                             evaluate-truth-maintenance: GovernanceProc
                             mint-effect-token: GovernanceProc
                             mediate-effect-token: GovernanceProc
                             synthesize-cedar-policies: GovernanceProc
                             synthesize-cedar-snapshot: GovernanceProc
                             make-cedar-effect-request: GovernanceProc
                             project-vector: GovernanceProc)))

(def GovernancePolicy
  (validate GovernancePolicyContract
            (.o make-profile: make-marlin-governance-profile
                compose-profiles: compose-governance-profiles
                evaluate-profile: evaluate-marlin-governance-profile
                solve-ascent-closure: solve-ascent-transitive-closure
                solve-camel-taint: solve-ascent-camel-taint-paths
                solve-delegation-scope-fixpoint: solve-ascent-delegation-and-scope-governance
                run-incremental-retraction: run-ascent-incremental-retraction-session
                evaluate-temporal-cut: evaluate-temporal-causal-governance
                verify-temporal-cut: verify-temporal-causal-governance
                evaluate-truth-maintenance: evaluate-bitemporal-truth-maintenance
                mint-effect-token: mint-governed-effect-token
                mediate-effect-token: mediate-governed-effect-token
                synthesize-cedar-policies: synthesize-cedar-policies-from-ascent
                synthesize-cedar-snapshot: synthesize-marlin-cedar-authority-snapshot
                make-cedar-effect-request: make-marlin-cedar-effect-request
                project-vector: marlin-governance-project-vector)))
