;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Contracts for Marlin's Doom-inspired Workspace (persp-mode), recursive
;;; multi-window manager (winum + winner-mode + dedicated windows), and Popup
;;; Rule (set-popup-rule!) manager.
(import (only-in :clan/poo/object .cc)
        (only-in :clan/poo/number Integer Real)
        (only-in :clan/poo/type Bool Enum Exactly Fun List Nullable Object Record String Symbol Type.))
(export PopupSideContract PopupQuitContract PopupTtlContract SplitDirectionContract
        UiWorkspacesScopeContract)

(def PopupSideContract (Enum bottom right left top))
(def PopupQuitContract (Enum current other never))
(def PopupTtlContract (Enum ephemeral session persistent))
(def SplitDirectionContract (Enum vertical horizontal))

(def VectorContract
  (.cc Type. '.element? vector?))

(def UiWorkspacesScopeContract
  (.cc (Record identity: [(Exactly 'marlin/ui-workspaces)]
               default-popup-rules: [(List Object)]
               make-state: [(Fun Object)]
               make-popup-rule: [(Fun Object <- String Symbol Real Bool Symbol Symbol Bool)]
               add-popup-rule: [(Fun Object <- Object Object)]
               match-popup-rule: [(Fun (Nullable Object) <- Object String)]
               create-workspace: [(Fun Object <- Object String String String)]
               switch-workspace: [(Fun Object <- Object String)]
               kill-workspace: [(Fun Object <- Object String)]
               open-buffer: [(Fun Object <- Object String)]
               dismiss-popup: [(Fun Object <- Object)]
               toggle-popup: [(Fun Object <- Object)]
               raise-popup: [(Fun Object <- Object)]
               workspace-buffers: [(Fun (List String) <- Object)]
               all-workspace-buffers: [(Fun (List String) <- Object)]
               isolate-buffer-candidates: [(Fun (List String) <- Object (List String) Bool)]
               window-list: [(Fun (List Object) <- Object)]
               window-count: [(Fun Integer <- Object)]
               focused-window: [(Fun Object <- Object)]
               window-number: [(Fun Integer <- Object String)]
               focused-window-number: [(Fun Integer <- Object)]
               split-window: [(Fun Object <- Object SplitDirectionContract String)]
               select-window-number: [(Fun Object <- Object Integer)]
               other-window: [(Fun Object <- Object Integer)]
               delete-window: [(Fun Object <- Object)]
               delete-other-windows: [(Fun Object <- Object)]
               swap-windows: [(Fun Object <- Object)]
               resize-window: [(Fun Object <- Object Real)]
               balance-windows: [(Fun Object <- Object)]
               toggle-dedicated: [(Fun Object <- Object)]
               winner-undo: [(Fun Object <- Object)]
               winner-redo: [(Fun Object <- Object)]
               modeline-window-indicator: [(Fun String <- Object String Bool)]
               project-window-tree: [(Fun VectorContract <- Object)]
               project-state: [(Fun VectorContract <- Object)]
               project-popup-rules: [(Fun VectorContract <- Object)])
       identity: 'marlin/ui-workspaces))
