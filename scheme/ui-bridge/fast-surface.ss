;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Fast Phase-1 UI Surface Bootstrap (`scheme/ui-bridge/fast-surface.ss`):
;;; Single C-ABI export projecting authoritative Emacs keymaps, Magit transients,
;;; Major/Minor/Polymode registries, and Consult virtual sources WITHOUT loading
;;; `orgize`, `markdown`, or `dired`, plus an in-VM Phase-2 loader closure that
;;; imports `:marlin-agent-core/ui-bridge/funcs` directly inside the warm VM
;;; without paying a second `gerbil.pkg` resolution pass.
(import (only-in "../emacs/magit/funcs.ss" marlin-ui-magit-project-grpc-surface)
        (only-in "../emacs/modes/funcs.ss" marlin-modes-project-grpc-registry)
        (only-in "../emacs/core/funcs.ss" marlin-emacs-project-consult-sources))
(export marlin-ui-fast-surface-bootstrap
        marlin-ui-load-bridge-phase2)

(def (marlin-ui-load-bridge-phase2 _unused)
  (eval '(begin
           (import :marlin-agent-core/ui-bridge/funcs)
           (vector
             (marlin-scheme-bridge-list-namespaces #f)
             marlin-scheme-bridge-dispatch
             marlin-scheme-bridge-command))))

(def (marlin-ui-fast-surface-bootstrap _unused)
  (vector
    (marlin-ui-magit-project-grpc-surface #f)
    (marlin-modes-project-grpc-registry #f)
    (marlin-emacs-project-consult-sources #f)
    marlin-ui-load-bridge-phase2))
