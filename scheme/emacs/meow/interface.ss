;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

(import (only-in :clan/poo/object .def .o)
        "./key-bindings.ss" "./types.ss" "syntax.ss")
(export UiMeow (import: "syntax.ss"))

(.def UiMeow
  identity: 'emacs/meow
  tags: '(emacs packages meow)
  core: (.o scope-contract: UiMeowScopeContract exports: UiMeowScope))
