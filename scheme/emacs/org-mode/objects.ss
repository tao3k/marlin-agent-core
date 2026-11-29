;;; -*- Gerbil -*-
;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Emacs Org-mode package backed by native orgize AST & org-edit algebra.

(import (only-in :clan/poo/object .def)
        (only-in "../../ui-bridge/org-module.ss" OrgBridgeModule))
(export OrgModeScope)

(.def OrgModeScope
  namespace: "org"
  major-modes: '(org-mode org-agenda-mode)
  bridge-module: OrgBridgeModule)
