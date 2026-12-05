;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Boundary: POO contracts for Marlin `(agent-tooling +sandbox)` native
;;; rooted C-ABI projections (zero JSON in Scheme).

(import (only-in :clan/poo/object .cc .ref .slot? object?)
        (only-in :clan/poo/number Integer)
        (only-in :clan/poo/type Bool Enum Nullable String Symbol Tuple Type. define-type element?))

(export SandboxScheduleModeType
        SandboxNetworkModeType
        SandboxScopeLevelType
        SandboxDisclosureLevelType
        NativeSandboxWorkerProjection
        NativeSandboxFanoutEnvelopeProjection
        AgentToolingSandboxFeatureContract)

(def (vector-of? elem-type)
  (lambda (value)
    (and (vector? value)
         (let loop ((i 0) (n (vector-length value)))
           (or (= i n)
               (and (element? elem-type (vector-ref value i))
                    (loop (+ i 1) n)))))))

(def StringVector (.cc Type. '.element? (vector-of? String)))
(def SymbolVector (.cc Type. '.element? (vector-of? Symbol)))

(def SandboxScheduleModeType (Enum parallel-matrix serialized-pinned))
(def SandboxNetworkModeType (Enum blocked proxy-only allow-all))
(def SandboxScopeLevelType (Enum scratch-only readonly-closure project-workspace host-unrestricted))
(def SandboxDisclosureLevelType (Enum l0-digest l1-summary l2-structured l3-defeater l4-raw))

;;; Rooted C-ABI worker tuple:
;;; #(scenario-id worker-id command #(args...) scratch-dir scope-level
;;;   network-mode cpu-budget memory-mb-budget timeout-ms #(caps...)
;;;   cpu-pin-core attenuation-verified?)
(def NativeSandboxWorkerProjection
  (Tuple String String String StringVector String SandboxScopeLevelType
         SandboxNetworkModeType Integer Integer Integer SymbolVector
         (Nullable Integer) Bool))

(def NativeSandboxWorkersVector
  (.cc Type. '.element? (vector-of? NativeSandboxWorkerProjection)))

;;; Rooted C-ABI fan-out admission envelope tuple:
;;; #(schema plan-id closure-digest #(ro-inputs...) schedule-mode
;;;   max-concurrency max-process-budget session-id base-context-cut
;;;   next-context-cut kv-prefix-digest acl-epoch disclosure-floor
;;;   min-disclosure-on-failure atomic-commit? #(workers...))
(def NativeSandboxFanoutEnvelopeProjection
  (Tuple Symbol String String StringVector SandboxScheduleModeType
         Integer Integer String Integer Integer String Integer
         SandboxDisclosureLevelType SandboxDisclosureLevelType Bool
         NativeSandboxWorkersVector))

(define-type (AgentToolingSandboxFeatureContract @ Type.)
  identity: 'marlin/agent-tooling/sandbox-feature
  .element?: (lambda (scope)
               (and (object? scope)
                    (.slot? scope 'sandbox)
                    (object? (.ref scope 'sandbox))
                    (.slot? (.ref scope 'sandbox) 'admit-and-project)
                    (procedure? (.ref (.ref scope 'sandbox) 'admit-and-project)))))
