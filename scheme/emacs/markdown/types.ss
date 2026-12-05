;;; -*- Gerbil -*-
;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Types and contracts for the Emacs Markdown package.

(import (only-in :clan/poo/object .cc)
        (only-in :clan/poo/type List Record String Symbol)
        (only-in "../../ui-elements/bridge-types.ss" BridgeModuleContract))
(export MarkdownScopeContract)

(def MarkdownScopeContract
  (.cc (Record
         namespace: [String]
         major-modes: [(List Symbol)]
         bridge-module: [BridgeModuleContract])
       identity: 'emacs/markdown))
