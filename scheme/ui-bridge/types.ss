;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; POO type contracts for Marlin's Unified Scheme Bridge Hub (`scheme/ui-bridge`):
;;; thin C-ABI dispatcher aggregating independent Emacs packages under `scheme/emacs/`.
(import (only-in :clan/poo/object .cc)
        (only-in :clan/poo/type Exactly List Record)
        (only-in "../ui-elements/bridge-types.ss" ProcContract BridgeModuleContract))
(export BridgeModuleContract
        UiBridgeScopeContract)

(def UiBridgeScopeContract
  (.cc (Record
         identity: [(Exactly 'marlin/ui-bridge)]
         default-modules: [(List BridgeModuleContract)]
         list-namespaces: [ProcContract]
         register-module: [ProcContract]
         dispatch: [ProcContract])
       identity: 'marlin/ui-bridge))
