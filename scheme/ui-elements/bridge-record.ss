;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Uniform native C-ABI record/command vector constructors and shared pure
;;; string/file-bundle helpers for `scheme/ui-bridge` modules.
;;; Query record layout projected by Rust `SchemeBridgeActor`:
;;;   #(record-id kind title summary source-path start-line end-line #(#(k v) ...))
;;; Command result layout projected by Rust `SchemeBridgeActor`:
;;;   #(ok? summary updated-content target-path)
(import (only-in :std/string/misc
                 string-downcase string-join string-split string-suffix? string-trim))
(export make-bridge-record-vec
        make-bridge-command-vec
        str-trim
        str-join
        str-suffix?
        str-downcase
        str-split-lines
        parse-multi-file-payload)

(def (datum->str x)
  (cond
    ((string? x) x)
    ((symbol? x) (symbol->string x))
    ((number? x) (number->string x))
    ((boolean? x) (if x "true" "false"))
    (else (error "bridge facet value must be string, symbol, number, or boolean" x))))

(def (str-trim s)
  (string-trim s))

(def (str-join xs sep)
  (string-join xs sep))

(def (str-suffix? suf s)
  (string-suffix? suf s))

(def (str-downcase s)
  (string-downcase s))

(def (strip-trailing-cr line)
  (let ((len (string-length line)))
    (if (and (> len 0) (char=? (string-ref line (- len 1)) #\return))
      (substring line 0 (- len 1))
      line)))

(def (str-split-lines s)
  (map strip-trailing-cr (string-split s #\newline)))

;;; Multi-file workspace bundle crossing Rust -> Scheme natively as a vector
;;; `#(#(relative-path content) ...)` — zero text delimiter framing or injection.
;;; Also accepts a single-file string payload paired with `default-path`.
(def (parse-multi-file-payload default-path payload)
  (cond
    ((vector? payload)
     (let ((n (vector-length payload)))
       (let loop ((i 0) (acc '()))
         (if (>= i n)
           (reverse acc)
           (let ((entry (vector-ref payload i)))
             (unless (and (vector? entry)
                          (= (vector-length entry) 2)
                          (string? (vector-ref entry 0))
                          (string? (vector-ref entry 1)))
               (error "parse-multi-file-payload: expected #(path content) string vector" entry))
             (loop (+ i 1)
                   (cons (cons (vector-ref entry 0) (vector-ref entry 1)) acc)))))))
    ((string? payload)
     (if (string=? payload "")
       '()
       (list (cons default-path payload))))
    (else
     (error "parse-multi-file-payload: expected native file vector or string" payload))))

(def (require-string field val)
  (unless (string? val)
    (error "bridge record field must be a string" field val))
  val)

(def (require-int field val)
  (unless (exact-integer? val)
    (error "bridge record field must be an exact integer" field val))
  val)

(def (make-bridge-record-vec id kind title summary source-path start-line end-line facets-alist)
  (unless (list? facets-alist)
    (error "make-bridge-record-vec: facets must be an alist" facets-alist))
  (vector
    (require-string 'id id)
    (require-string 'kind kind)
    (require-string 'title title)
    (require-string 'summary summary)
    (require-string 'source-path source-path)
    (require-int 'start-line start-line)
    (require-int 'end-line end-line)
    (list->vector
      (map (lambda (kv)
             (unless (pair? kv)
               (error "make-bridge-record-vec: facet entry must be a pair" kv))
             (vector (datum->str (car kv))
                     (datum->str (cdr kv))))
           facets-alist))))

(def (make-bridge-command-vec ok? summary updated-content target-path)
  (unless (boolean? ok?)
    (error "make-bridge-command-vec: ok? must be a boolean" ok?))
  (vector
    ok?
    (require-string 'summary summary)
    (require-string 'updated-content updated-content)
    (require-string 'target-path target-path)))
