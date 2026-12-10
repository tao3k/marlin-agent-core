;;; -*- Gerbil -*-
;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Yuanxu publication for scheme/emacs/dired.

(import (only-in :clan/poo/object .def .o)
        "./types.ss"
        "./objects.ss")
(export Dired)

(.def Dired
  identity: 'emacs/dired
  tags: '(emacs packages dired)
  core: (.o scope-contract: DiredScopeContract
            exports: DiredScope))
