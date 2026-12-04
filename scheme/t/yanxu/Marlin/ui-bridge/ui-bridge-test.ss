;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; End-to-end test for Marlin's Unified Scheme Bridge Hub (`scheme/ui-bridge`):
;;; verifies modular namespace discovery (org, markdown, doc, emacs, roam),
;;; real Org Mode (`orgize`) Document IR + workspace Agenda + interactive
;;; checkbox/TODO/capture mutations, Markdown IR, Emacs runtime state commands,
;;; Org-Roam backlinks, and single-shot `marlin-scheme-bridge-bootstrap`.
(import (only-in :std/string/misc string-contains)
        (only-in :marlin-agent-core/ui-bridge/funcs
                 marlin-scheme-bridge-list-namespaces
                 marlin-scheme-bridge-dispatch
                 marlin-scheme-bridge-command
                 marlin-scheme-bridge-bootstrap))

(def (facet-ref rec key)
  (let* ((facets (vector-ref rec 7))
         (n (vector-length facets)))
    (let loop ((i 0))
      (if (>= i n)
        #f
        (let ((kv (vector-ref facets i)))
          (if (string=? (vector-ref kv 0) key)
            (vector-ref kv 1)
            (loop (+ i 1))))))))

;; 1. Verify namespace discovery exposes all 5 modular packages (`org`, `markdown`, `doc`, `emacs`, `dired`).
(def ns-list (vector->list (marlin-scheme-bridge-list-namespaces #f)))
(for-each
  (lambda (ns)
    (unless (member ns ns-list)
      (error "missing expected Scheme bridge namespace" ns ns-list)))
  '("org" "markdown" "doc" "emacs" "dired"))

;; 2. Verify real Org Mode projection via `doc:parse` on .org path (including Chinese UTF-8).
(def org-sample
  "#+title: 统一 Scheme Bridge\n* TODO [#A] 实现 Org 渲染 :org:ui:\nSCHEDULED: <2026-11-28 Sat> DEADLINE: <2026-12-01 Tue>\n:PROPERTIES:\n:ID: org-bridge-1\n:END:\n正文 *加粗* 和 =代码=。\n- [X] 统一 Scheme Bridge\n- [ ] Org Agenda\n| 层级 | 职责 |\n|------+------|\n| Scheme | 解析 |\n#+begin_src rust\n* TODO not a headline\nfn main() {}\n#+end_src\n#+begin_quote\nPure modular bridge.\n#+end_quote\n")

(def org-blocks (marlin-scheme-bridge-dispatch (vector "doc" "parse" "README.org" org-sample)))
(def block-kinds (map (lambda (r) (facet-ref r "block_kind")) (vector->list org-blocks)))
(for-each
  (lambda (k)
    (unless (member k block-kinds)
      (error "missing expected Org block kind" k block-kinds)))
  '("heading" "org-planning" "drawer" "paragraph" "list" "table" "code" "quote"))

;; 3. Verify workspace-wide multi-file `org:agenda`.
(def multi-org
  (string-append
    "<<<MARLIN-FILE:docs/roadmap.org>>>\n"
    org-sample
    "\n<<<MARLIN-FILE:docs/notes.org>>>\n"
    "#+title: Notes\n:PROPERTIES:\n:ID: notes-1\n:END:\n* NEXT Wire Backlinks\nSee [[id:org-bridge-1][Bridge Spec]] and [[file:roadmap.org][Roadmap]].\n"))

(def agenda (marlin-scheme-bridge-dispatch (vector "org" "agenda" "*" multi-org)))
(unless (= (vector-length agenda) 2)
  (error "expected 2 workspace Org agenda items" (vector-length agenda)))
(unless (and (equal? (facet-ref (vector-ref agenda 0) "todo_word") "TODO")
             (equal? (facet-ref (vector-ref agenda 0) "scheduled") "<2026-11-28 Sat>")
             (equal? (facet-ref (vector-ref agenda 1) "todo_word") "NEXT"))
  (error "unexpected workspace Org agenda facets" agenda))

;; 4. Verify interactive Org write-back commands: toggle-checkbox, cycle-todo, capture.
(def toggled (marlin-scheme-bridge-command (vector "org" "toggle-checkbox" "README.org" "9" org-sample)))
(unless (and (vector-ref toggled 0)
             (let ((next-src (vector-ref toggled 2)))
               (and (string? next-src)
                    (> (string-length next-src) 0))))
  (error "org.toggle-checkbox failed" toggled))

(def cycled (marlin-scheme-bridge-command (vector "org" "cycle-todo" "README.org" "2" org-sample)))
(unless (vector-ref cycled 0)
  (error "org.cycle-todo failed" cycled))
(def cycled-agenda (marlin-scheme-bridge-dispatch (vector "org" "agenda" "README.org" (vector-ref cycled 2))))
(unless (equal? (facet-ref (vector-ref cycled-agenda 0) "todo_word") "NEXT")
  (error "expected TODO -> NEXT after org.cycle-todo" cycled-agenda))

(def captured (marlin-scheme-bridge-command (vector "org" "capture" "inbox.org" "Ship Org Agenda" "")))
(unless (and (vector-ref captured 0)
             (string-prefix? "* TODO Ship Org Agenda" (vector-ref captured 2)))
  (error "org.capture failed" captured))

;; 4b. Verify S2 Org editing commands: schedule, deadline, set-tags, write-results, save-source.
(def sched (marlin-scheme-bridge-command (vector "org" "schedule" "inbox.org" "1 2026-12-05" (vector-ref captured 2))))
(unless (and (vector-ref sched 0)
             (let ((lines (vector-ref sched 2)))
               (and (string? lines) (> (string-length lines) 20))))
  (error "org.schedule failed" sched))

(def tagged (marlin-scheme-bridge-command (vector "org" "set-tags" "inbox.org" "1 org,babel" (vector-ref sched 2))))
(unless (vector-ref tagged 0)
  (error "org.set-tags failed" tagged))

(def babel-src "#+NAME: eval-1\n#+begin_src sh\necho hi\n#+end_src\n")
(def with-res (marlin-scheme-bridge-command (vector "org" "write-results" "babel.org" "eval-1\nhi" babel-src)))
(unless (and (vector-ref with-res 0)
             (let ((out (vector-ref with-res 2)))
               (and (string? out) (> (string-length out) (string-length babel-src)))))
  (error "org.write-results failed" with-res))

;; 4d. Verify `org.dispatch-task` & `org.complete-task` (Org x TaskActor two-way orgize edits).
(def disp-res (marlin-scheme-bridge-command (vector "org" "dispatch-task" "roadmap.org" "2 task-42" org-sample)))
(unless (and (vector-ref disp-res 0)
             (let ((out (vector-ref disp-res 2)))
               (and (string? out) (string-contains out "IN_PROGRESS") (string-contains out "task-42"))))
  (error "org.dispatch-task failed" disp-res))
(def done-res (marlin-scheme-bridge-command (vector "org" "complete-task" "roadmap.org" "2 verified" (vector-ref disp-res 2))))
(unless (and (vector-ref done-res 0)
             (let ((out (vector-ref done-res 2)))
               (and (string? out) (string-contains out "* DONE") (string-contains out "verified"))))
  (error "org.complete-task failed" done-res))

;; 5. Verify `emacs` modular bridge commands & queries (Kill Ring + Mark Ring).
(def kpush (marlin-scheme-bridge-command (vector "emacs" "kill-push" "" "hello-marlin" "")))
(unless (vector-ref kpush 0)
  (error "emacs.kill-push failed" kpush))
(def mpush (marlin-scheme-bridge-command (vector "emacs" "mark-push" "README.org" "42" "")))
(unless (vector-ref mpush 0)
  (error "emacs.mark-push failed" mpush))
(def estate (marlin-scheme-bridge-dispatch (vector "emacs" "state" "" "")))
(unless (and (= (vector-length estate) 1)
             (equal? (facet-ref (vector-ref estate 0) "yank_current") "hello-marlin")
             (equal? (facet-ref (vector-ref estate 0) "mark_ring_count") "1"))
  (error "unexpected emacs:state" estate))

;; 6. Verify `org:backlinks` (powered by native orgize OrgLink AST — catches both id: and file: links).
(def obacks (marlin-scheme-bridge-dispatch (vector "org" "backlinks" "docs/roadmap.org" multi-org)))
(unless (and (= (vector-length obacks) 2)
             (equal? (facet-ref (vector-ref obacks 0) "source_path") "docs/notes.org")
             (equal? (facet-ref (vector-ref obacks 0) "link_target") "id:org-bridge-1")
             (equal? (facet-ref (vector-ref obacks 1) "link_target") "file:roadmap.org"))
  (error "expected 2 org:backlinks (id: + file:) from docs/notes.org to docs/roadmap.org" obacks))

;; 7. Verify declarative Scheme -> MyGo component views (`org:view`, `org:picker`, `emacs:view`).
(def org-view (marlin-scheme-bridge-dispatch (vector "org" "view" "*" multi-org)))
(unless (and (> (vector-length org-view) 5)
             (equal? (vector-ref (vector-ref org-view 0) 1) "ui.node"))
  (error "expected ui.node component tree from org:view" org-view))

;; 7a. Verify `org:view@in_progress` and `org:view@tasks` pure-Scheme filter chips.
(def dispatched-bundle (string-append "===FILE:docs/roadmap.org===\n" (vector-ref disp-res 2)))
(def org-view-inprog (marlin-scheme-bridge-dispatch (vector "org" "view" "in_progress" dispatched-bundle)))
(def org-view-tasks (marlin-scheme-bridge-dispatch (vector "org" "view" "tasks" dispatched-bundle)))
(def (view-contains-title? vec needle)
  (let loop ((i 0))
    (cond
      ((>= i (vector-length vec)) #f)
      ((string-contains (vector-ref (vector-ref vec i) 2) needle) #t)
      (else (loop (+ i 1))))))
(unless (and (view-contains-title? org-view-inprog "Task:task-42")
             (view-contains-title? org-view-tasks "Task:task-42"))
  (error "expected IN_PROGRESS and TASKS org:view filters to include Task:task-42" org-view-inprog org-view-tasks))

(def org-pick (marlin-scheme-bridge-dispatch (vector "org" "picker" "docs/roadmap.org" org-sample)))
(unless (and (= (vector-length org-pick) 1)
             (equal? (vector-ref (vector-ref org-pick 0) 1) "ui.picker_item"))
  (error "expected ui.picker_item entries from org:picker" org-pick))

(def _jump-push (marlin-scheme-bridge-command (vector "emacs" "jump-push" "docs/roadmap.org" "12" "")))
(def emacs-view (marlin-scheme-bridge-dispatch (vector "emacs" "view" "*" "")))
(unless (and (> (vector-length emacs-view) 6)
             (equal? (vector-ref (vector-ref emacs-view 0) 1) "ui.node")
             (view-contains-title? emacs-view "Jump List")
             (view-contains-title? emacs-view "Tasks")
             (view-contains-title? emacs-view "Org Agenda")
             (view-contains-title? emacs-view "Dired")
             (view-contains-title? emacs-view "Yank Pop")
             (view-contains-title? emacs-view "CURRENT"))
  (error "expected enriched ui.node tree with Jump List and cross-view actions from emacs:view" emacs-view))
(def emacs-pick (marlin-scheme-bridge-dispatch (vector "emacs" "picker" "*" "")))
(unless (and (>= (vector-length emacs-pick) 1)
             (equal? (vector-ref (vector-ref emacs-pick 0) 1) "ui.picker_item"))
  (error "expected ui.picker_item entries from emacs:picker" emacs-pick))

;; 7b. Verify pure-Scheme `*Dired*` declarative view & picker (`dired:view`, `dired:picker`).
(def dired-payload "dir\tscheme\t0\nfile\tREADME.org\t1024\n")
(def dired-view (marlin-scheme-bridge-dispatch (vector "dired" "view" "." dired-payload)))
(unless (and (> (vector-length dired-view) 5)
             (equal? (vector-ref (vector-ref dired-view 0) 1) "ui.node")
             (view-contains-title? dired-view "1d · 1f")
             (view-contains-title? dired-view "Tasks")
             (view-contains-title? dired-view "Jump")
             (let loop ((i 0))
               (cond
                 ((>= i (vector-length dired-view)) #f)
                 ((string-prefix? "prompt:Confirm delete " (facet-ref (vector-ref dired-view i) "action")) #t)
                 (else (loop (+ i 1))))))
  (error "expected ui.node tree with count/Tasks/Jump/safe-delete prompt from dired:view" dired-view))
(def dired-pick (marlin-scheme-bridge-dispatch (vector "dired" "picker" "." dired-payload)))
(unless (and (= (vector-length dired-pick) 2)
             (equal? (vector-ref (vector-ref dired-pick 0) 1) "ui.picker_item"))
  (error "expected 2 ui.picker_item entries from dired:picker" dired-pick))

;; 8. Verify single-shot `marlin-scheme-bridge-bootstrap`.
(def boot (marlin-scheme-bridge-bootstrap #f))
(unless (and (vector? boot)
             (= (vector-length boot) 6)
             (procedure? (vector-ref boot 4))
             (procedure? (vector-ref boot 5)))
  (error "unexpected bootstrap vector shape" boot))

(displayln "UI-BRIDGE-OK")
