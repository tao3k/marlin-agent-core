;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Shared POO contract for any Scheme package bridge module plugged into
;;; `scheme/ui-bridge` without creating a circular dependency back to the hub.
(import (only-in :clan/poo/object .cc)
        (only-in :clan/poo/type Record String Type.))
(export ProcContract
        OptionalProcContract
        BridgeModuleContract)

(def ProcContract
  (.cc Type. '.element? procedure?))

(def OptionalProcContract
  (.cc Type. '.element? (lambda (x) (or (not x) (procedure? x)))))

(def BridgeModuleContract
  (Record
    namespace: [String]
    owner-id: [String]
    description: [String]
    handle-query: [ProcContract]
    handle-command: [OptionalProcContract]))
