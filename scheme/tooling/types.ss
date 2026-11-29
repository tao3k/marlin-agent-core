;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

(import (only-in :clan/poo/object .cc)
        (only-in :clan/poo/number Integer)
        (only-in :clan/poo/type Bool Enum Exactly Fun Nullable Record String Symbol Tuple Type. element?))
(export ToolParamType
        NativeToolParamProjection
        NativeToolDeclarationProjection
        NativeToolDeclarations
        ToolingScopeContract)

(def (vector-of? elem-type)
  (lambda (value)
    (and (vector? value)
         (let loop ((i 0) (n (vector-length value)))
           (or (= i n)
               (and (element? elem-type (vector-ref value i))
                    (loop (+ i 1) n)))))))

(def ToolParamType (Enum string integer number boolean string-array))
(def StringVector (.cc Type. '.element? (vector-of? String)))
(def NativeToolParamProjection
  (Tuple Symbol ToolParamType String Bool (Nullable StringVector)))
(def NativeToolParamsVector
  (.cc Type. '.element? (vector-of? NativeToolParamProjection)))
(def NativeToolDeclarationProjection
  (Tuple Symbol String Symbol Symbol NativeToolParamsVector Integer Integer))
(def NativeToolDeclarations
  (.cc Type. '.element? (vector-of? NativeToolDeclarationProjection)))

(def ToolingScopeContract
  (.cc (Record identity: [(Exactly 'marlin/tooling)]
               project: [(Fun NativeToolDeclarations <-)])
       identity: 'marlin/tooling))
