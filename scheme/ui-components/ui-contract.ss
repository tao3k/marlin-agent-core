;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Shared UI publication contract owned below `scheme-package-hooks` and `ui`
;;; so package hooks and the terminal workbench form a strict acyclic DAG.
(import (only-in :clan/poo/object .cc)
        (only-in :clan/poo/mop ClosGenericFunction ClosGenericProtocol)
        (only-in :clan/poo/type Bool Fun Function Object Type. element?)
        (only-in :clan/poo/type Exactly List Or Record String)
        (only-in "./bounds.ss" marlin-ui-bounded-list?))

(export UiScopeContract ui-method-factories?)

(def UiIdentity (.cc Type. '.element? symbol?))
(def UiContribution (Record identity: [UiIdentity] label: [String]))
(def UiTextContent (Record kind: [(Exactly 'text)] text: [String]))
(def UiFieldContent (Record kind: [(Exactly 'field)] label: [String] value: [String]))
(def (bounded-list-type item-type limit)
  (let (items (List item-type))
    (.cc Type. '.element?
         (lambda (value)
           (and (marlin-ui-bounded-list? value limit) (element? items value))))))
(def UiContent
  (.cc Type. '.element?
       (lambda (value)
         (or (element? UiTextContent value) (element? UiFieldContent value)))))
(def UiExtensionRegion
  (Record identity: [UiIdentity] kind: [(Exactly 'extension)] label: [String] focusable: [Bool]
          content: [(bounded-list-type UiContent 16)]))
(def UiWorkbenchFacts
  (Record model: [String] session: [String] contributions: [(bounded-list-type UiContribution 8)]
          extensions: [(bounded-list-type UiExtensionRegion 16)]))
(def UiRegion (Record identity: [UiIdentity] kind: [UiIdentity]))
(def UiWorkbench
  (Record identity: [(Exactly 'workbench)] kind: [(Exactly 'workbench)]
          model: [String] session: [String] geometry-policy: [Object]
          transcript-policy: [Object]
          theme-profile: [UiIdentity] tab-style: [UiIdentity]
          theme-palette: [Object] regions: [(List UiRegion)]
          focus-order: [(List UiIdentity)]))
(def UiNativeProjection (.cc Type. '.element? vector?))
(def (ui-method-factories? value)
  (and (vector? value) (<= (vector-length value) 16)
       (andmap procedure? (vector->list value))))
(def UiMethodFactories (.cc Type. '.element? ui-method-factories?))

;; Constructors also validate size and ownership; no runtime authority is conveyed.
(def UiScopeContract
  (.cc (Record workbench: [(Fun UiWorkbench <- UiWorkbenchFacts)]
               profile-workbench: [(Function (list UiWorkbench) (list UiWorkbenchFacts UiIdentity)
                                             optional: (list UiIdentity))]
               project-workbench: [(Fun UiNativeProjection <- UiWorkbench)]
               focus-event: [(Fun Object <- UiWorkbench)]
               previous-focus-event: [(Fun Object <- UiWorkbench)]
               make-dispatch: [(Fun ClosGenericFunction <- UiMethodFactories)]
               dispatch: [(Fun Object <- ClosGenericFunction (Or Object UiIdentity) Object)]
               components: [Object]
               events: [Object] event-protocol: [ClosGenericProtocol])
       identity: 'marlin/ui))
