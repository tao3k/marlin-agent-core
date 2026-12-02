;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Boundary: Marlin-side functional orchestration composing `agentic-ai-lab`'s
;;; pure `GraphEngine` library with Marlin's Task Workbench UI, Rust-facing
;;; LoopGraph continuation native ABI, and opt-in `+sqlite-turso` WAL boundary.
;;;
;;; Module layout:
;;;   - `prototypes.ss`:    POO projection & governed-context prototypes
;;;   - `abi-vectors.ss`:   flat rooted-vector C-ABI admission & projection rules
;;;   - `effect-bridge.ss`: Atomic Effect C-ABI bridge & Fleet driver/checkpoint vectors
;;;   - `funcs.ss`:         workbench/continuation/Turso orchestration & unified facade

(import (only-in :clan/poo/object .get .o .ref .slot? object?)
        (only-in :std/list/list any foldl)
        (rename-in (only-in :tao3k/agentic-ai-lab/modules/graph-engine/interface
                            GraphEngine)
                   (GraphEngine LabGraphEngine))
        (only-in :marlin-agent-core/context-system/convergence
                 marlin-converge-assembly
                 marlin-converge-runtime-overlay)
        (only-in "./prototypes.ss"
                 MarlinLoopContinuation.
                 MarlinCompiledLoopGraph.
                 MarlinGovernedContextResult.)
        (rename-in (only-in "./journal.ss" MarlinDurableJournal)
                   (MarlinDurableJournal LabDurableJournal))
        (only-in "./abi-vectors.ss"
                 opt-ref
                 value->config-string
                 normalize-disclosure-depth
                 marlin-graph-engine-project-dispatch-vector
                 marlin-graph-engine-reconcile-receipt-vector
                 marlin-graph-engine-project-workbench-tabs-vector
                 marlin-graph-engine-project-governed-context-vector)
        (only-in "./effect-bridge.ss"
                 marlin-graph-engine-atomic-effect->vector
                 marlin-graph-engine-vector->atomic-receipt
                 marlin-graph-engine-make-demo-driver-state-vector
                 marlin-graph-engine-step-driver-vector
                 marlin-graph-engine-make-demo-fleet-vector
                 marlin-graph-engine-step-fleet-vector
                 marlin-graph-engine-fleet-checkpoint-vector
                 marlin-graph-engine-fleet-restore-vector
                 marlin-graph-engine-fleet-summary-vector)
        (only-in "./org-session-abi.ss"
                 marlin-graph-engine-solve-org-context-vector))

(export marlin-graph-engine-project-workbench-ui
        marlin-graph-engine-dispatch->continuation
        marlin-graph-engine-execute-turso-dispatch!
        marlin-graph-engine-assemble-governed-context
        marlin-graph-engine-project-dispatch-vector
        marlin-graph-engine-reconcile-receipt-vector
        marlin-graph-engine-project-workbench-tabs-vector
        marlin-graph-engine-project-governed-context-vector
        marlin-graph-engine-atomic-effect->vector
        marlin-graph-engine-vector->atomic-receipt
        marlin-graph-engine-make-demo-driver-state-vector
        marlin-graph-engine-step-driver-vector
        marlin-graph-engine-make-demo-fleet-vector
        marlin-graph-engine-step-fleet-vector
        marlin-graph-engine-fleet-checkpoint-vector
        marlin-graph-engine-fleet-restore-vector
        marlin-graph-engine-fleet-summary-vector
        marlin-graph-engine-solve-org-context-vector)

(def (error-list->reason errors)
  (if (null? errors)
    "marlin-dispatch-rejected"
    (foldl (lambda (e acc)
             (string-append acc "," (value->config-string e)))
           (value->config-string (car errors))
           (cdr errors))))

;;; Pure UI projection: turns Session-free `TaskActor.`s + `TaskActorIndex.`
;;; into `WorkbenchTabProjection`, optionally projecting through a caller-supplied
;;; `package-builder` (e.g. `make-marlin-task-workbench-package` from `ui`) so
;;; sibling Yuanxu modules stay cleanly decoupled.
(def (marlin-graph-engine-project-workbench-ui
      actors
      index
      peek-set: (peek-set '())
      focused-task-id: (focused-task-id #f)
      focused-tab-archive: (focused-tab-archive 'on-blur)
      disclosure-level: (disclosure-level 'L1)
      nerd-icons?: (nerd-icons? #f)
      package-builder: (package-builder #f))
  (let* ((lab-exports (.get LabGraphEngine core exports))
         (project-tabs (.ref lab-exports 'project-task-actors->workbench-tabs))
         (projection (project-tabs
                      actors
                      index
                      peek-set: peek-set
                      focused-task-id: focused-task-id
                      focused-tab-archive: focused-tab-archive))
         (ui-package (and package-builder
                          (package-builder
                           projection
                           disclosure-level: disclosure-level
                           nerd-icons?: nerd-icons?))))
    (.o (session-free? := #t)
        (tab-projection := projection)
        (ui-package))))

;;; Pure Rust-facing native ABI projection: translates a `make-graph-marlin-dispatch`
;;; result (admitted `MarlinDispatchEnvelope.` OR fail-closed rejection) into the
;;; exact typed POO continuation projection (`marlin.agent.gerbil-loop-continuation`
;;; / `marlin.agent.gerbil_loop_graph_continuation.v1`) consumed by Marlin's Rust
;;; controller. Never serializes text protocols or manufactures Rust handlers.
(def (marlin-graph-engine-dispatch->continuation
      dispatch-result
      executor-id: (executor-id "marlin.graph_engine.executor")
      settlement-outcome: (settlement-outcome 'converged))
  (let* ((lab-exports (.get LabGraphEngine core exports))
         (dispatch->alist (.ref lab-exports 'marlin-dispatch->alist))
         (admitted? (opt-ref dispatch-result 'admitted? #f))
         (errors (opt-ref dispatch-result 'errors '())))
    (if (not admitted?)
      (let ((reason (error-list->reason errors)))
        (.o (:: @ MarlinLoopContinuation.)
            (action := (.o (kind := "escalate_to_human") (reason)))
            (diagnostics := (list (string-append "graph_engine_dispatch=blocked:" reason)))))
      (let* ((env (.ref dispatch-result 'envelope))
             (op (.ref env 'operation))
             (tid (.ref env 'task-id))
             (rid (.ref env 'request-id))
             (abi-alist (dispatch->alist env))
             (config-rows
              (list (cons "request_id" rid)
                    (cons "task_id" tid)
                    (cons "operation" (value->config-string op))
                    (cons "fencing_epoch" (value->config-string (.ref env 'fencing-epoch)))
                    (cons "scope_mode" (value->config-string (.ref env 'scope-mode)))
                    (cons "substrate_target" (value->config-string (.ref env 'substrate-target)))
                    (cons "join_node_id" (value->config-string (.ref env 'join-node-id)))
                    (cons "kv_prefix_digest" (value->config-string (.ref env 'kv-prefix-digest)))
                    (cons "session_free" "true")))
             (action
              (cond
               ((eq? op 'commit-settlement)
                (if (eq? settlement-outcome 'converged)
                  (.o (kind := "stop_completed"))
                  (.o (kind := "stop_failed"))))
               (else
                (let ((compiled
                       (.o (:: @ MarlinCompiledLoopGraph.)
                           (graph_id := (string-append "graph-engine:" tid))
                           (nodes := (list (.o (id := (string-append tid ":" (symbol->string op)))
                                               (executor := executor-id)
                                               (config := config-rows))))
                           (edges := '()))))
                  (.o (kind := "continue_with_graph")
                      (compiled_graph := compiled))))))
             (diags (list (string-append "graph_engine_dispatch=" (symbol->string op))
                          (string-append "fencing_epoch=" (number->string (.ref env 'fencing-epoch)))
                          (string-append "abi_fields=" (number->string (length abi-alist))))))
        (.o (:: @ MarlinLoopContinuation.)
            (action)
            (diagnostics := diags))))))

;;; Explicit `!` Marlin host execution boundary: executes a validated
;;; `MarlinDispatchEnvelope.` against Marlin's `LabDurableJournal` (SQLite/Turso
;;; WAL) and immediately reconciles the resulting `MarlinExecutionReceipt.`
;;; against `actor` (enforcing the `fencing-epoch` anti-split-brain guard).
(def (marlin-graph-engine-execute-turso-dispatch!
      journal
      actor
      dispatch-envelope
      join-node-id: (join-node-id #f)
      branch-outcomes: (branch-outcomes '())
      executed-wave-ids: (executed-wave-ids '()))
  (let* ((lab-exports (.get LabGraphEngine core exports))
         (make-receipt-fn (.ref lab-exports 'make-marlin-receipt))
         (reconcile-fn (.ref lab-exports 'reconcile-marlin-receipt))
         (intent (.ref dispatch-envelope 'journal-handoff))
         (receive! (.ref LabDurableJournal 'receive!))
         (begin! (.ref LabDurableJournal 'begin!))
         (put! (.ref LabDurableJournal 'put!))
         (commit! (.ref LabDurableJournal 'commit!))
         (verify! (.ref LabDurableJournal 'verify!))
         (rows-fn (.ref LabDurableJournal 'rows)))
    (when intent
      (let ((event-id (.ref intent 'event-id))
            (event-payload (.ref intent 'event-payload))
            (state-key (.ref intent 'state-key))
            (snap (.ref intent 'inert-snapshot)))
        (receive! journal event-id event-payload)
        (begin! journal event-id)
        (put! journal state-key snap)
        (commit! journal)))
    (let* ((head-hash (verify! journal))
           (j-epoch (max 1 (length (rows-fn journal))))
           (receipt (make-receipt-fn
                     (.ref dispatch-envelope 'request-id)
                     (.ref dispatch-envelope 'task-id)
                     (.ref dispatch-envelope 'fencing-epoch)
                     status: 'ok
                     journal-epoch: j-epoch
                     chain-head-hash: head-hash
                     executed-wave-ids: executed-wave-ids
                     branch-outcomes: branch-outcomes
                     substrate: 'sqlite-turso))
           (reconciled (reconcile-fn actor receipt join-node-id: join-node-id)))
      (.o (receipt)
          (reconciled)
          (accepted? := (.ref reconciled 'accepted?))
          (reason := (.ref reconciled 'reason))
          (actor := (.ref reconciled 'actor))))))

;;; Compose Lab `GraphEngine`'s governed `ai-agentic-context` trunk assembly
;;; (Two-Zone KV-Prefix digest, MINJA quarantine, L3 active-defeater floor,
;;; Nono Lethal-Trifecta sandbox gate, inert Cedar handoff) with Marlin's
;;; Design 165 runtime detour overlay (`blocker-active` -> `auto-archive: #f`),
;;; returning a pure POO governed-context bundle + ready 13-slot C-ABI vector.
(def (marlin-graph-engine-assemble-governed-context
      task-id
      trunk-id
      apex-obligation-id
      obligation-graph
      capability-envelope
      org-text
      frozen-entries: (frozen-entries '())
      memory-candidates: (memory-candidates '())
      cedar-handoff: (cedar-handoff #f)
      sandbox-admission: (sandbox-admission #f)
      detour-mode: (detour-mode 'mainline))
  (let* ((lab-exports (.get LabGraphEngine core exports))
         (make-governed-trunk (.ref lab-exports 'make-governed-context-trunk))
         (bundle (make-governed-trunk
                  trunk-id
                  apex-obligation-id
                  obligation-graph
                  capability-envelope
                  org-text
                  frozen-entries: frozen-entries
                  memory-candidates: memory-candidates
                  cedar-handoff: cedar-handoff
                  sandbox-admission: sandbox-admission))
         (assembly (marlin-converge-assembly '(env durable ui-workbench context-system)))
         (overlay (marlin-converge-runtime-overlay
                   assembly
                   (list (cons 'durable (.o (detour-state := detour-mode))))))
         (ctx-resolved (.ref (.ref overlay 'effective-configs) 'context-system))
         (auto-archive? (and (object? ctx-resolved)
                             (.slot? ctx-resolved 'auto-archive)
                             (.ref ctx-resolved 'auto-archive)))
         (cut-val (.ref obligation-graph 'cut))
         (kv-dig (.ref bundle 'kv-prefix-digest))
         (depth (normalize-disclosure-depth (.ref bundle 'effective-disclosure-depth)))
         (quarantined (let ((q (.ref bundle 'quarantined-excluded)))
                        (cond ((fixnum? q) q)
                              ((list? q) (length q))
                              (else 0))))
         (has-defeater? (and (any (lambda (ob) (pair? (.ref ob 'active-defeaters)))
                                  (.ref obligation-graph 'obligations))
                             #t))
         (sandbox-ok? (or (not sandbox-admission) (.ref sandbox-admission 'admitted?)))
         (cedar-ok? (or (not cedar-handoff) (.ref cedar-handoff 'policy-valid?)))
         (abi-vector (marlin-graph-engine-project-governed-context-vector
                      (vector task-id cut-val kv-dig depth has-defeater?
                              quarantined sandbox-ok? cedar-ok?
                              detour-mode auto-archive?))))
    (.o (:: @ MarlinGovernedContextResult.)
        (admitted? := (and (.ref bundle 'admitted?) (vector-ref abi-vector 1)))
        (reason := (or (vector-ref abi-vector 12) (.ref bundle 'reason)))
        (trunk-bundle := bundle)
        (design165-overlay := overlay)
        (auto-archive-enabled? := auto-archive?)
        (abi-vector))))
