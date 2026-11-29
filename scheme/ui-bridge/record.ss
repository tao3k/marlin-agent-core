;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Uniform native C-ABI record/command vector constructors and shared pure
;;; string/file-bundle helpers for `scheme/ui-bridge` modules.
;;; Query record layout projected by Rust `SchemeBridgeActor`:
;;;   #(record-id kind title summary source-path start-line end-line #(#(k v) ...))
;;; Command result layout projected by Rust `SchemeBridgeActor`:
;;;   #(ok? summary updated-content target-path)
(import (only-in :std/string/misc string-trim))
(export make-bridge-record-vec
        make-bridge-command-vec
        str-trim
        str-join
        str-suffix?
        str-downcase
        str-split-lines
        str-contains-ci?
        parse-multi-file-payload
        extract-org-links-in-text)

(def (datum->str x)
  (cond
    ((string? x) x)
    ((symbol? x) (symbol->string x))
    ((number? x) (number->string x))
    ((boolean? x) (if x "true" "false"))
    (else "")))

(def (str-trim s)
  (string-trim s))

(def (str-join xs sep)
  (cond
    ((null? xs) "")
    ((null? (cdr xs)) (car xs))
    (else
     (let loop ((rem (cdr xs)) (acc (list (car xs))))
       (if (null? rem)
         (apply string-append (reverse acc))
         (loop (cdr rem) (cons (car rem) (cons sep acc))))))))

(def (str-suffix? suf s)
  (let ((slen (string-length s))
        (flen (string-length suf)))
    (and (>= slen flen)
         (string=? (substring s (- slen flen) slen) suf))))

(def (str-downcase s)
  (let* ((len (string-length s))
         (out (make-string len)))
    (let loop ((i 0))
      (if (>= i len)
        out
        (begin
          (string-set! out i (char-downcase (string-ref s i)))
          (loop (+ i 1)))))))

(def (str-split-lines s)
  (let ((len (string-length s)))
    (let loop ((i 0) (start 0) (acc '()))
      (cond
        ((>= i len)
         (reverse (cons (substring s start len) acc)))
        ((char=? (string-ref s i) #\newline)
         (let ((line-end (if (and (> i start) (char=? (string-ref s (- i 1)) #\return))
                           (- i 1)
                           i)))
           (loop (+ i 1) (+ i 1) (cons (substring s start line-end) acc))))
        (else (loop (+ i 1) start acc))))))

(def (str-contains-ci? hay needle)
  (let* ((h (str-downcase hay))
         (n (str-downcase needle))
         (hlen (string-length h))
         (nlen (string-length n)))
    (cond
      ((= nlen 0) #t)
      ((> nlen hlen) #f)
      (else
       (let loop ((i 0))
         (cond
           ((> (+ i nlen) hlen) #f)
           ((string=? (substring h i (+ i nlen)) n) #t)
           (else (loop (+ i 1)))))))))

;; Multi-file workspace bundle format sent by Rust `UnifiedSchemeBridge` for
;; workspace-wide queries (`org:agenda`, `roam:nodes`, `roam:backlinks`):
;;   <<<MARLIN-FILE:relative/path.org>>>
;;   <file contents>
;; Returns list of `(path . content)` pairs. Falls back to single-file `(arg . payload)`.
(def *file-marker-prefix* "<<<MARLIN-FILE:")
(def *file-marker-suffix* ">>>")

(def (parse-file-marker line)
  (let ((plen (string-length *file-marker-prefix*))
        (slen (string-length *file-marker-suffix*))
        (llen (string-length line)))
    (if (and (> llen (+ plen slen))
             (string-prefix? *file-marker-prefix* line)
             (str-suffix? *file-marker-suffix* line))
      (substring line plen (- llen slen))
      #f)))

(def (parse-multi-file-payload default-path payload)
  (let ((lines (str-split-lines payload)))
    (if (and (pair? lines) (parse-file-marker (car lines)))
      (let loop ((rem lines) (cur-path #f) (cur-lines '()) (acc '()))
        (cond
          ((null? rem)
           (let ((final (if cur-path
                          (cons (cons cur-path (str-join (reverse cur-lines) "\n")) acc)
                          acc)))
             (reverse final)))
          ((parse-file-marker (car rem))
           => (lambda (next-path)
                (let ((next-acc (if cur-path
                                  (cons (cons cur-path (str-join (reverse cur-lines) "\n")) acc)
                                  acc)))
                  (loop (cdr rem) next-path '() next-acc))))
          (else
           (loop (cdr rem) cur-path (cons (car rem) cur-lines) acc))))
      (if (string=? payload "")
        '()
        (list (cons default-path payload))))))

;; Extract all `[[target]]` and `[[target][desc]]` Org links on a single line.
;; Returns list of `(target . desc)` pairs.
(def (extract-org-links-in-text line)
  (let ((len (string-length line)))
    (let loop ((i 0) (acc '()))
      (if (>= (+ i 4) len)
        (reverse acc)
        (if (and (char=? (string-ref line i) #\[)
                 (char=? (string-ref line (+ i 1)) #\[))
          (let find-close ((j (+ i 2)))
            (cond
              ((>= (+ j 1) len) (reverse acc))
              ((and (char=? (string-ref line j) #\])
                    (char=? (string-ref line (+ j 1)) #\]))
               (let* ((inner (substring line (+ i 2) j))
                      (split-pos
                        (let scan ((k 0) (ilen (string-length inner)))
                          (cond
                            ((>= (+ k 1) ilen) #f)
                            ((and (char=? (string-ref inner k) #\])
                                  (char=? (string-ref inner (+ k 1)) #\[))
                             k)
                            (else (scan (+ k 1) ilen)))))
                      (target (if split-pos (substring inner 0 split-pos) inner))
                      (desc (if split-pos
                              (substring inner (+ split-pos 2) (string-length inner))
                              target)))
                 (loop (+ j 2) (cons (cons (str-trim target) (str-trim desc)) acc))))
              (else (find-close (+ j 1)))))
          (loop (+ i 1) acc))))))

(def (make-bridge-record-vec id kind title summary source-path start-line end-line facets-alist)
  (vector
    (if (string? id) id "")
    (if (string? kind) kind "")
    (if (string? title) title "")
    (if (string? summary) summary "")
    (if (string? source-path) source-path "")
    (if (exact-integer? start-line) start-line 0)
    (if (exact-integer? end-line) end-line 0)
    (list->vector
      (map (lambda (kv)
             (vector (datum->str (car kv))
                     (datum->str (cdr kv))))
           facets-alist))))

(def (make-bridge-command-vec ok? summary updated-content target-path)
  (vector
    (if ok? #t #f)
    (if (string? summary) summary "")
    (if (string? updated-content) updated-content "")
    (if (string? target-path) target-path "")))
