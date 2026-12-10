;;; -*- Gerbil -*-
;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Emacs Dired package object scope.

(import (only-in :clan/poo/object .def)
        (only-in "./funcs.ss" DiredBridgeModule))
(export DiredScope)

(.def DiredScope
  namespace: "dired"
  major-modes: '(dired-mode)
  bridge-module: DiredBridgeModule)
