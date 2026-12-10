;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Declarative Scheme -> MyGo Component DSL (`scheme/ui-elements/mygo-view.ss`).
;;;
;;; Lets ANY Scheme package (`org`, `dired`, `emacs`, `lsp`, ...)
;;; author complete, interactive 120Hz Desktop & Mobile UI buffers and
;;; Minibuffer pickers purely in Scheme — with ZERO Go or Rust package code!
;;;
;;; Flattens bounded component trees (MAR-UI-R03: max 512 nodes, depth 24)
;;; purely functionally (zero mutation, fail-closed on budget overflow)
;;; into uniform `ui.node` native C-ABI vectors transported through the single
;;; `UnifiedSchemeBridge` and rendered natively by Go `buffer.RenderSchemeView`.
(import (only-in :clan/poo/object .get .o)
        "./bridge-record.ss")
(export mygo-col
        mygo-row
        mygo-header
        mygo-scroll
        mygo-panel
        mygo-card
        mygo-badge
        mygo-text
        mygo-button
        mygo-spacer
        mygo-flatten-view
        mygo-picker-item
        ui-element->mygo-nodes)

(def (make-ui-node v-comp v-title v-summary v-tone v-action v-active? v-bold? v-mono? v-size v-gap v-pad v-grow? v-children)
  (.o comp: v-comp
      title: v-title
      summary: v-summary
      tone: v-tone
      action: v-action
      active: v-active?
      bold: v-bold?
      mono: v-mono?
      size: v-size
      gap: v-gap
      pad: v-pad
      grow: v-grow?
      children: v-children))

(def (mygo-col children (gap 8) (pad 0) (grow #f))
  (make-ui-node "col" "" "" "normal" "" #f #f #f 0 gap pad grow children))

(def (mygo-row children (gap 8) (pad 0) (grow #f))
  (make-ui-node "row" "" "" "normal" "" #f #f #f 0 gap pad grow children))

(def (mygo-header children)
  (make-ui-node "header" "" "" "normal" "" #f #f #f 0 8 14 #f children))

(def (mygo-scroll children (pad 14))
  (make-ui-node "scroll" "" "" "normal" "" #f #f #f 0 8 pad #t children))

(def (mygo-panel title tone children)
  (make-ui-node "panel" title "" tone "" #f #t #f 12 8 12 #f children))

(def (mygo-card children (action "") (tone "normal"))
  (make-ui-node "card" "" "" tone action #f #f #f 0 10 10 #f children))

(def (mygo-badge label (tone "accent"))
  (make-ui-node "badge" label "" tone "" #f #t #t 10 0 0 #f '()))

(def (mygo-text title (tone "normal") (bold #f) (mono #f) (size 13) (subtitle "") (grow #f) (action ""))
  (make-ui-node "text" title subtitle tone action #f bold mono size 2 0 grow '()))

(def (mygo-button label action (tone "accent") (active #f))
  (make-ui-node "button" label "" tone action active #t #f 12 0 0 #f '()))

(def (mygo-spacer)
  (make-ui-node "spacer" "" "" "normal" "" #f #f #f 0 0 0 #t '()))

(def *mygo-max-nodes* 512)
(def *mygo-max-depth* 24)

(def (build-node-record id parent-id node)
  (make-bridge-record-vec
    id
    "ui.node"
    (.get node title)
    (.get node summary)
    ""
    0
    0
    (list (cons "parent" parent-id)
          (cons "comp" (.get node comp))
          (cons "tone" (.get node tone))
          (cons "action" (.get node action))
          (cons "active" (if (.get node active) "true" "false"))
          (cons "bold" (if (.get node bold) "true" "false"))
          (cons "mono" (if (.get node mono) "true" "false"))
          (cons "size" (number->string (.get node size)))
          (cons "gap" (number->string (.get node gap)))
          (cons "pad" (number->string (.get node pad)))
          (cons "grow" (if (.get node grow) "true" "false")))))

(def (flatten-children children parent-id depth seq acc)
  (if (null? children)
    (values seq acc)
    (let-values (((next-seq next-acc) (flatten-node (car children) parent-id depth seq acc)))
      (flatten-children (cdr children) parent-id depth next-seq next-acc))))

(def (flatten-node node parent-id depth seq acc)
  (unless node
    (error "mygo-flatten-view: null child node"))
  (when (> depth *mygo-max-depth*)
    (error "mygo-flatten-view: view tree exceeds maximum depth" depth *mygo-max-depth*))
  (when (>= seq *mygo-max-nodes*)
    (error "mygo-flatten-view: view tree exceeds maximum node budget" seq *mygo-max-nodes*))
  (let* ((id (string-append "n" (number->string seq)))
         (rec (build-node-record id parent-id node))
         (next-acc (cons rec acc)))
    (flatten-children (.get node children) id (+ depth 1) (+ seq 1) next-acc)))

;; Pure functional pre-order flatten of a Scheme `mygo-*` component tree into
;; bounded `ui.node` bridge records (zero `set!`, fail-closed on budget overflow).
(def (mygo-flatten-view root)
  (let-values (((_seq acc) (flatten-node root "" 0 0 '())))
    (reverse acc)))

;; Pure translator from canonical `scheme/ui-elements` native vectors (`text`,
;; `rows`, `columns`, `slot`, `panel`, `sized`, `region`) into `mygo-*` view nodes.
(def (ui-element->mygo-nodes elem)
  (unless (and (vector? elem) (= (vector-length elem) 2))
    (error "ui-element->mygo-nodes: expected canonical 2-slot ui-element vector" elem))
  (let ((tag (vector-ref elem 0))
        (payload (vector-ref elem 1)))
    (case tag
      ((text)
       (let* ((spans (vector->list payload))
              (parts (map (lambda (sp) (vector-ref sp 1)) spans))
              (tone (if (pair? spans) (symbol->string (vector-ref (car spans) 0)) "normal")))
         (mygo-text (str-join parts "") tone)))
      ((rows)
       (mygo-col (map ui-element->mygo-nodes (vector->list payload))))
      ((columns)
       (mygo-row (map ui-element->mygo-nodes (vector->list payload))))
      ((slot)
       (mygo-badge (symbol->string (vector-ref payload 0)) "info"))
      ((sized)
       (ui-element->mygo-nodes (vector-ref payload 2)))
      ((region)
       (let ((id (symbol->string (vector-ref payload 0)))
             (child (ui-element->mygo-nodes (vector-ref payload 2))))
         (mygo-panel id "normal" (list child))))
      ((panel)
       (let ((tone (if (vector-ref payload 0) (symbol->string (vector-ref payload 0)) "normal"))
             (child (ui-element->mygo-nodes (vector-ref payload 3))))
         (mygo-panel "Panel" tone (list child))))
      (else
       (error "ui-element->mygo-nodes: unsupported ui-element tag" tag)))))

;; Uniform Minibuffer picker candidate record (`ui.picker_item`) consumed by Go's
;; single generic `ModeBridgePicker`.
(def (mygo-picker-item id name desc annotation action (path "") (line 0))
  (make-bridge-record-vec
    id
    "ui.picker_item"
    name
    desc
    path
    line
    line
    (list (cons "annotation" annotation)
          (cons "action" action))))
