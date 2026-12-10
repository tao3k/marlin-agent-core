;;; -*- Gerbil -*-
;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Regression test verifying Yuanxu Profile Tags (`tags: '(emacs packages <name>)`)
;;; across all 14 packages under `scheme/emacs/` and `by-tag 'emacs` targeting.
(import :std/test
        (only-in :std/misc/ports read-file-string)
        (only-in :tao3k/yuanxu/module-system/source/init module-interface-tags))
(export emacs-profiles-test)

(def expected-emacs-packages
  '(core org-mode markdown dired magit hydra meow helm modes modeline centaur-tabs themes layout workspaces))

(def (resolve-emacs-root)
  (cond
    ((file-exists? "emacs/core/interface.ss") "emacs")
    ((file-exists? "scheme/emacs/core/interface.ss") "scheme/emacs")
    (else (error "unable to locate scheme/emacs directory"))))

(def emacs-profiles-test
  (test-suite "Yuanxu Emacs Package Profile Tags"
    (test-case "all 14 packages under scheme/emacs carry expected profile tags"
      (let ((base (resolve-emacs-root)))
        (for-each
          (lambda (pkg)
            (let* ((path (string-append base "/" (symbol->string pkg) "/interface.ss"))
                   (text (read-file-string path))
                   (tags (module-interface-tags path text)))
              (check (and (list? tags)
                          (memq 'emacs tags)
                          (memq 'packages tags)
                          (memq pkg tags)
                          #t)
                     => #t)))
          expected-emacs-packages)))))
