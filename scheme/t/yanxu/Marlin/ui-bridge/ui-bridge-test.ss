;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; End-to-end test for Marlin's Unified Scheme Bridge Hub (`scheme/ui-bridge`):
;;; verifies modular namespace discovery (`org`, `markdown`, `doc`, `emacs`, `dired`),
;;; real Org Mode (`orgize`) Document IR + native multi-file vector workspace Agenda
;;; + interactive checkbox/TODO/capture mutations, Markdown IR, pure Emacs transitions,
;;; Org backlinks, fail-closed unknown query verbs, budget-checked `mygo-flatten-view`,
;;; `ui-element->mygo-nodes`, `BridgeModuleContract`, and single-shot bootstrap.
(import :std/test
        (only-in :clan/poo/object .o)
        (only-in :std/string/misc string-contains)
        (only-in :marlin-agent-core/ui-bridge/funcs
                 marlin-scheme-bridge-list-namespaces
                 marlin-scheme-bridge-register!
                 marlin-scheme-bridge-dispatch
                 marlin-scheme-bridge-command
                 marlin-scheme-bridge-bootstrap)
        (only-in :marlin-agent-core/ui-elements/funcs ui-rows ui-slot ui-text)
        (only-in :marlin-agent-core/ui-elements/mygo-view
                 mygo-col mygo-flatten-view mygo-text ui-element->mygo-nodes))
(export ui-bridge-test)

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

(def (view-contains-title? vec needle)
  (let loop ((i 0))
    (cond
      ((>= i (vector-length vec)) #f)
      ((string-contains (vector-ref (vector-ref vec i) 2) needle) #t)
      (else (loop (+ i 1))))))

(def org-sample
  "#+title: 统一 Scheme Bridge\n* TODO [#A] 实现 Org 渲染 :org:ui:\nSCHEDULED: <2026-11-28 Sat> DEADLINE: <2026-12-01 Tue>\n:PROPERTIES:\n:ID: org-bridge-1\n:END:\n正文 *加粗* 和 =代码=。\n- [X] 统一 Scheme Bridge\n- [ ] Org Agenda\n| 层级 | 职责 |\n|------+------|\n| Scheme | 解析 |\n#+begin_src rust\n* TODO not a headline\nfn main() {}\n#+end_src\n#+begin_quote\nPure modular bridge.\n#+end_quote\n")

(def notes-sample
  "#+title: Notes\n:PROPERTIES:\n:ID: notes-1\n:END:\n* NEXT Wire Backlinks\nSee [[id:org-bridge-1][Bridge Spec]] and [[file:roadmap.org][Roadmap]].\n")

(def multi-org-bundle
  (vector (vector "docs/roadmap.org" org-sample)
          (vector "docs/notes.org" notes-sample)))

(def ui-bridge-test
  (test-suite "Marlin Unified Scheme Bridge & MyGo View Contracts"

    (test-case "namespace discovery exposes all 5 modular packages"
      (let ((ns-list (vector->list (marlin-scheme-bridge-list-namespaces #f))))
        (for-each
          (lambda (ns)
            (check (and (member ns ns-list) #t) => #t))
          '("org" "markdown" "doc" "emacs" "dired"))))

    (test-case "real Org Mode projection via doc:parse including UTF-8"
      (let* ((org-blocks (marlin-scheme-bridge-dispatch (vector "doc" "parse" "README.org" org-sample)))
             (block-kinds (map (lambda (r) (facet-ref r "block_kind")) (vector->list org-blocks))))
        (for-each
          (lambda (k)
            (check (and (member k block-kinds) #t) => #t))
          '("heading" "org-planning" "drawer" "paragraph" "list" "table" "code" "quote"))))

    (test-case "native multi-file vector workspace agenda resists delimiter injection"
      (let ((agenda (marlin-scheme-bridge-dispatch (vector "org" "agenda" "*" multi-org-bundle))))
        (check (vector-length agenda) => 2)
        (check (facet-ref (vector-ref agenda 0) "todo_word") => "TODO")
        (check (facet-ref (vector-ref agenda 0) "scheduled") => "<2026-11-28 Sat>")
        (check (facet-ref (vector-ref agenda 1) "todo_word") => "NEXT"))
      ;; Literal marker text inside a single file must NOT split into phantom files.
      (let* ((injected "* TODO Safe Task\n<<<MARLIN-FILE:evil.org>>>\n* NEXT Injected Heading\n")
             (agenda (marlin-scheme-bridge-dispatch (vector "org" "agenda" "safe.org" injected))))
        (check (vector-length agenda) => 2)
        (check (vector-ref (vector-ref agenda 0) 4) => "safe.org")
        (check (vector-ref (vector-ref agenda 1) 4) => "safe.org")))

    (test-case "interactive Org write-back commands round-trip cleanly"
      (let ((toggled (marlin-scheme-bridge-command (vector "org" "toggle-checkbox" "README.org" "9" org-sample)))
            (cycled (marlin-scheme-bridge-command (vector "org" "cycle-todo" "README.org" "2" org-sample)))
            (captured (marlin-scheme-bridge-command (vector "org" "capture" "inbox.org" "Ship Org Agenda" ""))))
        (check (vector-ref toggled 0) => #t)
        (check (> (string-length (vector-ref toggled 2)) 0) => #t)
        (check (vector-ref cycled 0) => #t)
        (let ((cycled-agenda (marlin-scheme-bridge-dispatch (vector "org" "agenda" "README.org" (vector-ref cycled 2)))))
          (check (facet-ref (vector-ref cycled-agenda 0) "todo_word") => "NEXT"))
        (check (vector-ref captured 0) => #t)
        (check (string-prefix? "* TODO Ship Org Agenda" (vector-ref captured 2)) => #t)
        (let* ((sched (marlin-scheme-bridge-command (vector "org" "schedule" "inbox.org" "1 2026-12-05" (vector-ref captured 2))))
               (tagged (marlin-scheme-bridge-command (vector "org" "set-tags" "inbox.org" "1 org,babel" (vector-ref sched 2))))
               (babel-src "#+NAME: eval-1\n#+begin_src sh\necho hi\n#+end_src\n")
               (with-res (marlin-scheme-bridge-command (vector "org" "write-results" "babel.org" "eval-1\nhi" babel-src)))
               (disp-res (marlin-scheme-bridge-command (vector "org" "dispatch-task" "roadmap.org" "2 task-42" org-sample)))
               (done-res (marlin-scheme-bridge-command (vector "org" "complete-task" "roadmap.org" "2 verified" (vector-ref disp-res 2)))))
          (check (vector-ref sched 0) => #t)
          (check (vector-ref tagged 0) => #t)
          (check (vector-ref with-res 0) => #t)
          (check (> (string-length (vector-ref with-res 2)) (string-length babel-src)) => #t)
          (check (vector-ref disp-res 0) => #t)
          (check (and (string-contains (vector-ref disp-res 2) "IN_PROGRESS")
                      (string-contains (vector-ref disp-res 2) "task-42")
                      #t)
                 => #t)
          (check (vector-ref done-res 0) => #t)
          (check (and (string-contains (vector-ref done-res 2) "* DONE")
                      (string-contains (vector-ref done-res 2) "verified")
                      #t)
                 => #t))))

    (test-case "org backlinks, declarative views, and filter chips work over native bundles"
      (let* ((obacks (marlin-scheme-bridge-dispatch (vector "org" "backlinks" "docs/roadmap.org" multi-org-bundle)))
             (org-view (marlin-scheme-bridge-dispatch (vector "org" "view" "*" multi-org-bundle)))
             (disp-res (marlin-scheme-bridge-command (vector "org" "dispatch-task" "roadmap.org" "2 task-42" org-sample)))
             (dispatched-bundle (vector (vector "docs/roadmap.org" (vector-ref disp-res 2))))
             (org-view-inprog (marlin-scheme-bridge-dispatch (vector "org" "view" "in_progress" dispatched-bundle)))
             (org-view-tasks (marlin-scheme-bridge-dispatch (vector "org" "view" "tasks" dispatched-bundle)))
             (org-pick (marlin-scheme-bridge-dispatch (vector "org" "picker" "docs/roadmap.org" org-sample))))
        (check (vector-length obacks) => 2)
        (check (facet-ref (vector-ref obacks 0) "source_path") => "docs/notes.org")
        (check (facet-ref (vector-ref obacks 0) "link_target") => "id:org-bridge-1")
        (check (facet-ref (vector-ref obacks 1) "link_target") => "file:roadmap.org")
        (check (> (vector-length org-view) 5) => #t)
        (check (vector-ref (vector-ref org-view 0) 1) => "ui.node")
        (check (view-contains-title? org-view-inprog "Task:task-42") => #t)
        (check (view-contains-title? org-view-tasks "Task:task-42") => #t)
        (check (vector-length org-pick) => 1)
        (check (vector-ref (vector-ref org-pick 0) 1) => "ui.picker_item")))

    (test-case "emacs and dired modular bridge commands, views, and pickers work"
      (let ((kpush (marlin-scheme-bridge-command (vector "emacs" "kill-push" "" "hello-marlin" "")))
            (mpush (marlin-scheme-bridge-command (vector "emacs" "mark-push" "README.org" "42" "")))
            (jpush (marlin-scheme-bridge-command (vector "emacs" "jump-push" "docs/roadmap.org" "12" ""))))
        (check (vector-ref kpush 0) => #t)
        (check (vector-ref mpush 0) => #t)
        (check (vector-ref jpush 0) => #t)
        (let* ((estate (marlin-scheme-bridge-dispatch (vector "emacs" "state" "" "")))
               (emacs-view (marlin-scheme-bridge-dispatch (vector "emacs" "view" "*" "")))
               (emacs-pick (marlin-scheme-bridge-dispatch (vector "emacs" "picker" "*" "")))
               (dired-payload "dir\tscheme\t0\nfile\tREADME.org\t1024\n")
               (dired-view (marlin-scheme-bridge-dispatch (vector "dired" "view" "." dired-payload)))
               (dired-pick (marlin-scheme-bridge-dispatch (vector "dired" "picker" "." dired-payload))))
          (check (vector-length estate) => 1)
          (check (facet-ref (vector-ref estate 0) "yank_current") => "hello-marlin")
          (check (view-contains-title? emacs-view "Jump List") => #t)
          (check (view-contains-title? emacs-view "CURRENT") => #t)
          (check (>= (vector-length emacs-pick) 1) => #t)
          (check (view-contains-title? dired-view "1d · 1f") => #t)
          (check (vector-length dired-pick) => 2))))

    (test-case "unknown query verbs, budget overflow, and malformed bridge modules fail closed"
      (check-exception (marlin-scheme-bridge-dispatch (vector "org" "bogus-verb" "" "")) error?)
      (check-exception (marlin-scheme-bridge-dispatch (vector "markdown" "bogus-verb" "" "")) error?)
      (check-exception (marlin-scheme-bridge-dispatch (vector "dired" "bogus-verb" "" "")) error?)
      (check-exception (marlin-scheme-bridge-dispatch (vector "emacs" "bogus-verb" "" "")) error?)
      (check-exception
        (marlin-scheme-bridge-register! (.o namespace: "bad" owner-id: "bad" description: "bad" handle-query: #f handle-command: #f))
        error?)
      ;; Depth > 24 must fail closed instead of silently truncating.
      (let loop ((d 0) (node (mygo-text "leaf")))
        (if (< d 26)
          (loop (+ d 1) (mygo-col (list node)))
          (check-exception (mygo-flatten-view node) error?)))
      ;; Canonical ui-elements bridge cleanly to mygo-* view nodes.
      (let* ((elem (ui-rows (list (ui-text (list (cons 'accent "Marlin")))
                                  (ui-slot 'workbench.main))))
             (flat (mygo-flatten-view (ui-element->mygo-nodes elem))))
        (check (length flat) => 3)))

    (test-case "single-shot marlin-scheme-bridge-bootstrap returns 6-slot native vector"
      (let ((boot (marlin-scheme-bridge-bootstrap #f)))
        (check (vector? boot) => #t)
        (check (vector-length boot) => 6)
        (check (procedure? (vector-ref boot 4)) => #t)
        (check (procedure? (vector-ref boot 5)) => #t)))))
