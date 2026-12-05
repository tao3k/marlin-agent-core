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
        mygo-picker-item)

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

;; Pre-order flatten a Scheme `mygo-*` component tree into flat `ui.node` bridge records.
(def (mygo-flatten-view root)
  (let ((out '())
        (seq 0))
    (def (visit node parent-id depth)
      (when (and node (< seq *mygo-max-nodes*) (<= depth *mygo-max-depth*))
        (let* ((id (string-append "n" (number->string seq)))
               (comp (.get node comp))
               (title (.get node title))
               (summary (.get node summary))
               (tone (.get node tone))
               (action (.get node action))
               (active (.get node active))
               (bold (.get node bold))
               (mono (.get node mono))
               (size (.get node size))
               (gap (.get node gap))
               (pad (.get node pad))
               (grow (.get node grow))
               (children (.get node children))
               (facets (list (cons "parent" parent-id)
                             (cons "comp" comp)
                             (cons "tone" tone)
                             (cons "action" action)
                             (cons "active" (if active "true" "false"))
                             (cons "bold" (if bold "true" "false"))
                             (cons "mono" (if mono "true" "false"))
                             (cons "size" (number->string size))
                             (cons "gap" (number->string gap))
                             (cons "pad" (number->string pad))
                             (cons "grow" (if grow "true" "false")))))
          (set! seq (+ seq 1))
          (set! out (cons (make-bridge-record-vec id "ui.node" title summary "" 0 0 facets) out))
          (for-each (lambda (ch) (visit ch id (+ depth 1))) children))))
    (visit root "" 0)
    (reverse out)))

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
