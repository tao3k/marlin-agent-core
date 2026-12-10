;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Fail-closed full-repository Scheme Architecture Guard (`scheme/t/scheme-arch-guard-test.ss`).
;;;
;;; Enforces across all `.ss` modules under `scheme/`:
;;; 1. Strict acyclic cross-subsystem and file-level `(import ...)` DAG.
;;; 2. Live `:gerbil-ascent` `ast-style` evaluation (`SCM-POO-001`, `SCM-POO-002`)
;;;    proving `StyleCostTuple = (0 0 0)` over the real Scheme codebase (zero regex).
;;; 3. 100% REUSE 3.3 SPDX license header coverage.
;;; 4. Ratcheting production file-size ceilings preventing new monolithic `.ss` bloat.
(import :std/test
        (only-in :std/list/list filter)
        (only-in :std/string/misc string-contains string-prefix? string-suffix?)
        (only-in :marlin-agent-core/ast-style/funcs
                 evaluate-coding-style-over-edb
                 compute-style-cost-tuple))
(export scheme-arch-guard-test)

(def (insert-string-sorted item sorted)
  (cond
    ((null? sorted) (list item))
    ((string<? item (car sorted)) (cons item sorted))
    (else (cons (car sorted) (insert-string-sorted item (cdr sorted))))))

(def (sort-strings items)
  (let loop ((rest items) (acc '()))
    (if (null? rest)
      acc
      (loop (cdr rest) (insert-string-sorted (car rest) acc)))))

(def +default-max-production-lines+ 650)

;;; Explicit ratcheting ceilings for legacy monoliths scheduled for Phase 2B
;;; (`search-dsl/*`, deferred while parallel work touches `search-dsl/prefilter.ss`).
;;; Phase 2A retired all 4 other monoliths (`policy/governance.ss`,
;;; `emacs/workspaces/funcs.ss`, `artifacts/funcs.ss`, `graph-engine/funcs.ss`).
;;; Values may only decrease as each module is decomposed.
(def +legacy-file-line-budgets+
  '(("search-dsl/evidence-chain.ss" . 1290)
    ("search-dsl/ascent-eval.ss"    . 750)))

(def (resolve-scheme-root)
  (cond
    ((file-exists? "init.ss") ".")
    ((file-exists? "scheme/init.ss") "scheme")
    (else (error "unable to locate scheme/ root directory"))))

(def (collect-ss-files root)
  (let walk ((dir root) (prefix ""))
    (let ((entries (sort-strings (directory-files dir))))
      (apply append
        (map (lambda (name)
               (if (string-prefix? "." name)
                 '()
                 (let* ((full (path-expand name dir))
                        (rel (if (string=? prefix "") name (string-append prefix "/" name))))
                   (cond
                     ((eq? (file-type full) 'directory)
                      (walk full rel))
                     ;; `manifest.ss` is regenerated on every build by Yuanxu `defbuild-script`.
                     ((string=? rel "manifest.ss")
                      '())
                     ((string-suffix? ".ss" name)
                      (list (cons rel full)))
                     (else '())))))
             entries)))))

(def (entry-shell-rel? rel)
  (string-suffix? "/entry.ss" rel))

(def (path-top-subsystem rel)
  (let ((idx (string-index rel #\/)))
    (cond
      ((not idx) rel)
      ((entry-shell-rel? rel) (string-append "bin:" rel))
      (else (substring rel 0 idx)))))

(def (path-basename rel)
  (let loop ((i (- (string-length rel) 1)))
    (cond
      ((< i 0) rel)
      ((char=? (string-ref rel i) #\/) (substring rel (+ i 1) (string-length rel)))
      (else (loop (- i 1))))))

(def (path-dirname rel)
  (let loop ((i (- (string-length rel) 1)))
    (cond
      ((< i 0) "")
      ((char=? (string-ref rel i) #\/) (substring rel 0 i))
      (else (loop (- i 1))))))

(def (split-slash s)
  (let loop ((start 0) (i 0) (acc '()))
    (cond
      ((= i (string-length s))
       (reverse (if (> i start) (cons (substring s start i) acc) acc)))
      ((char=? (string-ref s i) #\/)
       (loop (+ i 1) (+ i 1)
             (if (> i start) (cons (substring s start i) acc) acc)))
      (else (loop start (+ i 1) acc)))))

(def (normalize-rel-path base-dir target)
  (let* ((with-ext (if (string-suffix? ".ss" target) target (string-append target ".ss")))
         (parts (append (split-slash base-dir) (split-slash with-ext))))
    (let loop ((rest parts) (stack '()))
      (cond
        ((null? rest)
         (string-join (reverse stack) "/"))
        ((string=? (car rest) ".")
         (loop (cdr rest) stack))
        ((string=? (car rest) "..")
         (if (null? stack)
           #f
           (loop (cdr rest) (cdr stack))))
        (else (loop (cdr rest) (cons (car rest) stack)))))))

(def (production-rel? rel)
  (let ((top (path-top-subsystem rel)))
    (not (or (string=? top "t") (string=? top "bench")))))

(def (read-file-lines path)
  (call-with-input-file path
    (lambda (port)
      (let loop ((acc '()))
        (let ((line (read-line port)))
          (if (eof-object? line)
            (reverse acc)
            (loop (cons line acc))))))))

(def (read-top-level-forms path)
  (let* ((lines (read-file-lines path))
         (body (if (and (pair? lines) (string-prefix? "#!" (car lines)))
                 (string-join (cdr lines) "\n")
                 (string-join lines "\n"))))
    (call-with-input-string body
      (lambda (port)
        (let loop ((acc '()))
          (let ((form (read port)))
            (if (eof-object? form)
              (reverse acc)
              (loop (cons form acc)))))))))

(def (extract-import-targets spec rel)
  (cond
    ((string? spec)
     (if (or (string-prefix? "./" spec) (string-prefix? "../" spec))
       (let ((norm (normalize-rel-path (path-dirname rel) spec)))
         (if norm (list norm) '()))
       '()))
    ((symbol? spec)
     (let ((s (symbol->string spec)))
       (cond
         ((string-prefix? ":marlin-agent-core/" s)
          (list (string-append (substring s (string-length ":marlin-agent-core/") (string-length s)) ".ss")))
         ((string-prefix? ":tao3k/marlin-agent-core/" s)
          (list (string-append (substring s (string-length ":tao3k/marlin-agent-core/") (string-length s)) ".ss")))
         (else '()))))
    ((pair? spec)
     (let ((head (car spec)))
       (cond
         ((memq head '(only-in except-in rename-in prefix-in))
          (if (pair? (cdr spec))
            (extract-import-targets (cadr spec) rel)
            '()))
         ((memq head '(for-syntax for-template))
          (apply append (map (lambda (sub) (extract-import-targets sub rel)) (cdr spec))))
         ((eq? head 'group-in)
          (if (and (pair? (cdr spec)) (symbol? (cadr spec)))
            (let ((prefix (symbol->string (cadr spec))))
              (apply append
                (map (lambda (item)
                       (if (symbol? item)
                         (extract-import-targets
                           (string->symbol (string-append prefix "/" (symbol->string item)))
                           rel)
                         '()))
                     (cddr spec))))
            '()))
         (else '()))))
    (else '())))

(def (form-imports form rel)
  (if (and (pair? form) (eq? (car form) 'import))
    (apply append (map (lambda (spec) (extract-import-targets spec rel)) (cdr form)))
    '()))

(def (form-uses-pregexp? form)
  (cond
    ((symbol? form)
     (let ((s (symbol->string form)))
       (or (string=? s "pregexp")
           (string-prefix? "pregexp-" s)
           (string=? s ":std/pregexp")
           (string=? s ":std/text/pregexp"))))
    ((pair? form)
     (or (form-uses-pregexp? (car form))
         (form-uses-pregexp? (cdr form))))
    (else #f)))

(def (def-target-name form)
  (and (pair? form)
       (eq? (car form) '.def)
       (pair? (cdr form))
       (let ((head (cadr form)))
         (cond
           ((symbol? head) (symbol->string head))
           ((and (pair? head) (symbol? (car head))) (symbol->string (car head)))
           (else #f)))))

(def (find-graph-cycles adjacency)
  (let ((cycles '()))
    (for-each
      (lambda (start)
        (let ((visited (make-hash-table)))
          (let dfs ((node start) (path (list start)))
            (for-each
              (lambda (next)
                (cond
                  ((member next path)
                   (let* ((tail (member next (reverse path)))
                          (cycle (append tail (list next))))
                     (unless (member cycle cycles)
                       (set! cycles (cons cycle cycles)))))
                  ((not (hash-get visited next))
                   (hash-put! visited next #t)
                   (dfs next (cons next path)))))
              (sort-strings (or (hash-get adjacency node) '()))))))
      (sort-strings (hash-keys adjacency)))
    (reverse cycles)))

(def (add-edge! table src dst)
  (let ((cur (or (hash-get table src) '())))
    (unless (member dst cur)
      (hash-put! table src (cons dst cur)))))

(def (has-spdx-header? lines)
  (let loop ((rest lines) (n 0))
    (cond
      ((or (null? rest) (>= n 10)) #f)
      ((string-contains (car rest) "SPDX-License-Identifier") #t)
      (else (loop (cdr rest) (+ n 1))))))

(def (line-budget-for rel)
  (let ((entry (assoc rel +legacy-file-line-budgets+)))
    (if entry (cdr entry) +default-max-production-lines+)))

(def scheme-arch-guard-test
  (test-suite "Marlin Full-Repository Scheme Architecture Guard"

    (test-case "All scheme/**/*.ss files carry REUSE 3.3 SPDX headers"
      (let* ((root (resolve-scheme-root))
             (files (collect-ss-files root))
             (missing (filter (lambda (entry)
                                (not (has-spdx-header? (read-file-lines (cdr entry)))))
                              files)))
        (check (> (length files) 300) => #t)
        (check (map car missing) => '())))

    (test-case "Production scheme/ import graph has zero cross-subsystem and zero file-level cycles"
      (let* ((root (resolve-scheme-root))
             (files (filter (lambda (e) (production-rel? (car e))) (collect-ss-files root)))
             (known (make-hash-table))
             (file-adj (make-hash-table))
             (sub-adj (make-hash-table)))
        (for-each (lambda (e) (hash-put! known (car e) #t)) files)
        (let ((entry-importers '()))
          (for-each
            (lambda (entry)
              (let* ((rel (car entry))
                     (src-sub (path-top-subsystem rel))
                     (forms (read-top-level-forms (cdr entry))))
                (for-each
                  (lambda (form)
                    (for-each
                      (lambda (target)
                        (when (hash-get known target)
                          (when (entry-shell-rel? target)
                            (set! entry-importers (cons (cons rel target) entry-importers)))
                          (add-edge! file-adj rel target)
                          (let ((dst-sub (path-top-subsystem target)))
                            (unless (string=? src-sub dst-sub)
                              (add-edge! sub-adj src-sub dst-sub)))))
                      (form-imports form rel)))
                  forms)))
            files)
          (check entry-importers => '())
          (check (find-graph-cycles sub-adj) => '())
          (check (find-graph-cycles file-adj) => '()))))

    (test-case "Live :gerbil-ascent ast-style evaluation over all production scheme/ files proves cost (0 0 0)"
      (let* ((root (resolve-scheme-root))
             (files (filter (lambda (e) (production-rel? (car e))) (collect-ss-files root)))
             (file-rows '())
             (entity-rows '())
             (attr-rows '())
             (file-id 0)
             (ent-id 0))
        (for-each
          (lambda (entry)
            (set! file-id (+ file-id 1))
            (let* ((rel (car entry))
                   (base (path-basename rel))
                   (in-funcs? (string=? base "funcs.ss"))
                   (forms (read-top-level-forms (cdr entry))))
              (set! file-rows (cons (list file-id "scheme" rel) file-rows))
              (let loop ((rest forms) (idx 1))
                (unless (null? rest)
                  (let* ((form (car rest))
                         (def-name (def-target-name form)))
                    (when (and in-funcs? def-name)
                      (set! ent-id (+ ent-id 1))
                      (let ((eid (string-append "scm-poo-" (number->string ent-id))))
                        (set! entity-rows
                          (cons (list eid file-id "scheme" "item" "poo_def" def-name idx)
                                entity-rows))
                        (set! attr-rows (cons (list eid "in_funcs_ss" "true") attr-rows))))
                    (when (form-uses-pregexp? form)
                      (set! ent-id (+ ent-id 1))
                      (let ((eid (string-append "scm-rx-" (number->string ent-id))))
                        (set! entity-rows
                          (cons (list eid file-id "scheme" "item" "form" rel idx)
                                entity-rows))
                        (set! attr-rows (cons (list eid "uses_regex_over_ast" "true") attr-rows)))))
                  (loop (cdr rest) (+ idx 1))))))
          files)
        (let* ((edb (list (cons 'file (reverse file-rows))
                          (cons 'entity (reverse entity-rows))
                          (cons 'edge '())
                          (cons 'attr (reverse attr-rows))))
               (findings (evaluate-coding-style-over-edb edb))
               (cost (compute-style-cost-tuple findings)))
          (check findings => '())
          (check cost => '(0 0 0)))))

    (test-case "Production scheme/ files obey ratcheting line-count ceilings"
      (let* ((root (resolve-scheme-root))
             (files (filter (lambda (e) (production-rel? (car e))) (collect-ss-files root)))
             (over-budget
               (filter (lambda (entry)
                         (let* ((rel (car entry))
                                (n (length (read-file-lines (cdr entry))))
                                (limit (line-budget-for rel)))
                           (> n limit)))
                       files)))
        (check (map (lambda (e)
                      (list (car e) (length (read-file-lines (cdr e)))
                            'limit: (line-budget-for (car e))))
                    over-budget)
               => '())))

    (test-case "Production scheme/ modules never use legacy text-framed wire delimiters"
      (let* ((root (resolve-scheme-root))
             (files (filter (lambda (e) (production-rel? (car e))) (collect-ss-files root)))
             (offenders
               (filter (lambda (entry)
                         (let ((lines (read-file-lines (cdr entry))))
                           (let loop ((rem lines))
                             (cond
                               ((null? rem) #f)
                               ((string-contains (car rem) "<<<MARLIN-FILE:") #t)
                               (else (loop (cdr rem)))))))
                       files)))
        (check (map car offenders) => '())))))
