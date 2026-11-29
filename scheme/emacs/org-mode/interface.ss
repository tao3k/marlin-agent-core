;;; -*- Gerbil -*-
;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Yuanxu publication for scheme/emacs/org-mode.

(import (only-in :clan/poo/object .def .o)
        "./types.ss"
        "./objects.ss")
(export OrgMode)

(.def OrgMode
  identity: 'emacs/org-mode
  tags: '(emacs packages org-mode)
  core: (.o scope-contract: OrgModeScopeContract
            exports: OrgModeScope))
