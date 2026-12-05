;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Yuanxu POO type contracts for Marlin's `repair` module and its opt-in
;;; `+ast-patch` feature (`scheme/repair`).
(import (only-in :clan/poo/object .cc object?)
        (only-in :clan/poo/type Bool Exactly Fun List Object Record String Symbol Tuple Type.))
(export RepairForm
        RepairVector
        RepairResultVector
        RepairAstPatchSpec
        RepairStyleFinding
        RepairSnippetOrOpts
        RepairScopeContract
        RepairAstPatchOpsContract
        RepairAstPatchContract)

(def RepairForm (.cc Type. '.element? (lambda (x) (or (pair? x) (null? x)))))
(def RepairVector (.cc Type. '.element? vector?))
(def RepairResultVector (Tuple RepairForm (List Symbol)))
(def RepairAstPatchSpec
  (.cc Type. '.element? (lambda (x) (or (object? x) (and (list? x) (andmap pair? x))))))
(def RepairStyleFinding
  (.cc Type. '.element? (lambda (x) (and (list? x) (= (length x) 6)))))
(def RepairSnippetOrOpts
  (.cc Type. '.element? (lambda (x) (or (string? x) (and (list? x) (andmap pair? x))))))

(def RepairScopeContract
  (.cc (Record identity: [(Exactly 'marlin/repair)]
               policy: [Object]
               read-and-repair: [(Fun RepairResultVector <- String Object)]
               repair-ast: [(Fun RepairResultVector <- RepairForm Object)]
               suggest-relations: [(Fun (List String) <- Symbol (List Symbol))]
               format-canonical: [(Fun String <- RepairForm)])
       identity: 'marlin/repair))

(def RepairAstPatchOpsContract
  (Record build-request: [(Fun Object <- RepairAstPatchSpec)]
          validate-request: [(Fun Bool <- Object)]
          from-style-finding: [(Fun Object <- RepairStyleFinding String RepairSnippetOrOpts)]
          project-vector: [(Fun RepairVector <- Object)]))

(def RepairAstPatchContract
  (.cc (Record ast-patch: [RepairAstPatchOpsContract])
       identity: 'marlin/repair/ast-patch))
