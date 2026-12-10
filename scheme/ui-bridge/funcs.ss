;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Unified Scheme Bridge Hub (`scheme/ui-bridge/funcs.ss`):
;;; Thin C-ABI dispatcher aggregating independent Emacs packages under `scheme/emacs/`.
;;; Adding a new Emacs package requires only implementing a module under `scheme/emacs/`
;;; and plugging it into `DefaultBridgeModules` — ZERO Rust or Go boilerplate.
(import (only-in :clan/poo/object .get .o)
        (only-in :clan/poo/type validate)
        (only-in "../ui-elements/bridge-record.ss"
                 make-bridge-command-vec str-downcase str-suffix? str-trim)
        (only-in "../ui-elements/bridge-types.ss" BridgeModuleContract)
        (only-in "../emacs/magit/funcs.ss" marlin-ui-magit-project-grpc-surface)
        (only-in "../emacs/modes/funcs.ss" marlin-modes-project-grpc-registry)
        (only-in "../emacs/core/funcs.ss" marlin-emacs-project-consult-sources)
        (only-in "./fast-surface.ss" marlin-ui-fast-surface-bootstrap)
        (only-in "../emacs/core/bridge.ss" EmacsBridgeModule)
        (only-in "../emacs/org-mode/funcs.ss" OrgBridgeModule)
        (only-in "../emacs/markdown/funcs.ss" MarkdownBridgeModule)
        (only-in "../emacs/dired/funcs.ss" DiredBridgeModule)
        "./objects.ss")
(export DefaultBridgeModules
        marlin-scheme-bridge-list-namespaces
        marlin-scheme-bridge-register!
        marlin-scheme-bridge-dispatch
        marlin-scheme-bridge-command
        marlin-scheme-bridge-bootstrap)

;; Auto-detect Org Mode vs Markdown by file extension or leading Org directives.
(def (org-document? path payload)
  (let ((lo (str-downcase (str-trim path))))
    (cond
      ((str-suffix? ".org" lo) #t)
      ((or (str-suffix? ".md" lo) (str-suffix? ".markdown" lo)) #f)
      (else
       (let ((t (str-trim payload)))
         (or (string-prefix? "#+" t)
             (string-prefix? "* " t)
             (string-prefix? "** " t)))))))

(def (doc-handle-query verb arg payload)
  (if (org-document? arg payload)
    ((.get OrgBridgeModule handle-query) verb arg payload)
    ((.get MarkdownBridgeModule handle-query) verb arg payload)))

(def (doc-handle-command action arg extra payload)
  (if (org-document? arg payload)
    ((.get OrgBridgeModule handle-command) action arg extra payload)
    (make-bridge-command-vec #f "Command only supported on Org documents" "" arg)))

(def DocBridgeModule
  (.o namespace: "doc"
      owner-id: "marlin.scheme.doc"
      description: "Unified Org Mode & Markdown Document IR router (auto-dispatches .org / .md)"
      handle-query: doc-handle-query
      handle-command: doc-handle-command))

(def DefaultBridgeModules
  (list OrgBridgeModule
        MarkdownBridgeModule
        DocBridgeModule
        EmacsBridgeModule
        DiredBridgeModule))

(def *bridge-registry*
  (let ((ht (make-hash-table)))
    (for-each
      (lambda (m)
        (validate BridgeModuleContract m)
        (hash-put! ht (.get m namespace) m))
      DefaultBridgeModules)
    ht))

;; Register (or replace) a Scheme package bridge module dynamically at runtime.
(def (marlin-scheme-bridge-register! mod)
  (validate BridgeModuleContract mod)
  (hash-put! *bridge-registry* (.get mod namespace) mod)
  (.get mod namespace))

;; C-ABI entrypoint #1: returns `#("org" "markdown" "doc" "emacs" "dired" ...)`
;; so Rust auto-wires every registered Scheme module with zero hardcoding.
(def (marlin-scheme-bridge-list-namespaces _unused)
  (list->vector (hash-keys *bridge-registry*)))

;; C-ABI entrypoint #2: unified native vector query dispatch for ALL Scheme packages.
;; Input:  #(namespace verb arg payload)
;; Output: #(#(id kind title summary source-path start-line end-line #(#(k v) ...)) ...)
(def (marlin-scheme-bridge-dispatch request)
  (unless (and (vector? request) (= (vector-length request) 4))
    (error "marlin-scheme-bridge-dispatch: expected 4-element vector #(ns verb arg payload)"))
  (let* ((ns (vector-ref request 0))
         (verb (vector-ref request 1))
         (arg (vector-ref request 2))
         (payload (vector-ref request 3))
         (mod (hash-get *bridge-registry* ns)))
    (unless mod
      (error "marlin-scheme-bridge-dispatch: unknown Scheme bridge namespace" ns))
    (let ((records ((.get mod handle-query) verb arg payload)))
      (list->vector records))))

;; C-ABI entrypoint #3: unified native vector mutation command dispatch.
;; Input:  #(namespace action arg extra payload)
;; Output: #(ok? summary updated-content target-path)
(def (marlin-scheme-bridge-command request)
  (unless (and (vector? request) (= (vector-length request) 5))
    (error "marlin-scheme-bridge-command: expected 5-element vector #(ns action arg extra payload)"))
  (let* ((ns (vector-ref request 0))
         (action (vector-ref request 1))
         (arg (vector-ref request 2))
         (extra (vector-ref request 3))
         (payload (vector-ref request 4))
         (mod (hash-get *bridge-registry* ns)))
    (unless mod
      (error "marlin-scheme-bridge-command: unknown Scheme bridge namespace" ns))
    (let ((handler (.get mod handle-command)))
      (if (procedure? handler)
        (handler action arg extra payload)
        (make-bridge-command-vec #f (string-append "Read-only Scheme bridge namespace: " ns) "" arg)))))

;; Single-shot C-ABI bootstrap entrypoint for `marlin-app-server`:
;; Collapses 5 separate `resolve_package_export` calls into ONE (~5x faster boot)
;; by returning all static UI projections + discovered namespaces + live dispatch
;; and command closures in a single native vector.
(def (marlin-scheme-bridge-bootstrap _unused)
  (vector
    (marlin-ui-magit-project-grpc-surface #f)
    (marlin-modes-project-grpc-registry #f)
    (marlin-emacs-project-consult-sources #f)
    (marlin-scheme-bridge-list-namespaces #f)
    marlin-scheme-bridge-dispatch
    marlin-scheme-bridge-command))
