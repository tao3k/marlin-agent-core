;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Rooted Scheme values only. Rust validates the shape and owns provider JSON.
(import (only-in :marlin-agent-core/c-abi/roots marlin-rooted-call)
        (only-in :clan/poo/object .get)
        (only-in :marlin-agent-core/agent-tooling/config ToolingScope)
        (only-in :marlin-agent-core/agent-tooling/features/sandbox/funcs
                 admit-and-project-sandbox-fanout))
(export marlin-tooling-project
        marlin-sandbox-fanout-project)

(def (marlin-tooling-project _)
  ((.get ToolingScope project)))

(def (marlin-sandbox-fanout-project plan)
  (admit-and-project-sandbox-fanout plan))

(begin-foreign
  (c-define (tooling-project root) (int64) int64
    "marlin_tooling_project" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/tooling#marlin-tooling-project))
  (c-define (sandbox-fanout-project root) (int64) int64
    "marlin_sandbox_fanout_project" "extern"
    (marlin-agent-core/c-abi/roots#marlin-rooted-call root
      marlin-agent-core/c-abi/tooling#marlin-sandbox-fanout-project)))
