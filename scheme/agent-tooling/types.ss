;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

(import (only-in :clan/poo/object .cc)
        (only-in :clan/poo/number Integer)
        (only-in :clan/poo/type Bool Enum Exactly Fun Nullable Record String Symbol Tuple Type. element?))
(export ToolCapabilityIdType
        ToolParamType
        NativeToolParamProjection
        NativeToolDeclarationProjection
        NativeToolDeclarations
        ToolingScopeContract)

(def (tool-capability-char? ch)
  (or (and (char>=? ch #\a) (char<=? ch #\z))
      (and (char>=? ch #\0) (char<=? ch #\9))
      (char=? ch #\-)
      (char=? ch #\_)))

(def (tool-capability-symbol? value)
  (and (symbol? value)
       (let* ((s (symbol->string value))
              (n (string-length s)))
         (and (<= 1 n 64)
              (let ((c0 (string-ref s 0)))
                (and (char>=? c0 #\a) (char<=? c0 #\z)))
              (let loop ((i 1))
                (or (= i n)
                    (and (tool-capability-char? (string-ref s i))
                         (loop (+ i 1)))))))))

(def (vector-of? elem-type)
  (lambda (value)
    (and (vector? value)
         (let loop ((i 0) (n (vector-length value)))
           (or (= i n)
               (and (element? elem-type (vector-ref value i))
                    (loop (+ i 1) n)))))))

(def ToolCapabilityIdType (.cc Type. '.element? tool-capability-symbol?))
(def ToolParamType (Enum string integer number boolean string-array))
(def StringVector (.cc Type. '.element? (vector-of? String)))
(def NativeToolParamProjection
  (Tuple Symbol ToolParamType String Bool (Nullable StringVector)))
(def NativeToolParamsVector
  (.cc Type. '.element? (vector-of? NativeToolParamProjection)))
(def NativeToolDeclarationProjection
  (Tuple Symbol String ToolCapabilityIdType (Exactly 'ask) NativeToolParamsVector Integer Integer))
(def NativeToolDeclarations
  (.cc Type. '.element? (vector-of? NativeToolDeclarationProjection)))

(def ToolingScopeContract
  (.cc (Record identity: [(Exactly 'marlin/agent-tooling)]
               project: [(Fun NativeToolDeclarations <-)])
       identity: 'marlin/agent-tooling))
