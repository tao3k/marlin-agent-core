;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Canonical Marlin AgentTooling Yuanxu Module (`(agent-tooling +sandbox)`).
;;; Core publishes declarative tool declarations & rooted C-ABI projection;
;;; `+sandbox` inherits Lab's `(sandbox +nono +fanout)` for declarative NONO
;;; closures and dynamic shared-context SubAgent fan-out (RFC 40.186).

(import (only-in :clan/poo/object .def .o)
        (only-in "./config.ss" ToolingScope)
        (only-in "./types.ss" ToolingScopeContract))

(export AgentTooling)

(.def AgentTooling
  identity: 'agent-tooling
  tags: '(tooling sandbox governance)
  core: (.o (scope-contract := ToolingScopeContract)
            (exports := ToolingScope))
  features: '(sandbox))
