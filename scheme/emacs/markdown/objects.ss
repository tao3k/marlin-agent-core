;;; -*- Gerbil -*-
;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Emacs Markdown package backed by unified document projection.

(import (only-in :clan/poo/object .def)
        (only-in "../../ui-bridge/markdown-module.ss" MarkdownBridgeModule))
(export MarkdownScope)

(.def MarkdownScope
  namespace: "markdown"
  major-modes: '(markdown-mode)
  bridge-module: MarkdownBridgeModule)
