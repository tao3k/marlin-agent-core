;;; -*- Gerbil -*-
;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Regression test verifying Yuanxu Profile Tags (`tags: '(emacs packages <name>)`)
;;; across all 14 packages under `scheme/emacs/` and `by-tag 'emacs` targeting.

(import (only-in :std/misc/ports read-file-string)
        (only-in :tao3k/yuanxu/module-system/source/init module-interface-tags))

(def expected-emacs-packages
  '(core org-mode markdown dired magit hydra meow helm modes modeline centaur-tabs themes layout workspaces))

(for-each
  (lambda (pkg)
    (let* ((path (string-append "scheme/emacs/" (symbol->string pkg) "/interface.ss"))
           (text (read-file-string path))
           (tags (module-interface-tags path text)))
      (unless (and (list? tags)
                   (memq 'emacs tags)
                   (memq 'packages tags)
                   (memq pkg tags))
        (error "Missing expected Yuanxu Emacs profile tags" path tags))))
  expected-emacs-packages)

(displayln "EMACS-PROFILE-TAGS-OK")
