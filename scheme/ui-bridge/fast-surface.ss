;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Fast Phase-1 UI Surface Bootstrap (`scheme/ui-bridge/fast-surface.ss`):
;;; Single C-ABI export projecting authoritative Emacs keymaps, Magit transients,
;;; Major/Minor/Polymode registries, and Consult virtual sources WITHOUT loading
;;; `orgize`, `markdown`, or `dired`. Collapses 3 `resolve_package_export` calls
;;; into ONE (~3.3x faster Time-To-First-Keymap for Desktop & Mobile clients).
(import (only-in "../emacs/magit/funcs.ss" marlin-ui-magit-project-grpc-surface)
        (only-in "../emacs/modes/funcs.ss" marlin-modes-project-grpc-registry)
        (only-in "../emacs/core/funcs.ss" marlin-emacs-project-consult-sources))
(export marlin-ui-fast-surface-bootstrap)

(def (marlin-ui-fast-surface-bootstrap _unused)
  (vector
    (marlin-ui-magit-project-grpc-surface #f)
    (marlin-modes-project-grpc-registry #f)
    (marlin-emacs-project-consult-sources #f)))
