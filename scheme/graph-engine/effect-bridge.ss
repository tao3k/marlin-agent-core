;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Thin Atomic Effect C-ABI Vector Bridge and Fleet Driver / Checkpoint /
;;; Summary projections for Marlin's Rust `effect_pump.rs`.

(import (only-in :clan/poo/object .get .o .ref)
        (only-in :std/list/list foldl)
        (rename-in (only-in :tao3k/agentic-ai-lab/modules/graph-engine/interface
                            GraphEngine
                            make-capability-envelope
                            make-obligation
                            make-deterministic-task-node
                            make-obligation-graph)
                   (GraphEngine LabGraphEngine))
        (only-in "./abi-vectors.ss" opt-ref value->config-string))

(export marlin-graph-engine-atomic-effect->vector
        marlin-graph-engine-vector->atomic-receipt
        marlin-graph-engine-make-demo-driver-state-vector
        marlin-graph-engine-step-driver-vector
        marlin-graph-engine-make-demo-fleet-vector
        marlin-graph-engine-step-fleet-vector
        marlin-graph-engine-fleet-checkpoint-vector
        marlin-graph-engine-fleet-restore-vector
        marlin-graph-engine-fleet-summary-vector)

;;; Encodes Scheme's 4 canonical `AtomicEffect.` POO objects into rooted Scheme
;;; vectors for Marlin's thin Rust `effect_pump.rs`.
(def (marlin-graph-engine-atomic-effect->vector eff)
  (let ((k (.ref eff 'kind))
        (id (.ref eff 'effect-id)))
    (cond
     ((eq? k 'cas-get)
      (vector 'cas-get id (.ref eff 'key)))
     ((eq? k 'cas-put)
      (vector 'cas-put id (.ref eff 'key) (value->config-string (.ref eff 'payload))))
     ((eq? k 'llm-complete)
      (let ((msg-vecs
             (list->vector
              (map (lambda (m) (vector (car m) (cadr m)))
                   (.ref eff 'messages)))))
        (vector 'llm-complete id (.ref eff 'endpoint) msg-vecs)))
     ((eq? k 'sandbox-run)
      (vector 'sandbox-run id (.ref eff 'program)
              (list->vector (opt-ref eff 'args '()))
              (opt-ref eff 'cwd #f)))
     (else
      (error "unsupported atomic effect kind for C-ABI vector" k)))))

;;; Decodes raw Rust `AtomicEffectReceipt` vectors back into POO receipts for
;;; `drive-graph-actor-step`.
(def (marlin-graph-engine-vector->atomic-receipt vec)
  (let* ((lab-exports (.get LabGraphEngine core exports))
         (k (vector-ref vec 0))
         (id (vector-ref vec 1)))
    (cond
     ((eq? k 'cas-hit)
      ((.ref lab-exports 'make-cas-hit-receipt) id (vector-ref vec 2)))
     ((eq? k 'cas-miss)
      ((.ref lab-exports 'make-cas-miss-receipt) id))
     ((eq? k 'cas-stored)
      ((.ref lab-exports 'make-cas-stored-receipt) id))
     ((eq? k 'llm-completed)
      ((.ref lab-exports 'make-llm-completed-receipt) id (vector-ref vec 2)))
     ((eq? k 'sandbox-exited)
      ((.ref lab-exports 'make-sandbox-exited-receipt)
       id (vector-ref vec 2) (vector-ref vec 3) stderr: (vector-ref vec 4)))
     (else
      ((.ref lab-exports 'make-effect-error-receipt) id (vector-ref vec 2))))))

;;; Helper constructing a live rooted Scheme `UnifiedDriverState.` (1 pure-cas
;;; deterministic task + 2 competing hypotheses x 2 branches) from `#(task-id title kv-digest)`.
(def (marlin-graph-engine-make-demo-driver-state-vector input)
  (let* ((lab-exports (.get LabGraphEngine core exports))
         (tid (vector-ref input 0))
         (title (vector-ref input 1))
         (kv-digest (vector-ref input 2))
         (ob-mod (.ref lab-exports 'make-context-trunk))
         (make-actor (.ref lab-exports 'make-task-actor))
         (make-hyp (.ref lab-exports 'make-competing-hypothesis))
         (make-br (.ref lab-exports 'make-hypothesis-branch-proposal))
         (make-st (.ref lab-exports 'make-unified-driver-state))
         (env (make-capability-envelope
               "vm-owner"
               allowed-caps: '(context-read)
               denied-caps: '(host-egress)
               egress-allowed?: #f))
         (ob (make-obligation
              "ob-vm-1"
              title: "Verify VM Task"
              required-evidence-ids: '("ev-vm-det")))
         (det (make-deterministic-task-node
               "det-vm-cas-1"
               "ob-vm-1"
               "ev-vm-det"
               'funflow-vm-cas
               "vm-in"
               effect-class: 'pure-cas
               read-footprint: '("vm.ss")
               write-footprint: '()))
         (g0 (make-obligation-graph
              "g-vm-driver"
              cut: 1
              obligations: (list ob)
              evidence: '()
              det-tasks: (list det)))
         (trunk (ob-mod "trunk-vm-driver" "ob-vm-1" g0 env
                        shared-context-cut: 1
                        kv-prefix-digest: kv-digest))
         (actor (make-actor tid trunk '("scope-main") title: title))
         (ctx (.o (context-cut := 1)
                  (kv-prefix-digest := kv-digest)
                  (disclosure-depth := 'L3)
                  (has-active-defeater? := #f)
                  (sandbox-admitted? := #t)
                  (cedar-handoff-valid? := #t)))
         (h1 (make-hyp "H1" "Hypothesis Alpha" contradictions: '("c1") open-questions: '("q1")))
         (h2 (make-hyp "H2" "Hypothesis Beta" contradictions: '() open-questions: '("q2")))
         (b1 (make-br "B1" "Check trace A"))
         (b2 (make-br "B2" "Check trace B")))
    (make-st actor g0 ctx
             competing-hypotheses: (list h1 h2)
             branch-proposals: (list b1 b2))))

;;; Thin C-ABI driver step:
;;; Input:  `#(driver-state #(receipt-vec ...))`
;;; Output: `#(next-driver-state phase-sym llm-calls-int cas-hits-int cas-puts-int #(effect-vec ...))`
(def (marlin-graph-engine-step-driver-vector input)
  (let* ((lab-exports (.get LabGraphEngine core exports))
         (drive (.ref lab-exports 'drive-graph-actor-step))
         (st (vector-ref input 0))
         (rcpt-vecs (vector->list (vector-ref input 1)))
         (rcpts (map marlin-graph-engine-vector->atomic-receipt rcpt-vecs))
         (step (drive st rcpts))
         (eff-vecs (list->vector (map marlin-graph-engine-atomic-effect->vector (.ref step 'effects)))))
    (vector (.ref step 'state)
            (.ref step 'phase)
            (.ref step 'llm-calls-emitted)
            (opt-ref step 'cas-hits-observed 0)
            (opt-ref step 'cas-puts-emitted 0)
            eff-vecs)))

;;; Construct a live 2-actor Fleet inside Gambit heap from `#(parent-id sib-id kv-digest)`:
;;;   - `parent-id`: active actor with a `defeater-discovered` bitemporal event (blocker-active + L3 + human-inbox)
;;;   - `sib-id`: active sibling actor with a `pure-cas` deterministic task ready to run & auto-archive!
(def (marlin-graph-engine-make-demo-fleet-vector input)
  (let* ((lab-exports (.get LabGraphEngine core exports))
         (parent-id (vector-ref input 0))
         (sib-id (vector-ref input 1))
         (kv-digest (vector-ref input 2))
         (make-trunk (.ref lab-exports 'make-context-trunk))
         (make-actor (.ref lab-exports 'make-task-actor))
         (enter-detour (.ref lab-exports 'enter-task-actor-detour))
         (make-st (.ref lab-exports 'make-unified-driver-state))
         (make-fleet (.ref lab-exports 'make-graph-fleet-state))
         (spawn-sib (.ref lab-exports 'fleet-spawn-sibling-from-detour))
         (apply-ev (.ref lab-exports 'fleet-apply-bitemporal-event))
         (env (make-capability-envelope "vm-fleet" allowed-caps: '(context-read) denied-caps: '(host-egress) egress-allowed?: #f))
         (ctx (.o (context-cut := 1)
                  (kv-prefix-digest := kv-digest)
                  (disclosure-depth := 'L1)
                  (has-active-defeater? := #f)
                  (sandbox-admitted? := #t)
                  (cedar-handoff-valid? := #t)))
         (ob-p (make-obligation "ob-p" title: "Parent Gate" required-evidence-ids: '("ev-p")))
         (g-p (make-obligation-graph "g-p" cut: 1 obligations: (list ob-p) evidence: '() det-tasks: '()))
         (tr-p (make-trunk "tr-p" "ob-p" g-p env shared-context-cut: 1 kv-prefix-digest: kv-digest))
         (p0 (make-actor parent-id tr-p '("scope-main") title: "Turso Fleet Parent"))
         (p-sq (.ref (enter-detour p0 'side-quest-active "sq-vm-split") 'actor))
         (fl0 (make-fleet (list (make-st p-sq g-p ctx)) peek-set: (list sib-id)))
         (ob-s (make-obligation "ob-s" title: "Sibling Task" required-evidence-ids: '("ev-s")))
         (det-s (make-deterministic-task-node
                 "det-turso-sib" "ob-s" "ev-s" 'funflow-turso "in-s"
                 effect-class: 'pure-cas read-footprint: '("sib.ss") write-footprint: '()))
         (g-s (make-obligation-graph "g-s" cut: 1 obligations: (list ob-s) evidence: '() det-tasks: (list det-s)))
         (fl1 (spawn-sib fl0 parent-id sib-id "Turso Fleet Sibling" g-s sibling-apex-id: "ob-s"))
         (def-ev (.o (event-kind := 'defeater-discovered)
                     (obligation-id := "ob-p")
                     (defeater-id := "def-turso-01"))))
    (apply-ev fl1 parent-id def-ev)))

;;; Thin C-ABI multi-actor Fleet step:
;;; Input:  `#(fleet #(receipt-vec ...) auto-archive?)`
;;; Output: `#(next-fleet #(active-ids...) #(settled-ids...) llm-calls cas-hits cas-puts #(effect-vec ...))`
(def (marlin-graph-engine-step-fleet-vector input)
  (let* ((lab-exports (.get LabGraphEngine core exports))
         (step-fleet (.ref lab-exports 'step-graph-fleet))
         (fl (vector-ref input 0))
         (rcpts (map marlin-graph-engine-vector->atomic-receipt (vector->list (vector-ref input 1))))
         (auto-arch? (vector-ref input 2))
         (res (step-fleet fl rcpts auto-archive?: auto-arch?))
         (next-fl (.ref res 'fleet))
         (active-ids (list->vector (map (lambda (st) (.ref (.ref st 'actor) 'task-id))
                                        (.ref next-fl 'active-drivers))))
         (settled-ids (list->vector (map (lambda (a) (.ref a 'task-id))
                                         (.ref next-fl 'archived-actors))))
         (eff-vecs (list->vector (map marlin-graph-engine-atomic-effect->vector (.ref res 'effects)))))
    (vector next-fl
            active-ids
            settled-ids
            (.ref res 'llm-calls-emitted)
            (.ref res 'cas-hits-observed)
            (.ref res 'cas-puts-emitted)
            eff-vecs)))

;;; Thin C-ABI Fleet checkpoint: `#(fleet cas-key)` -> `#(cas-put id key wire-utf8-string)`
(def (marlin-graph-engine-fleet-checkpoint-vector input)
  (let* ((lab-exports (.get LabGraphEngine core exports))
         (plan-cp (.ref lab-exports 'plan-fleet-cas-checkpoint))
         (eff (plan-cp (vector-ref input 0) (vector-ref input 1))))
    (marlin-graph-engine-atomic-effect->vector eff)))

;;; Thin C-ABI Fleet restore: `#(cas-hit id wire-utf8-string)` -> live `GraphFleetState.`
(def (marlin-graph-engine-fleet-restore-vector input)
  (let* ((lab-exports (.get LabGraphEngine core exports))
         (restore (.ref lab-exports 'restore-fleet-from-cas-receipt))
         (rcpt (marlin-graph-engine-vector->atomic-receipt input)))
    (restore rcpt)))

;;; Thin C-ABI Fleet summary vector for cross-restart assertions:
;;; `fleet` -> `#(#(active-ids...) #(settled-ids...) #(detour-modes...) #(defeater-counts...) #(inbox-counts...) #(visible-tab-ids...))`
(def (marlin-graph-engine-fleet-summary-vector fleet)
  (let* ((lab-exports (.get LabGraphEngine core exports))
         (proj-fn (.ref lab-exports 'project-fleet->workbench-projection))
         (proj (proj-fn fleet))
         (active-drivers (.ref fleet 'active-drivers))
         (active-ids (list->vector (map (lambda (st) (.ref (.ref st 'actor) 'task-id)) active-drivers)))
         (settled-ids (list->vector (map (lambda (a) (.ref a 'task-id)) (.ref fleet 'archived-actors))))
         (detours (list->vector (map (lambda (st) (opt-ref (.ref st 'actor) 'detour-mode 'mainline)) active-drivers)))
         (defeaters (list->vector
                     (map (lambda (st)
                            (foldl (lambda (ob acc) (+ acc (length (.ref ob 'active-defeaters))))
                                   0
                                   (.ref (.ref st 'obligation-graph) 'obligations)))
                          active-drivers)))
         (inboxes (list->vector (map (lambda (st) (length (opt-ref (.ref st 'obligation-graph) 'human-inbox '())))
                                     active-drivers)))
         (vis-tabs (list->vector (map value->config-string (.ref proj 'visible-tab-ids)))))
    (vector active-ids settled-ids detours defeaters inboxes vis-tabs)))
