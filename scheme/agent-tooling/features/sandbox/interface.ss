;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Yuanxu Feature declaration for Marlin `(agent-tooling +sandbox)`.

(import (only-in :clan/poo/object .def)
        (only-in "./types.ss" AgentToolingSandboxFeatureContract)
        (only-in "./objects.ss" EnableAgentToolingSandbox))

(export Feature)

(.def Feature
  requires: '()
  implied-modules: '()
  refine: EnableAgentToolingSandbox
  contract: AgentToolingSandboxFeatureContract)
