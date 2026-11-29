;;; -*- Gerbil -*-
;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Yuanxu publication for scheme/emacs/markdown.

(import (only-in :clan/poo/object .def .o)
        "./types.ss"
        "./objects.ss")
(export Markdown)

(.def Markdown
  identity: 'emacs/markdown
  tags: '(emacs packages markdown)
  core: (.o scope-contract: MarkdownScopeContract
            exports: MarkdownScope))
