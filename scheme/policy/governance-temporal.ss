;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Layer 3 of the Higher-Order AI Governance Plane:
;;; Bi-Temporal Causality Cuts (`valid-time x knowledge-time`) and Truth
;;; Maintenance reverse-dependency blast-radius invalidation.

(import (only-in :clan/poo/object .o .ref)
        (only-in :std/list/list delete-duplicates/hash filter)
        (only-in :tao3k/agentic-ai-lab/modules/temporal-causality/objects
                 agentic-ai-lab-causal-event
                 agentic-ai-lab-temporal-observation)
        (only-in :tao3k/agentic-ai-lab/modules/temporal-causality/funs
                 agentic-ai-lab-causal-event-graph
                 agentic-ai-lab-causal-cut)
        (only-in :tao3k/agentic-ai-lab/modules/temporal-causality/time/objects
                 agentic-ai-lab-temporal-instant
                 agentic-ai-lab-temporal-interval)
        (only-in :tao3k/agentic-ai-lab/modules/temporal-causality/revisions/objects
                 agentic-ai-lab-temporal-evidence-revision)
        (only-in :tao3k/agentic-ai-lab/modules/temporal-causality/revisions/funs
                 agentic-ai-lab-temporal-evidence-journal
                 agentic-ai-lab-temporal-evidence-as-of)
        (only-in :tao3k/agentic-ai-lab/modules/temporal-causality/truth-maintenance/objects
                 agentic-ai-lab-temporal-derivation)
        (only-in :tao3k/agentic-ai-lab/modules/temporal-causality/truth-maintenance/funs
                 agentic-ai-lab-temporal-dependency-index
                 agentic-ai-lab-temporal-reverse-dependency-plan-from-cuts
                 agentic-ai-lab-temporal-reverse-dependency-plan-from-projections)
        (only-in :tao3k/agentic-ai-lab/modules/temporal-causality/ascent-exchange
                 agentic-ai-lab-ascent-event-binding
                 agentic-ai-lab-ascent-exchange
                 agentic-ai-lab-ascent-exchange-solve
                 agentic-ai-lab-ascent-exchange-verify)
        (only-in :gerbil-ascent/temporal/lens
                 temporal-status
                 temporal-rows
                 temporal-receipt)
        (only-in "./governance-profiles.ss" sha256-digest))

(export make-temporal-governance-event
        evaluate-temporal-causal-governance
        verify-temporal-causal-governance
        make-governance-evidence-revision
        evaluate-bitemporal-truth-maintenance)

;;; Constructs one governed causal event with explicit logical position, parents,
;;; valid-time coordinate, and knowledge-time coordinate (never conflated!).
(def (make-temporal-governance-event ev-id rt-sym pos-val parent-ids
                                     valid-pos knowledge-pos
                                     subject: (subject-name "marlin-governance"))
  (.o kind: 'marlin.temporal-governance-event-spec.v1
      event-id: ev-id
      runtime-sym: rt-sym
      logical-pos: pos-val
      parents: parent-ids
      valid-coord: valid-pos
      knowledge-coord: knowledge-pos
      subject: subject-name))

(def (build-temporal-exchange event-specs as-of-pos valid-start valid-end knowledge-as-of horizon
                              subject-name: (subject-name "marlin-governance")
                              source-name: (source-name 'marlin-gov-ledger))
  (let* ((events
          (map (lambda (spec)
                 (let ((eid (.ref spec 'event-id))
                       (pos (.ref spec 'logical-pos))
                       (pars (.ref spec 'parents)))
                   (agentic-ai-lab-causal-event
                    eid subject-name 'observed
                    (agentic-ai-lab-temporal-observation
                     eid 'logical-version pos "marlin-governance-ledger")
                    eid pars 'observed #t)))
               event-specs))
         (graph (agentic-ai-lab-causal-event-graph subject-name events))
         (cut (agentic-ai-lab-causal-cut graph as-of-pos))
         (bindings
          (map (lambda (spec)
                 (let ((eid (.ref spec 'event-id))
                       (rsym (.ref spec 'runtime-sym))
                       (vc (.ref spec 'valid-coord))
                       (kc (.ref spec 'knowledge-coord)))
                   (agentic-ai-lab-ascent-event-binding
                    eid rsym
                    (agentic-ai-lab-temporal-instant
                     (string-append eid "-valid") "valid" vc "marlin-gov" 'observed)
                    (agentic-ai-lab-temporal-instant
                     (string-append eid "-known") "knowledge" kc "marlin-gov" 'observed))))
               event-specs)))
    (agentic-ai-lab-ascent-exchange
     graph cut bindings
     source-name 0 'marlin-clock "valid" "knowledge" 'marlin-gov-cut
     valid-start valid-end knowledge-as-of horizon #t)))

;;; Solves bi-temporal causal reachability from `root-event-id` through
;;; `agentic-ai-lab-ascent-exchange-solve` + `gerbil-ascent/temporal/lens`,
;;; producing a tamper-evident ASCENT causal receipt and verifying whether any
;;; `forbidden-ancestor-syms` (e.g. a revocation or poison event) appear in the
;;; active causal cut.
(def (evaluate-temporal-causal-governance event-specs root-ev-id
                                          as-of-pos valid-start valid-end
                                          knowledge-as-of horizon
                                          forbidden-event-syms: (forbidden-event-syms '()))
  (let* ((exchange-val (build-temporal-exchange
                        event-specs as-of-pos valid-start valid-end knowledge-as-of horizon))
         (answer-val (agentic-ai-lab-ascent-exchange-solve exchange-val root-ev-id))
         (status-val (temporal-status answer-val))
         (rows-val (temporal-rows answer-val))
         (receipt-val (temporal-receipt answer-val))
         (reached-nodes (delete-duplicates/hash (apply append rows-val)))
         (forbidden-val (filter (lambda (sym) (and (memq sym reached-nodes) #t))
                                forbidden-event-syms))
         (replay-val (agentic-ai-lab-ascent-exchange-verify exchange-val root-ev-id answer-val))
         (admitted-flag (and (eq? status-val 'complete)
                             (eq? replay-val 'valid)
                             (null? forbidden-val)))
         (digest-val (sha256-digest
                      (list 'marlin.temporal-causal-governance.v1
                            root-ev-id status-val rows-val forbidden-val replay-val))))
    (.o kind: 'marlin.temporal-causal-governance-receipt.v1
        admitted?: admitted-flag
        temporal-status: status-val
        replay-status: replay-val
        causal-rows: rows-val
        forbidden-hits: forbidden-val
        temporal-receipt: receipt-val
        exchange: exchange-val
        answer: answer-val
        root-event-id: root-ev-id
        proof-digest: digest-val)))

;;; Re-verifies a previously solved causal governance receipt against a
;;; candidate event history; returns `'valid` iff the bi-temporal valid/knowledge
;;; coordinates and causal ancestry match bit-for-bit, or `'invalid` on tampering.
(def (verify-temporal-causal-governance receipt candidate-event-specs
                                        as-of-pos valid-start valid-end
                                        knowledge-as-of horizon)
  (let ((candidate-exchange
         (build-temporal-exchange
          candidate-event-specs as-of-pos valid-start valid-end knowledge-as-of horizon)))
    (agentic-ai-lab-ascent-exchange-verify
     candidate-exchange
     (.ref receipt 'root-event-id)
     (.ref receipt 'answer))))

;;; Layer 3B: Bi-Temporal Evidence Journal & Truth Maintenance Reverse-Dependency
;;; Blast-Radius Invalidation (`agentic-ai-lab/modules/temporal-causality/{revisions,truth-maintenance}`).
;;;
;;; Separates admission-time (`as-of`) from validity interval (`valid-start..valid-end`):
;;;   - `'assert`:  introduces a governed premise valid over `[valid-start, valid-end]`
;;;   - `'correct`: supersedes a predecessor revision with updated content/interval
;;;   - `'retract`: withdraws a predecessor revision (valid-interval = #f, content = #f)
(def (make-governance-evidence-revision rev-id subject-id op-sym pred-id
                                        admission-pos
                                        valid-start: (valid-start 0)
                                        valid-end: (valid-end 100)
                                        content-id: (content-id #f))
  (let ((adm-inst (agentic-ai-lab-temporal-instant
                   (string-append rev-id "-adm") "admission" admission-pos
                   "marlin-gov-journal" 'observed))
        (valid-iv
         (if (eq? op-sym 'retract)
           #f
           (agentic-ai-lab-temporal-interval
            (string-append rev-id "-valid")
            (agentic-ai-lab-temporal-instant
             (string-append rev-id "-vs") "valid" valid-start "marlin-gov-journal" 'observed)
            (agentic-ai-lab-temporal-instant
             (string-append rev-id "-ve") "valid" valid-end "marlin-gov-journal" 'observed)
            #t #t))))
    (agentic-ai-lab-temporal-evidence-revision
     rev-id subject-id op-sym pred-id adm-inst valid-iv
     (if (eq? op-sym 'retract) #f (or content-id (string-append "content:" rev-id))))))

;;; Evaluates reverse-dependency invalidation over a bi-temporal evidence journal:
;;;   - `derivation-specs`: list of `(list deriv-id policy-id subject-premises conclusion-premises)`
;;;   - Computes `previous` snapshot at `previous-as-of` / `valid-at`
;;;   - Builds `agentic-ai-lab-temporal-dependency-index` pinned to `previous` cut & projection
;;;   - Computes `cut-plan` from `previous-as-of` -> `revised-as-of` (exact premise-delta blast radius!)
;;;   - Optionally computes `reprojection-plan` if `revised-valid-at` is provided (`'valid-time-reprojection`)
(def (evaluate-bitemporal-truth-maintenance
      journal-id revisions derivation-specs
      previous-as-of-pos revised-as-of-pos valid-at-pos
      revised-valid-at-pos: (revised-valid-at-pos #f))
  (let* ((journal (agentic-ai-lab-temporal-evidence-journal journal-id "admission" revisions))
         (prev-as-of (agentic-ai-lab-temporal-instant
                      "cut-prev" "admission" previous-as-of-pos "marlin-gov" 'observed))
         (rev-as-of (agentic-ai-lab-temporal-instant
                     "cut-rev" "admission" revised-as-of-pos "marlin-gov" 'observed))
         (val-inst (agentic-ai-lab-temporal-instant
                    "valid-at" "valid" valid-at-pos "marlin-gov" 'observed))
         (prev-snap (agentic-ai-lab-temporal-evidence-as-of journal prev-as-of val-inst))
         (rev-snap (agentic-ai-lab-temporal-evidence-as-of journal rev-as-of val-inst))
         (cut-d (.ref prev-snap 'cut-digest))
         (proj-d (.ref prev-snap 'projection-digest))
         (derivations
          (map (lambda (spec)
                 (agentic-ai-lab-temporal-derivation
                  (car spec) cut-d proj-d (cadr spec) (caddr spec) (cadddr spec)))
               derivation-specs))
         (dep-index (agentic-ai-lab-temporal-dependency-index
                     (string-append journal-id "/dep-index")
                     cut-d proj-d #t derivations))
         (cut-plan (agentic-ai-lab-temporal-reverse-dependency-plan-from-cuts
                    dep-index journal prev-as-of rev-as-of val-inst))
         (reproj-plan
          (and revised-valid-at-pos
               (let ((rev-val (agentic-ai-lab-temporal-instant
                               "valid-at-revised" "valid" revised-valid-at-pos
                               "marlin-gov" 'observed)))
                 (agentic-ai-lab-temporal-reverse-dependency-plan-from-projections
                  dep-index journal prev-as-of val-inst rev-val))))
         (affected-vals (.ref cut-plan 'affected-conclusion-identities))
         (retracted-vals (.ref rev-snap 'retracted-subject-identities))
         (conflicted-vals (.ref rev-snap 'conflicted-subject-identities))
         (outside-vals (.ref rev-snap 'outside-valid-subject-identities))
         (digest-val (sha256-digest
                      (list 'marlin.bitemporal-truth-maintenance.v1
                            journal-id cut-d (.ref rev-snap 'cut-digest)
                            affected-vals retracted-vals conflicted-vals outside-vals))))
    (.o kind: 'marlin.bitemporal-truth-maintenance-receipt.v1
        previous-snapshot: prev-snap
        revised-snapshot: rev-snap
        dependency-index: dep-index
        invalidation-plan: cut-plan
        reprojection-plan: reproj-plan
        affected-conclusions: affected-vals
        retracted-subjects: retracted-vals
        conflicted-subjects: conflicted-vals
        outside-valid-subjects: outside-vals
        invalidation-digest: digest-val
        runtime-executed?: #f)))
