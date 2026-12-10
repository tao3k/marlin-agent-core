;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Parser-verified `orgize` `org-edit` structural mutations for `scheme/emacs/org-mode`
;;; (`cycle-todo`, `toggle-checkbox`, `schedule`, `deadline`, `set-tags`, `capture`,
;;;  `save-source`, `write-results`).
(import (only-in :clan/poo/object .ref)
        (only-in :std/list/list filter find)
        (only-in :tao3k/agentic-ai-lab/modules/query/semantic/orgize-source-interface
                 org-source-slice
                 org-graph-records-ordered
                 org-graph-headlines
                 org-headline-level
                 org-headline-tags
                 org-headline-checkbox-items
                 org-checkbox-state
                 make-org-section-spec
                 org-edit-set-todo
                 org-edit-add-tag
                 org-edit-remove-tag
                 org-edit-set-planning
                 org-edit-set-checkbox
                 org-edit-upsert-babel-results
                 org-edit-append-section
                 org-apply-edit
                 org-apply-edits)
        (only-in :orgize/languages/org/modules/org-edit/ops
                 org-edit-upsert-properties)
        "../../ui-elements/bridge-record.ss"
        "./parse.ss")
(export org-cmd-cycle-todo
        org-cmd-toggle-checkbox
        org-cmd-set-planning
        org-cmd-set-tags
        org-cmd-capture
        org-cmd-save-source
        org-cmd-write-results
        org-cmd-dispatch-task
        org-cmd-complete-task)

(def (parse-line-number s)
  (let ((n (string->number (str-trim s))))
    (if (and (exact-integer? n) (> n 0)) n 1)))

(def (split-line-and-arg extra)
  (let* ((s (str-trim extra))
         (len (string-length s)))
    (let loop ((i 0))
      (cond
        ((>= i len) (values (parse-line-number s) ""))
        ((or (char=? (string-ref s i) #\tab) (char=? (string-ref s i) #\space))
         (values (parse-line-number (substring s 0 i))
                 (str-trim (substring s (+ i 1) len))))
        (else (loop (+ i 1)))))))

;; Build an `org-find-headline` predicate matching the headline starting at 1-based `target-line`.
(def (headline-at-line-pred bytes target-line)
  (lambda (_ctx h)
    (= (byte-offset->line bytes (.ref h 'start)) target-line)))

;; Build an `org-find-headline` predicate matching the innermost headline enclosing `target-line`.
(def (enclosing-headline-pred bytes target-line)
  (lambda (_ctx h)
    (let ((sline (byte-offset->line bytes (.ref h 'start)))
          (eline (byte-offset->line bytes (max (.ref h 'start) (- (.ref h 'end) 1)))))
      (and (<= sline target-line) (<= target-line eline)))))

(def (next-todo-state cur)
  (cond
    ((or (not cur) (string=? cur "")) "TODO")
    ((string=? cur "TODO") "NEXT")
    ((string=? cur "NEXT") "WAITING")
    ((string=? cur "WAITING") "DONE")
    (else #f)))

;; `org.cycle-todo`: uses `orgize`'s `org-edit-set-todo` span algebra (parser re-verified!).
(def (org-cmd-cycle-todo path extra payload)
  (let* ((target-line (parse-line-number extra))
         (bytes (string->utf8 payload))
         (g (org-parse-graph-with-todos payload))
         (field-of (.ref g 'field-of))
         (h (find (lambda (r) (= (byte-offset->line bytes (.ref r 'start)) target-line))
                  (org-graph-headlines g))))
    (if (not h)
      (make-bridge-command-vec #f (string-append "No Org headline at line " (number->string target-line)) "" path)
      (let* ((cur (safe-field field-of h "todo-keyword"))
             (next-kw (next-todo-state cur))
             (updated (org-apply-edit payload
                                      (org-edit-set-todo (headline-at-line-pred bytes target-line) next-kw))))
        (make-bridge-command-vec
          #t
          (string-append "Cycled TODO -> " (or next-kw "(none)") " at " path ":" (number->string target-line))
          updated
          path)))))

;; `org.toggle-checkbox`: uses `orgize`'s `org-edit-set-checkbox` (automatically syncs `[1/2]` cookies!).
(def (org-cmd-toggle-checkbox path extra payload)
  (let* ((target-line (parse-line-number extra))
         (bytes (string->utf8 payload))
         (g (org-parse-graph-with-todos payload))
         (field-of (.ref g 'field-of))
         (headlines (org-graph-headlines g))
         ;; Find the innermost headline whose span covers `target-line`.
         (enclosing
           (let loop ((rem (reverse headlines)))
             (cond
               ((null? rem) #f)
               ((let* ((h (car rem))
                       (sl (byte-offset->line bytes (.ref h 'start)))
                       (el (byte-offset->line bytes (max (.ref h 'start) (- (.ref h 'end) 1)))))
                  (and (<= sl target-line) (<= target-line el)))
                (car rem))
               (else (loop (cdr rem)))))))
    (if (not enclosing)
      (make-bridge-command-vec #f (string-append "No Org section at line " (number->string target-line)) "" path)
      (let* ((h-start (.ref enclosing 'start))
             (h-end (.ref enclosing 'end))
             (items (filter (lambda (r)
                              (and (equal? (.ref r 'kind) "item")
                                   (<= h-start (.ref r 'start))
                                   (<= (.ref r 'end) h-end)
                                   (not (eq? (org-checkbox-state (safe-field field-of r "checkbox")) 'none))))
                            (org-graph-records-ordered g)))
             (match-idx
               (let loop ((rem items) (i 0))
                 (cond
                   ((null? rem) #f)
                   ((= (byte-offset->line bytes (.ref (car rem) 'start)) target-line) i)
                   (else (loop (cdr rem) (+ i 1)))))))
        (if (not match-idx)
          (make-bridge-command-vec #f (string-append "No Org checkbox at line " (number->string target-line)) "" path)
          (let* ((item-rec (list-ref items match-idx))
                 (was-checked? (eq? (org-checkbox-state (safe-field field-of item-rec "checkbox")) 'checked))
                 (h-line (byte-offset->line bytes h-start))
                 (updated (org-apply-edit payload
                                          (org-edit-set-checkbox (headline-at-line-pred bytes h-line)
                                                                 match-idx
                                                                 (not was-checked?)))))
            (make-bridge-command-vec
              #t
              (string-append "Toggled checkbox at " path ":" (number->string target-line))
              updated
              path)))))))

;; `org.schedule` / `org.deadline`: uses `orgize`'s `org-edit-set-planning` span algebra!
(def (org-cmd-set-planning keyword path extra payload)
  (let-values (((target-line raw-date) (split-line-and-arg extra)))
    (let* ((ts (str-trim raw-date))
           (bytes (string->utf8 payload)))
      (if (string=? ts "")
        (make-bridge-command-vec #f (string-append "Missing timestamp for " keyword) "" path)
        (let ((updated (org-apply-edit payload
                                       (org-edit-set-planning (headline-at-line-pred bytes target-line)
                                                              keyword ts))))
          (make-bridge-command-vec
            #t
            (string-append "Set " keyword " " ts " at " path ":" (number->string target-line))
            updated
            path))))))

;; `org.set-tags`: uses `orgize`'s `org-edit-remove-tag` + `org-edit-add-tag` span algebra!
(def (org-cmd-set-tags path extra payload)
  (let-values (((target-line raw-tags) (split-line-and-arg extra)))
    (let* ((bytes (string->utf8 payload))
           (g (org-parse-graph-with-todos payload))
           (field-of (.ref g 'field-of))
           (h (find (lambda (r) (= (byte-offset->line bytes (.ref r 'start)) target-line))
                    (org-graph-headlines g))))
      (if (not h)
        (make-bridge-command-vec #f (string-append "No Org headline at line " (number->string target-line)) "" path)
        (let* ((old-tags (as-string-list (safe-field field-of h "tags")))
               (new-tags
                 (filter (lambda (x) (not (string=? x "")))
                         (map str-trim
                              (let ((s raw-tags) (len (string-length raw-tags)))
                                (let loop ((i 0) (st 0) (acc '()))
                                  (cond
                                    ((>= i len) (reverse (cons (substring s st len) acc)))
                                    ((or (char=? (string-ref s i) #\,) (char=? (string-ref s i) #\:))
                                     (loop (+ i 1) (+ i 1) (cons (substring s st i) acc)))
                                    (else (loop (+ i 1) st acc))))))))
               (pred (headline-at-line-pred bytes target-line))
               (ops (append (map (lambda (t) (org-edit-remove-tag pred t)) old-tags)
                            (map (lambda (t) (org-edit-add-tag pred t)) new-tags)))
               (updated (org-apply-edits payload ops)))
          (make-bridge-command-vec
            #t
            (string-append "Updated tags on " path ":" (number->string target-line))
            updated
            path))))))

;; `org.capture`: uses `orgize`'s `org-edit-append-section` + `make-org-section-spec`!
(def (org-cmd-capture path extra payload)
  (let* ((title (let ((t (str-trim extra))) (if (string=? t "") "Captured Note" t)))
         (spec (make-org-section-spec 1 title todo: "TODO"))
         (updated (org-apply-edit payload (org-edit-append-section spec))))
    (make-bridge-command-vec
      #t
      (string-append "Captured TODO into " path ": " title)
      updated
      path)))

;; `org.save-source`: parser-verifies edited Org source through `orgize` before write-back!
(def (org-cmd-save-source path extra _payload)
  (org-parse-graph-with-todos extra)
  (make-bridge-command-vec
    #t
    (string-append "Saved " path " (" (number->string (string-length extra)) " bytes)")
    extra
    path))

;; `org.write-results`: uses `orgize`'s `org-edit-upsert-babel-results` on named `#+NAME:` blocks!
(def (org-cmd-write-results path extra payload)
  (let* ((lines (str-split-lines extra))
         (block-name (if (pair? lines) (str-trim (car lines)) ""))
         (body (if (and (pair? lines) (pair? (cdr lines)))
                 (str-join (cdr lines) "\n")
                 "")))
    (if (string=? block-name "")
      (make-bridge-command-vec #f "org.write-results requires #+NAME: block-name on first line" "" path)
      (let ((updated (org-apply-edit payload (org-edit-upsert-babel-results block-name body))))
        (make-bridge-command-vec
          #t
          (string-append "Updated #+RESULTS: " block-name " in " path)
          updated
          path)))))

;; Dispatch an Org TODO headline to a Marlin TaskActor via `orgize` `org-apply-edits`:
;; accepts `<line>` or `<line>\t<task_id>` or `<line>\t<task_id>\t<worktree>`,
;; sets headline keyword to IN_PROGRESS and upserts `:TASK_ID:`, `:WORKTREE:`, `:TASK_STATUS:`.
(def (org-cmd-dispatch-task path extra payload)
  (let-values (((target-line raw-rest) (split-line-and-arg extra)))
    (let* ((bytes (string->utf8 payload))
           (pred (headline-at-line-pred bytes target-line))
           (parts (if (string=? raw-rest "") '() (string-split raw-rest #\tab)))
           (raw-id (if (pair? parts) (str-trim (car parts)) ""))
           (raw-wt (if (and (pair? parts) (pair? (cdr parts))) (str-trim (cadr parts)) ""))
           (tid (if (string=? raw-id "")
                  (string-append "task-L" (number->string target-line))
                  raw-id))
           (wt (if (string=? raw-wt "") (string-append "wt/" tid) raw-wt))
           (ops (list
                  (org-edit-set-todo pred "IN_PROGRESS")
                  (org-edit-upsert-properties pred
                    (list (cons "TASK_ID" tid)
                          (cons "WORKTREE" wt)
                          (cons "TASK_STATUS" "running")))))
           (updated (org-apply-edits payload ops)))
      (make-bridge-command-vec #t
        (string-append "Dispatched TaskActor " tid " (" wt ") at line " (number->string target-line))
        updated
        path))))

;; Mark a TaskActor-linked Org headline DONE and persist `:TASK_STATUS:` via `orgize`.
(def (org-cmd-complete-task path extra payload)
  (let-values (((target-line raw-status) (split-line-and-arg extra)))
    (let* ((bytes (string->utf8 payload))
           (pred (headline-at-line-pred bytes target-line))
           (st (if (string=? raw-status "") "done" raw-status))
           (ops (list
                  (org-edit-set-todo pred "DONE")
                  (org-edit-upsert-properties pred (list (cons "TASK_STATUS" st)))))
           (updated (org-apply-edits payload ops)))
      (make-bridge-command-vec #t
        (string-append "Completed Org TaskActor (" st ") at line " (number->string target-line))
        updated
        path))))

