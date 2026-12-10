;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Type contracts for Marlin's Frontier 1 Machine-Native Relational Coding Style
;;; Engine (`scheme/ast-style`).
(import (only-in :clan/poo/object .cc)
        (only-in :clan/poo/number Integer)
        (only-in :clan/poo/type Bool Exactly Fun List Object Record String Type.))
(export AstStyleEdb
        AstStyleFindingRows
        AstStyleCostTuple
        AstStyleScopeContract)

(def AstStyleEdb
  (.cc Type. '.element? (lambda (x) (and (list? x) (andmap pair? x)))))
(def AstStyleFindingRows
  (.cc Type. '.element? (lambda (x) (and (list? x) (andmap list? x)))))
(def AstStyleCostTuple (List Integer))

(def AstStyleScopeContract
  (.cc (Record identity: [(Exactly 'marlin/ast-style)]
               registry: [Object]
               evaluate-edb: [(Fun AstStyleFindingRows <- AstStyleEdb)]
               project-contract: [(Fun String <- String String (List String))]
               cost-tuple: [(Fun AstStyleCostTuple <- AstStyleFindingRows)]
               cost-less?: [(Fun Bool <- AstStyleCostTuple AstStyleCostTuple)])
       identity: 'marlin/ast-style))
