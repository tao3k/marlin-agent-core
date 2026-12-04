;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Boundary: pure rooted C-ABI vector projection for Marlin
;;; `(agent-tooling +sandbox)` (zero JSON serialization in Scheme).

(import (only-in :clan/poo/object .ref)
        (only-in :clan/poo/type validate)
        (only-in "../../../interface.ss" sandbox-fanout-admit)
        "types.ss")

(export project-sandbox-worker
        project-sandbox-fanout-envelope
        admit-and-project-sandbox-fanout)

(def (project-sandbox-worker worker)
  (vector (.ref worker 'scenario-id)
          (.ref worker 'worker-id)
          (.ref worker 'command)
          (list->vector (.ref worker 'args))
          (.ref worker 'scratch-dir)
          (.ref worker 'scope-level)
          (.ref worker 'network-mode)
          (.ref worker 'cpu-budget)
          (.ref worker 'memory-mb-budget)
          (.ref worker 'timeout-ms)
          (list->vector (.ref worker 'capabilities))
          (.ref worker 'cpu-pin-core)
          (.ref worker 'attenuation-verified?)))

(def (project-sandbox-fanout-envelope envelope)
  (let ((projected
         (vector (.ref envelope 'schema)
                 (.ref envelope 'plan-id)
                 (.ref envelope 'closure-digest)
                 (list->vector (.ref envelope 'readonly-inputs))
                 (.ref envelope 'schedule-mode)
                 (.ref envelope 'max-concurrency)
                 (.ref envelope 'max-process-budget)
                 (.ref envelope 'session-id)
                 (.ref envelope 'base-context-cut)
                 (.ref envelope 'next-context-cut)
                 (.ref envelope 'kv-prefix-digest)
                 (.ref envelope 'acl-epoch)
                 (.ref envelope 'disclosure-floor)
                 (.ref envelope 'min-disclosure-on-failure)
                 (.ref envelope 'atomic-commit?)
                 (list->vector (map project-sandbox-worker (.ref envelope 'workers))))))
    (validate NativeSandboxFanoutEnvelopeProjection projected)
    projected))

(def (admit-and-project-sandbox-fanout plan)
  (project-sandbox-fanout-envelope (sandbox-fanout-admit plan)))
