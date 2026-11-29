;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Contracts for Marlin's native Gerbil Scheme search composition boundary.
(import (only-in :clan/poo/object .cc)
        (only-in :clan/poo/type Exactly Fun Object Record Type.))
(export NativeSearchPlan SearchEngineScopeContract)

(def NativeSearchPlan (.cc Type. '.element? vector?))

(def SearchEngineScopeContract
  (.cc (Record identity: [(Exactly 'marlin/search-engine)]
               project: [(Fun NativeSearchPlan <-)]
               project-plan: [(Fun NativeSearchPlan <- Object)])
       identity: 'marlin/search-engine))
