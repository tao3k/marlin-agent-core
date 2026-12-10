;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Contract for the hook decision publication.

(import (only-in :clan/poo/object .cc)
        (only-in :clan/poo/type Bool Fun Nullable Object Record String))

(export HookSelection AgentHooksScopeContract)

(def HookSelection
  (Record kind: [String] source: [String] selector: [(Nullable String)]
          matched: [Bool] matched-case: [(Nullable String)]
          dynamic-hook-action: [(Nullable Object)]))

(def AgentHooksScopeContract
  (.cc (Record select: [(Fun HookSelection <- (Nullable Object) String Object Object String String)])
       identity: 'marlin/agent-hooks))
