;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Declarative `*Org Agenda*` MyGo view, `org:picker`, and `OrgBridgeModule`
;;; dispatcher for `scheme/emacs/org-mode`.
(import (only-in :clan/poo/object .o)
        (only-in :std/list/list filter)
        "../../ui-elements/bridge-record.ss"
        "../../ui-elements/mygo-view.ss"
        "./parse.ss"
        "./edit.ss")
(export OrgBridgeModule
        org-project-blocks
        org-project-headings
        org-project-agenda
        org-project-backlinks
        org-parse-graph-with-todos)

(def (org-todo-tone word)
  (let ((w (str-downcase (str-trim word))))
    (cond
      ((string=? w "done") "success")
      ((or (string=? w "next") (string=? w "in_progress")) "info")
      ((or (string=? w "waiting") (string=? w "blocked") (string=? w "hold")) "warning")
      ((string=? w "cancelled") "muted")
      (else "accent"))))

(def (record-facet rec key)
  (let* ((fvec (vector-ref rec 7))
         (n (vector-length fvec)))
    (let loop ((i 0))
      (if (>= i n)
        ""
        (let ((kv (vector-ref fvec i)))
          (if (string=? (vector-ref kv 0) key)
            (vector-ref kv 1)
            (loop (+ i 1))))))))

(def (org-agenda-card rec)
  (let* ((title (vector-ref rec 2))
         (path (vector-ref rec 4))
         (line (vector-ref rec 5))
         (line-str (number->string (if (> line 0) line 1)))
         (todo (let ((t (record-facet rec "todo_word"))) (if (string=? t "") "TODO" t)))
         (prio (record-facet rec "priority"))
         (tags (record-facet rec "tags"))
         (sched (record-facet rec "scheduled"))
         (dead (record-facet rec "deadline"))
         (task-id (record-facet rec "task_id"))
         (task-status (record-facet rec "task_status"))
         (worktree (str-trim (record-facet rec "worktree")))
         (meta-parts
           (filter (lambda (x) (not (string=? x "")))
                   (list (string-append path ":" line-str)
                         (if (string=? sched "") "" (string-append "SCHEDULED " sched))
                         (if (string=? dead "") "" (string-append "DEADLINE " dead))
                         (if (string=? worktree "") "" (string-append "WT " worktree))
                         (if (string=? tags "") "" (string-append ":" tags ":")))))
         (subtitle (str-join meta-parts "  ·  "))
         (cycle-act (string-append "bridge:org.cycle-todo " path "\t" line-str))
         (sched-act (string-append "prompt:Schedule (YYYY-MM-DD):|org.schedule " path "\t" line-str " "))
         (dead-act (string-append "prompt:Deadline (YYYY-MM-DD):|org.deadline " path "\t" line-str " "))
         (tags-act (string-append "prompt:Set Tags (comma/colon):|org.set-tags " path "\t" line-str " "))
         (dispatch-act (string-append "bridge:org.dispatch-task " path "\t" line-str))
         (complete-act (string-append "bridge:org.complete-task " path "\t" line-str))
         (task-lbl (if (string=? task-status "")
                     (string-append "Task:" task-id)
                     (string-append "Task:" task-id "·" task-status)))
         (wt-widget
           (cond
             ((string=? worktree "") #f)
             ((or (string-prefix? "/" worktree) (string-prefix? ".." worktree))
              (mygo-badge (string-append "WT:" worktree) "info"))
             (else
              (mygo-button (string-append "WT:" worktree)
                           (string-append "view:dired:view@" worktree)
                           "info" #f))))
         (open-act (string-append "open:" path ":" line-str)))
    (mygo-card
      (list
        (mygo-row
          (filter (lambda (x) x)
                  (list
                    (mygo-button todo cycle-act (org-todo-tone todo) #t)
                    (if (string=? prio "") #f (mygo-badge (string-append "[#" prio "]") "warning"))
                    (if (string=? task-id "")
                      (mygo-button "Dispatch" dispatch-act "accent" #f)
                      (mygo-button task-lbl "picker:Live TaskActors|org:tasks" "success" #f))
                    wt-widget
                    (if (or (string=? task-id "") (string=? (str-downcase todo) "done"))
                      #f
                      (mygo-button "Done" complete-act "success" #f))
                    (mygo-text title "normal" #t #f 13 subtitle #t open-act)
                    (mygo-button "Sched" sched-act "info" #f)
                    (mygo-button "Dead" dead-act "warning" #f)
                    (mygo-button "Tags" tags-act "muted" #f)))
          8 0 #t)))))

(def (org-project-agenda-view arg payload)
  (let* ((raw-flt (str-downcase (str-trim arg)))
         (flt (cond
                ((or (string=? raw-flt "") (string=? raw-flt "*") (string=? raw-flt "all")) "")
                ((string-prefix? "filter=" raw-flt) (substring raw-flt 7 (string-length raw-flt)))
                (else raw-flt)))
         (all-items (org-project-agenda "*" payload))
         (filtered
           (cond
             ((string=? flt "") all-items)
             ((string=? flt "tasks")
              (filter (lambda (r) (not (string=? (record-facet r "task_id") "")))
                      all-items))
             (else
              (filter (lambda (r) (string=? (str-downcase (record-facet r "todo_word")) flt))
                      all-items))))
         (planned
           (filter (lambda (r)
                     (or (not (string=? (record-facet r "scheduled") ""))
                         (not (string=? (record-facet r "deadline") ""))))
                   filtered))
         (unplanned
           (filter (lambda (r)
                     (and (string=? (record-facet r "scheduled") "")
                          (string=? (record-facet r "deadline") "")))
                   filtered))
         (filter-buttons
           (map (lambda (opt)
                  (let* ((k (car opt))
                         (lbl (cdr opt))
                         (act (if (string=? k "") "view:org:view@*" (string-append "view:org:view@" k))))
                    (mygo-button lbl act "accent" (string=? flt k))))
                '(("" . "ALL") ("todo" . "TODO") ("in_progress" . "IN_PROGRESS") ("tasks" . "TASKS") ("next" . "NEXT") ("waiting" . "WAITING") ("done" . "DONE"))))
         (header
           (mygo-header
             (append
               (list (mygo-badge "ORG AGENDA" "success"))
               filter-buttons
               (list (mygo-spacer)
                     (mygo-button "Tasks" "picker:Live TaskActors|org:tasks" "warning" #f)
                     (mygo-button "Dired" "view:dired:view@." "info" #f)
                     (mygo-button "+ Capture (SPC X)" "prompt:Org Capture (inbox.org):|org.capture inbox.org\t" "success" #f)
                     (mygo-button "Refresh" (if (string=? flt "") "view:org:view@*" (string-append "view:org:view@" flt)) "info" #f)))))
         (sections
           (if (null? filtered)
             (list (mygo-panel "Org Agenda" "normal"
                     (list (mygo-text "No matching Org Agenda items" "normal" #t #f 14
                                      "Press + Capture (SPC X) to add a TODO item, or switch filter."))))
             (filter (lambda (x) x)
                     (list
                       (if (null? planned)
                         #f
                         (mygo-panel (string-append "Scheduled & Deadlines (" (number->string (length planned)) ")")
                                     "warning"
                                     (map org-agenda-card planned)))
                       (if (null? unplanned)
                         #f
                         (mygo-panel (string-append "Tasks (" (number->string (length unplanned)) ")")
                                     "info"
                                     (map org-agenda-card unplanned))))))))
    (mygo-flatten-view
      (mygo-col (list header (mygo-scroll sections 14)) 0 0 #t))))

(def (org-project-headings-picker path payload)
  (let ((hs (org-project-headings path payload)))
    (let loop ((rem hs) (i 0) (acc '()))
      (if (null? rem)
        (reverse acc)
        (let* ((r (car rem))
               (title (vector-ref r 2))
               (p (vector-ref r 4))
               (ln (vector-ref r 5))
               (lvl (or (string->number (record-facet r "level")) 1))
               (todo (record-facet r "todo_word"))
               (stars (make-string (max 1 lvl) #\*))
               (name (if (string=? todo "")
                       (string-append stars " " title)
                       (string-append stars " " todo " " title)))
               (desc (string-append p ":" (number->string ln)))
               (act (string-append "open:" p ":" (number->string ln))))
          (loop (cdr rem) (+ i 1)
                (cons (mygo-picker-item
                        (string-append "org:pick:" (number->string i))
                        name desc (string-append "L" (number->string ln)) act p ln)
                      acc)))))))


(def (org-handle-query verb arg payload)
  (cond
    ((string=? verb "headings") (org-project-headings arg payload))
    ((string=? verb "picker") (org-project-headings-picker arg payload))
    ((string=? verb "agenda") (org-project-agenda arg payload))
    ((string=? verb "backlinks") (org-project-backlinks arg payload))
    ((string=? verb "view") (org-project-agenda-view arg payload))
    ((or (string=? verb "blocks")
         (string=? verb "parse")
         (string=? verb "render")
         (string=? verb "outline")
         (string=? verb ""))
     (org-project-blocks arg payload))
    (else (error "unknown org bridge query verb" verb))))

(def (org-handle-command action arg extra payload)
  (cond
    ((string=? action "toggle-checkbox") (org-cmd-toggle-checkbox arg extra payload))
    ((string=? action "cycle-todo") (org-cmd-cycle-todo arg extra payload))
    ((string=? action "capture") (org-cmd-capture arg extra payload))
    ((string=? action "schedule") (org-cmd-set-planning "SCHEDULED" arg extra payload))
    ((string=? action "deadline") (org-cmd-set-planning "DEADLINE" arg extra payload))
    ((string=? action "set-tags") (org-cmd-set-tags arg extra payload))
    ((string=? action "save-source") (org-cmd-save-source arg extra payload))
    ((string=? action "write-results") (org-cmd-write-results arg extra payload))
    ((string=? action "dispatch-task") (org-cmd-dispatch-task arg extra payload))
    ((string=? action "complete-task") (org-cmd-complete-task arg extra payload))
    (else (make-bridge-command-vec #f (string-append "Unknown org command: " action) "" arg))))

(def OrgBridgeModule
  (.o namespace: "org"
      owner-id: "marlin.scheme.org"
      description: "Authoritative Gerbil Scheme Org Mode parser, projector & org-edit structural editor (orgize)"
      handle-query: org-handle-query
      handle-command: org-handle-command))
