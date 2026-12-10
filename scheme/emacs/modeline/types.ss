;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

(import (only-in :clan/poo/object .cc)
        (only-in :clan/poo/number Integer)
        (only-in :clan/poo/type Bool Exactly Fun List Object Record String Symbol Type.))
(export UiModelineScopeContract)

(def UiBarValue (.cc Type. '.element? vector?))

(def UiModelineScopeContract
  (.cc (Record identity: [(Exactly 'marlin/ui-modeline)]
               nodes: [(Fun (List Object) <-)]
               nodes-for: [(Fun (List Object) <- Symbol)]
               bar-for: [(Fun UiBarValue <- (List Object))]
               preset-spec: [(Fun Object <- Symbol)]
               visible-segments: [(Fun Object <- Symbol Integer Bool Bool)]
               shrink-path: [(Fun String <- String)])
       identity: 'marlin/ui-modeline))
