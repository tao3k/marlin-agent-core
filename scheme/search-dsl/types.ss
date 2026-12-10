;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Type contracts for Marlin's unified `:gerbil-ascent` + `:gerbil-parser` +
;;; POO Search DSL (`scheme/search-dsl`).
(import (only-in :clan/poo/object .cc)
        (only-in :clan/poo/type Exactly Fun List Object Or Record String Symbol Type.))
(export SearchDslForm
        SearchDslEdb
        SearchDslLangKey
        SearchDslVector
        SearchDslConformancePack
        SearchDslJsonSchema
        SearchDslScopeContract)

(def SearchDslForm (.cc Type. '.element? pair?))
(def SearchDslEdb
  (.cc Type. '.element? (lambda (x) (and (list? x) (andmap pair? x)))))
(def SearchDslLangKey (Or Symbol String))
(def SearchDslVector (.cc Type. '.element? vector?))
(def SearchDslConformancePack (.cc Type. '.element? hash-table?))
(def SearchDslJsonSchema
  (.cc Type. '.element? (lambda (x) (and (list? x) (andmap pair? x)))))

(def SearchDslScopeContract
  (.cc (Record identity: [(Exactly 'marlin/search-dsl)]
               registry: [Object]
               read-query: [(Fun SearchDslForm <- String)]
               repair-query: [(Fun SearchDslVector <- String)]
               compile-prefilter: [(Fun SearchDslVector <- String)]
               evaluate-edb: [(Fun SearchDslVector <- String SearchDslEdb)]
               extract-facts: [(Fun SearchDslVector <- SearchDslVector)]
               completions: [(Fun SearchDslVector <- String)]
               tool-description: [(Fun String <-)]
               parse-selector: [(Fun SearchDslVector <- String)]
               conformance-pack: [(Fun SearchDslConformancePack <- SearchDslLangKey)]
               all-conformance-packs: [(Fun (List SearchDslConformancePack) <-)]
               language-json-schema: [(Fun SearchDslJsonSchema <- SearchDslLangKey)])
       identity: 'marlin/search-dsl))
