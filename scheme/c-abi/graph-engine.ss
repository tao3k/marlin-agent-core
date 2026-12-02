;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Native C-ABI entrypoint projecting Session-free GraphEngine TaskActor
;;; dispatch requests, anti-split-brain fencing-epoch receipt reconciliations,
;;; and pinned-Index Workbench tabs as rooted Scheme vectors for Rust
;;; (`marlin-gerbil-scheme` / `marlin-agent-graph`).
(import (only-in :clan/poo/object .get)
        (only-in :marlin-agent-core/c-abi/roots marlin-rooted-call)
        (only-in :marlin-agent-core/graph-engine/interface GraphEngine)
        (only-in :marlin-agent-core/policy/governance
                 marlin-governance-project-vector))
(export marlin-graph-engine-dispatch-vector
        marlin-graph-engine-reconcile-receipt-vector-abi
        marlin-graph-engine-workbench-tabs-vector
        marlin-graph-engine-governed-context-vector-abi
        marlin-graph-engine-step-driver-vector-abi
        marlin-graph-engine-make-demo-fleet-vector-abi
        marlin-graph-engine-step-fleet-vector-abi
        marlin-graph-engine-fleet-restore-vector-abi
        marlin-graph-engine-fleet-controller-open-vector-abi
        marlin-graph-engine-fleet-controller-dispatch-vector-abi
        marlin-graph-engine-fleet-controller-audit-capsule-vector-abi
        marlin-graph-engine-solve-org-context-vector-abi
        marlin-governance-project-vector-abi)

(def (marlin-graph-engine-dispatch-vector input)
  ((.get GraphEngine core exports project-dispatch-vector) input))

(def (marlin-graph-engine-reconcile-receipt-vector-abi input)
  ((.get GraphEngine core exports reconcile-receipt-vector) input))

(def (marlin-graph-engine-workbench-tabs-vector input)
  ((.get GraphEngine core exports project-workbench-tabs-vector) input))

(def (marlin-graph-engine-governed-context-vector-abi input)
  ((.get GraphEngine core exports project-governed-context-vector) input))

(def (marlin-graph-engine-step-driver-vector-abi input)
  ((.get GraphEngine core exports step-driver-vector) input))

(def (marlin-graph-engine-make-demo-fleet-vector-abi input)
  ((.get GraphEngine core exports make-demo-fleet-vector) input))

(def (marlin-graph-engine-step-fleet-vector-abi input)
  ((.get GraphEngine core exports step-fleet-vector) input))

(def (marlin-graph-engine-fleet-restore-vector-abi input)
  ((.get GraphEngine core exports fleet-restore-vector) input))

(def (marlin-graph-engine-fleet-controller-open-vector-abi input)
  ((.get GraphEngine core exports fleet-workbench-controller-open-vector) input))

(def (marlin-graph-engine-fleet-controller-dispatch-vector-abi input)
  ((.get GraphEngine core exports fleet-workbench-controller-dispatch-vector) input))

(def (marlin-graph-engine-fleet-controller-audit-capsule-vector-abi input)
  ((.get GraphEngine core exports fleet-workbench-controller-audit-capsule-vector) input))

(def (marlin-graph-engine-solve-org-context-vector-abi input)
  ((.get GraphEngine core exports solve-org-context-vector) input))

(def (marlin-governance-project-vector-abi input)
  (marlin-governance-project-vector input))

(begin-foreign
  (c-define (graph-engine-dispatch-vector root) (int64) int64
    "marlin_graph_engine_dispatch_vector" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-dispatch-vector))
  (c-define (graph-engine-reconcile-receipt-vector root) (int64) int64
    "marlin_graph_engine_reconcile_receipt_vector" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-reconcile-receipt-vector-abi))
  (c-define (graph-engine-workbench-tabs-vector root) (int64) int64
    "marlin_graph_engine_workbench_tabs_vector" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-workbench-tabs-vector))
  (c-define (graph-engine-governed-context-vector root) (int64) int64
    "marlin_graph_engine_governed_context_vector" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-governed-context-vector-abi))
  (c-define (graph-engine-step-driver-vector root) (int64) int64
    "marlin_graph_engine_step_driver_vector" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-step-driver-vector-abi))
  (c-define (graph-engine-make-demo-fleet-vector root) (int64) int64
    "marlin_graph_engine_make_demo_fleet_vector" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-make-demo-fleet-vector-abi))
  (c-define (graph-engine-step-fleet-vector root) (int64) int64
    "marlin_graph_engine_step_fleet_vector" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-step-fleet-vector-abi))
  (c-define (graph-engine-fleet-restore-vector root) (int64) int64
    "marlin_graph_engine_fleet_restore_vector" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-fleet-restore-vector-abi))
  (c-define (graph-engine-fleet-controller-open-vector root) (int64) int64
    "marlin_graph_engine_fleet_controller_open_vector" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-fleet-controller-open-vector-abi))
  (c-define (graph-engine-fleet-controller-dispatch-vector root) (int64) int64
    "marlin_graph_engine_fleet_controller_dispatch_vector" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-fleet-controller-dispatch-vector-abi))
  (c-define (graph-engine-fleet-controller-audit-capsule-vector root) (int64) int64
    "marlin_graph_engine_fleet_controller_audit_capsule_vector" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-fleet-controller-audit-capsule-vector-abi))
  (c-define (graph-engine-solve-org-context-vector root) (int64) int64
    "marlin_graph_engine_solve_org_context_vector" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/graph-engine#marlin-graph-engine-solve-org-context-vector-abi))
  (c-define (governance-project-vector root) (int64) int64
    "marlin_governance_project_vector" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/graph-engine#marlin-governance-project-vector-abi)))
