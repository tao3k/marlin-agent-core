;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Modular Emacs State Bridge (`emacs` namespace) for `scheme/ui-bridge`,
;;; exposing `scheme/ui-emacs` functional state machines (Kill Ring, Mark Ring,
;;; Better-Jumper, Hooks, Bookmarks, Consult virtual sources) through the ONE
;;; unified SchemeBridge with zero per-package Rust bridge code.
(import (only-in :clan/poo/object .get .o)
        (only-in "./funcs.ss"
                 marlin-emacs-make-session
                 marlin-emacs-kill-push
                 marlin-emacs-yank-current
                 marlin-emacs-yank-pop
                 marlin-emacs-jump-push
                 marlin-emacs-jump-back
                 marlin-emacs-jump-forward
                 marlin-emacs-push-mark
                 marlin-emacs-pop-global-mark
                 marlin-emacs-add-hook
                 marlin-emacs-run-hooks
                 marlin-emacs-project-consult-sources)
        "../../ui-elements/bridge-record.ss"
        "../../ui-elements/mygo-view.ss")
(export EmacsBridgeModule
        emacs-apply-command)

(def *emacs-session* (marlin-emacs-make-session))

(def (parse-int-or s default)
  (let ((n (string->number (str-trim s))))
    (if (exact-integer? n) n default)))

(def (emacs-state-records session)
  (let* ((kr (.get session kill-ring))
         (mr (.get session global-mark-ring))
         (jl (.get session jump-list))
         (hooks (.get session hooks))
         (bms (.get session bookmarks))
         (yank (or (marlin-emacs-yank-current session) "")))
    (list
      (make-bridge-record-vec
        "emacs:state:summary"
        "emacs.state"
        "Emacs Runtime State"
        yank
        ""
        0
        0
        (list (cons "kill_ring_count" (number->string (length (.get kr entries))))
              (cons "mark_ring_count" (number->string (length mr)))
              (cons "jump_list_count" (number->string (length (.get jl entries))))
              (cons "hooks_count" (number->string (length hooks)))
              (cons "bookmarks_count" (number->string (length bms)))
              (cons "yank_current" yank))))))

(def (emacs-kill-ring-records session)
  (let* ((kr (.get session kill-ring))
         (entries (.get kr entries))
         (yank-idx (.get kr yank-index)))
    (let loop ((rem entries) (i 0) (acc '()))
      (if (null? rem)
        (reverse acc)
        (loop (cdr rem) (+ i 1)
              (cons (make-bridge-record-vec
                      (string-append "emacs:kill:" (number->string i))
                      "emacs.kill_entry"
                      (car rem)
                      (if (= i yank-idx) "current" "")
                      ""
                      0
                      0
                      (list (cons "index" (number->string i))
                            (cons "current" (if (= i yank-idx) "true" "false"))))
                    acc))))))

(def (emacs-mark-ring-records session)
  (let ((entries (.get session global-mark-ring)))
    (let loop ((rem entries) (i 0) (acc '()))
      (if (null? rem)
        (reverse acc)
        (let ((m (car rem)))
          (loop (cdr rem) (+ i 1)
                (cons (make-bridge-record-vec
                        (string-append "emacs:mark:" (number->string i))
                        "emacs.mark"
                        (.get m buffer-id)
                        (.get m path)
                        (.get m path)
                        (.get m line)
                        (.get m line)
                        (list (cons "buffer" (.get m buffer-id))))
                      acc)))))))

(def (emacs-jump-list-records session)
  (let ((entries (.get (.get session jump-list) entries)))
    (let loop ((rem entries) (i 0) (acc '()))
      (if (null? rem)
        (reverse acc)
        (let ((j (car rem)))
          (loop (cdr rem) (+ i 1)
                (cons (make-bridge-record-vec
                        (string-append "emacs:jump:" (number->string i))
                        "emacs.jump"
                        (.get j buffer-id)
                        (.get j label)
                        (.get j path)
                        (.get j line)
                        (.get j line)
                        (list (cons "buffer" (.get j buffer-id))))
                      acc)))))))

(def (emacs-consult-source-records)
  (let ((raw (marlin-emacs-project-consult-sources #f)))
    (let loop ((i 0) (acc '()))
      (if (>= i (vector-length raw))
        (reverse acc)
        (let ((row (vector-ref raw i)))
          (loop (+ i 1)
                (cons (make-bridge-record-vec
                        (string-append "emacs:consult:" (vector-ref row 0))
                        "ui.consult_source"
                        (vector-ref row 1)
                        (vector-ref row 3)
                        ""
                        0
                        0
                        (list (cons "id" (vector-ref row 0))
                              (cons "label" (vector-ref row 1))
                              (cons "narrow_key" (vector-ref row 2))
                              (cons "engine" (vector-ref row 3))
                              (cons "priority" (number->string (vector-ref row 4)))
                              (cons "async" (if (vector-ref row 5) "true" "false"))))
                      acc)))))))

(def (emacs-project-picker session)
  (let* ((jumps (emacs-jump-list-records session))
         (marks (emacs-mark-ring-records session))
         (jump-items
           (let loop ((rem jumps) (i 0) (acc '()))
             (if (null? rem)
               (reverse acc)
               (let* ((r (car rem))
                      (p (vector-ref r 4))
                      (ln (vector-ref r 5))
                      (ln-s (number->string (if (> ln 0) ln 1)))
                      (lbl (vector-ref r 3)))
                 (loop (cdr rem) (+ i 1)
                       (cons (mygo-picker-item
                               (string-append "emacs:pick:jump:" (number->string i))
                               (string-append p ":" ln-s)
                               (if (string=? lbl "") "Jump entry" lbl)
                               "JUMP"
                               (string-append "open:" p ":" ln-s)
                               p
                               (if (> ln 0) ln 1))
                             acc))))))
         (mark-items
           (let loop ((rem marks) (i 0) (acc '()))
             (if (null? rem)
               (reverse acc)
               (let* ((r (car rem))
                      (p (vector-ref r 4))
                      (ln (vector-ref r 5))
                      (ln-s (number->string (if (> ln 0) ln 1))))
                 (loop (cdr rem) (+ i 1)
                       (cons (mygo-picker-item
                               (string-append "emacs:pick:mark:" (number->string i))
                               (string-append p ":" ln-s)
                               "Global mark"
                               "MARK"
                               (string-append "open:" p ":" ln-s)
                               p
                               (if (> ln 0) ln 1))
                             acc)))))))
    (append jump-items mark-items)))

(def (emacs-project-view session)
  (let* ((kills (emacs-kill-ring-records session))
         (marks (emacs-mark-ring-records session))
         (jumps (emacs-jump-list-records session))
         (header (mygo-header
                   (list (mygo-badge "EMACS STATE" "accent")
                         (mygo-text (string-append "Kill: " (number->string (length kills))
                                                   " · Marks: " (number->string (length marks))
                                                   " · Jumps: " (number->string (length jumps)))
                                    "muted" #f #t 12 "" #f "")
                         (mygo-spacer)
                         (mygo-button "Yank Pop" "bridge:emacs.yank-pop" "accent" #f)
                         (mygo-button "Jump Back" "bridge:emacs.jump-back" "info" #f)
                         (mygo-button "Jump Fwd" "bridge:emacs.jump-forward" "info" #f)
                         (mygo-button "Tasks" "picker:Live TaskActors|org:tasks" "warning" #f)
                         (mygo-button "Org Agenda" "view:org:view@*" "success" #f)
                         (mygo-button "Dired" "view:dired:view@." "info" #f)
                         (mygo-button "Refresh" "view:emacs:view@*" "muted" #f))))
         (kill-cards
           (if (null? kills)
             (list (mygo-text "Kill ring empty" "muted" #f #t 12))
             (map (lambda (r)
                    (let ((is-cur? (string=? (vector-ref r 3) "current")))
                      (mygo-card
                        (list (mygo-row
                                (if is-cur?
                                  (list (mygo-badge "CURRENT" "success")
                                        (mygo-text (vector-ref r 2) "normal" #t #t 12 "" #t ""))
                                  (list (mygo-text (vector-ref r 2) "normal" #f #t 12 "" #t "")))
                                8 0 #t)))))
                  kills)))
         (mark-cards
           (if (null? marks)
             (list (mygo-text "Global mark ring empty" "muted" #f #t 12))
             (map (lambda (r)
                    (let* ((p (vector-ref r 4))
                           (ln (vector-ref r 5))
                           (ln-s (number->string (if (> ln 0) ln 1))))
                      (mygo-card
                        (list (mygo-text (string-append p ":" ln-s) "info" #f #t 12
                                         "" #t (string-append "open:" p ":" ln-s))))))
                  marks)))
         (jump-cards
           (if (null? jumps)
             (list (mygo-text "Jump list empty" "muted" #f #t 12))
             (map (lambda (r)
                    (let* ((p (vector-ref r 4))
                           (ln (vector-ref r 5))
                           (ln-s (number->string (if (> ln 0) ln 1)))
                           (lbl (vector-ref r 3)))
                      (mygo-card
                        (list (mygo-text (string-append p ":" ln-s) "accent" #t #t 12
                                         lbl #t (string-append "open:" p ":" ln-s))))))
                  jumps))))
    (mygo-flatten-view
      (mygo-col
        (list header
              (mygo-scroll
                (list (mygo-panel (string-append "Kill Ring (" (number->string (length kills)) ")") "accent" kill-cards)
                      (mygo-panel (string-append "Global Mark Ring (" (number->string (length marks)) ")") "info" mark-cards)
                      (mygo-panel (string-append "Jump List (" (number->string (length jumps)) ")") "success" jump-cards))
                14))
        0 0 #t))))

(def (emacs-handle-query verb _arg _payload)
  (let ((session *emacs-session*))
    (cond
      ((string=? verb "kill-ring") (emacs-kill-ring-records session))
      ((string=? verb "marks") (emacs-mark-ring-records session))
      ((string=? verb "jumps") (emacs-jump-list-records session))
      ((string=? verb "consult-sources") (emacs-consult-source-records))
      ((string=? verb "picker") (emacs-project-picker session))
      ((string=? verb "view") (emacs-project-view session))
      ((or (string=? verb "state") (string=? verb ""))
       (emacs-state-records session))
      (else (error "unknown emacs bridge query verb" verb)))))

;;; Pure functional state transition for Emacs bridge commands returning
;;; `(values next-session command-vec)` without mutating module state.
(def (emacs-apply-command session action arg extra)
  (cond
    ((string=? action "kill-push")
     (let ((text (if (string=? extra "") arg extra)))
       (values (marlin-emacs-kill-push session text)
               (make-bridge-command-vec #t
                 (string-append "Saved to kill-ring (" (number->string (string-length text)) " chars)")
                 "" ""))))
    ((string=? action "yank-pop")
     (let-values (((next text) (marlin-emacs-yank-pop session 1)))
       (values next (make-bridge-command-vec #t (or text "") "" ""))))
    ((string=? action "mark-push")
     (let ((line (parse-int-or extra 1)))
       (values (marlin-emacs-push-mark session arg arg line)
               (make-bridge-command-vec #t
                 (string-append "Mark pushed: " arg ":" (number->string line))
                 "" ""))))
    ((string=? action "mark-pop")
     (let-values (((next entry) (marlin-emacs-pop-global-mark session)))
       (values next
               (if entry
                 (make-bridge-command-vec #t
                   (string-append (.get entry path) ":" (number->string (.get entry line)))
                   "" (.get entry path))
                 (make-bridge-command-vec #t "Mark ring empty" "" "")))))
    ((string=? action "jump-push")
     (let ((line (parse-int-or extra 1)))
       (values (marlin-emacs-jump-push session arg arg line "jump")
               (make-bridge-command-vec #t
                 (string-append "Jump recorded: " arg ":" (number->string line))
                 "" ""))))
    ((string=? action "jump-back")
     (let-values (((next entry) (marlin-emacs-jump-back session)))
       (values next
               (if entry
                 (make-bridge-command-vec #t
                   (string-append (.get entry path) ":" (number->string (.get entry line)))
                   "" (.get entry path))
                 (make-bridge-command-vec #t "At oldest jump" "" "")))))
    ((string=? action "jump-forward")
     (let-values (((next entry) (marlin-emacs-jump-forward session)))
       (values next
               (if entry
                 (make-bridge-command-vec #t
                   (string-append (.get entry path) ":" (number->string (.get entry line)))
                   "" (.get entry path))
                 (make-bridge-command-vec #t "At newest jump" "" "")))))
    ((string=? action "hook-add")
     (values (marlin-emacs-add-hook session (string->symbol arg) (string->symbol extra) 0)
             (make-bridge-command-vec #t
               (string-append "Hook registered: " arg " -> " extra)
               "" "")))
    ((string=? action "hook-run")
     (let ((cmds (map symbol->string (marlin-emacs-run-hooks session (string->symbol arg)))))
       (values session (make-bridge-command-vec #t (str-join cmds ",") "" ""))))
    (else
     (values session
             (make-bridge-command-vec #f (string-append "Unknown emacs command: " action) "" "")))))

(def (emacs-handle-command action arg extra _payload)
  (let-values (((next result) (emacs-apply-command *emacs-session* action arg extra)))
    (set! *emacs-session* next)
    result))

(def EmacsBridgeModule
  (.o namespace: "emacs"
      owner-id: "marlin.scheme.emacs"
      description: "Authoritative Scheme Emacs runtime state (kill-ring, mark-ring, jumper, hooks)"
      handle-query: emacs-handle-query
      handle-command: emacs-handle-command))
