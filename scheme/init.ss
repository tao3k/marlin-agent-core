;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Select the modules owned by Marlin.

(import (only-in :tao3k/yuanxu/lang yuanxu!))

(yuanxu!
  ;; Enforce ./t/yanxu/Marlin/<module>/ ownership and disallow undeclared
  ;; subdirectories at build and qualification time. Keep legacy flat
  ;; ./t/*-test.ss temporarily admitted while remaining module suites migrate
  ;; into ./t/yanxu/Marlin/<module>/.
  :test-independent-dirs ("fixtures")
  allow-root-independent-tests?: #t
  :load-modules "."
  mode: explicit
  mount: Marlin
  :test-dir "./t"
  (context-system +causal +durable)
  (artifacts)
  (brief-to-draft)
  (ui-components)
  (ui-elements)
  (ui-transcript)
  (ui-bridge)
  (search-engine)
  (repair +ast-patch)
  (search-dsl)
  (ast-style)
  (ui)
  (ui-tui)
  (ui-mygo)
  (agent-tooling +sandbox)
  (agent-testing)
  (agent-hooks)
  (scheme-package-hooks)
  (policy)
  (gitops +worktrunk)
  (graph-engine +sqlite-turso)
  (envrc)
  (deck-runtime)
  (bench)
  (c-abi)
  :emacs
  (core)
  (org-mode)
  (markdown)
  (dired)
  (magit)
  (hydra)
  (meow)
  (helm)
  (modes)
  (modeline)
  (centaur-tabs)
  (themes)
  (layout)
  (workspaces))
