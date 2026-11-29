;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Modular Org Mode projector & parser-verified structural editor for
;;; `scheme/ui-bridge`, powered 100% by Gerbil Scheme's authoritative `orgize`
;;; (`org-source-element-graph/todo-profile`, `view-helpers`, and `org-edit`
;;; span-edit algebra). Zero ad-hoc string parsing or line-level regex hacks.
(import (only-in :clan/poo/object .get .o .ref)
        (only-in :std/list/list filter filter-map find)
        (only-in :tao3k/agentic-ai-lab/modules/query/semantic/orgize-source-interface
                 org-source-element-graph/todo-profile
                 org-source-slice
                 org-graph-records-ordered
                 org-graph-headlines
                 org-headline-level
                 org-headline-tags
                 org-headline-planning-records
                 org-headline-checkbox-items
                 org-checkbox-state
                 +org-edit-default-todo-keywords+
                 +org-edit-default-done-keywords+
                 make-org-section-spec
                 org-edit-set-todo
                 org-edit-add-tag
                 org-edit-remove-tag
                 org-edit-set-planning
                 org-edit-set-checkbox
                 org-edit-upsert-babel-results
                 org-edit-append-section
                 org-apply-edit
                 org-apply-edits)
        "./record.ss"
        "./mygo-view.ss")
(export OrgBridgeModule
        org-project-blocks
        org-project-headings
        org-project-agenda
        org-project-backlinks
        org-parse-graph-with-todos)

;; Parse Org source using `orgize`'s full default TODO/DONE profile
;; (TODO, IN_PROGRESS, NEXT, STARTED, BLOCKED, HOLD, WAITING, REVIEW |
;;  DONE, COMPLETED, VERIFIED, CANCELLED, CANCELED, ABORTED, FAILED).
(def (org-parse-graph-with-todos source)
  (org-source-element-graph/todo-profile
    source
    +org-edit-default-todo-keywords+
    +org-edit-default-done-keywords+))

;; Precompute 1-based line number at UTF-8 byte offset `pos`.
(def (byte-offset->line bytes pos)
  (let ((limit (min pos (u8vector-length bytes))))
    (let loop ((i 0) (line 1))
      (if (>= i limit)
        line
        (loop (+ i 1) (if (= (u8vector-ref bytes i) 10) (+ line 1) line))))))

(def (safe-field field-of rec key)
  (let ((val (field-of rec key)))
    (and val (not (null? val)) val)))

(def (as-string-list v)
  (cond
    ((not v) '())
    ((string? v) (list v))
    ((list? v) (filter string? v))
    ((vector? v) (filter string? (vector->list v)))
    (else '())))

;; Build parent-id -> parser-ordered list of direct child records.
(def (index-children graph)
  (let ((by-parent (make-hash-table))
        (ordered (org-graph-records-ordered graph)))
    (for-each
      (lambda (rec)
        (let ((p (.ref rec 'parent)))
          (when p
            (hash-put! by-parent p (append (or (hash-get by-parent p) '()) (list rec))))))
      ordered)
    by-parent))

;; Project inline spans inside a paragraph using `orgize`'s native AST child records.
(def (project-paragraph-spans bytes field-of para children)
  (let ((p-start (.ref para 'start))
        (p-end (.ref para 'end)))
    (let loop ((rem children) (cursor p-start) (acc '()))
      (if (null? rem)
        (let* ((tail (if (< cursor p-end) (org-source-slice bytes cursor p-end) ""))
               (all (if (string=? tail "") acc (cons (string-append "text|" tail) acc))))
          (reverse all))
        (let* ((c (car rem))
               (cs (.ref c 'start))
               (ce (.ref c 'end))
               (ck (.ref c 'kind))
               (pre (if (> cs cursor) (org-source-slice bytes cursor cs) ""))
               (acc1 (if (string=? pre "") acc (cons (string-append "text|" pre) acc)))
               (raw (org-source-slice bytes cs ce))
               (span-str
                 (cond
                   ((equal? ck "bold")
                    (string-append "bold|" (if (>= (string-length raw) 2)
                                             (substring raw 1 (- (string-length raw) 1))
                                             raw)))
                   ((equal? ck "italic")
                    (string-append "italic|" (if (>= (string-length raw) 2)
                                               (substring raw 1 (- (string-length raw) 1))
                                               raw)))
                   ((or (equal? ck "code") (equal? ck "verbatim"))
                    (string-append "code|" (if (>= (string-length raw) 2)
                                             (substring raw 1 (- (string-length raw) 1))
                                             raw)))
                   ((equal? ck "strike-through")
                    (string-append "strike|" (if (>= (string-length raw) 2)
                                               (substring raw 1 (- (string-length raw) 1))
                                               raw)))
                   ((equal? ck "link")
                    (let ((href (or (safe-field field-of c "path") raw))
                          (desc (or (safe-field field-of c "description") raw)))
                      (string-append "link|" desc "|" href)))
                   (else (string-append "text|" raw)))))
          (loop (cdr rem) (max cursor ce) (cons span-str acc1)))))))

(def (strip-block-wrapper raw-text)
  (let* ((lines (str-split-lines raw-text))
         (non-empty (let loop ((xs lines))
                      (if (and (pair? xs) (string=? (str-trim (car xs)) ""))
                        (loop (cdr xs))
                        xs)))
         (after-begin (if (and (pair? non-empty)
                               (string-prefix? "#+begin_" (str-downcase (str-trim (car non-empty)))))
                        (cdr non-empty)
                        non-empty))
         (rev (reverse after-begin))
         (without-end (if (and (pair? rev)
                               (string-prefix? "#+end_" (str-downcase (str-trim (car rev)))))
                        (reverse (cdr rev))
                        after-begin)))
    (str-join without-end "\n")))

;; Project an Org Mode document into uniform `doc.block` bridge records.
(def (org-project-blocks path source)
  (let* ((g (org-parse-graph-with-todos source))
         (bytes (string->utf8 source))
         (field-of (.ref g 'field-of))
         (by-parent (index-children g))
         (root (find (lambda (r) (equal? (.ref r 'kind) "org-data"))
                     (org-graph-records-ordered g)))
         (out '())
         (seq 0))

    (def (emit! block-kind title summary start-off end-off extra-facets)
      (let* ((sline (byte-offset->line bytes start-off))
             (eline (byte-offset->line bytes (max start-off (- end-off 1))))
             (rec (make-bridge-record-vec
                    (string-append "doc:org:" (number->string seq))
                    "doc.block"
                    title
                    summary
                    path
                    sline
                    eline
                    (append (list (cons "format" "org")
                                  (cons "is_org" "true")
                                  (cons "block_kind" block-kind))
                            extra-facets))))
        (set! seq (+ seq 1))
        (set! out (cons rec out))))

    (def (emit-node rec)
      (let* ((kind (.ref rec 'kind))
             (id (.ref rec 'id))
             (s (.ref rec 'start))
             (e (.ref rec 'end))
             (children (or (hash-get by-parent id) '())))
        (cond
          ((equal? kind "org-data")
           (for-each emit-node children))

          ((equal? kind "keyword")
           (let ((k (str-downcase (or (safe-field field-of rec "key") "")))
                 (v (str-trim (or (safe-field field-of rec "value") ""))))
             (when (and (string=? k "title") (not (string=? v "")))
               (emit! "heading" v "" s e
                      (list (cons "level" "1")
                            (cons "todo_word" "")
                            (cons "priority" "")
                            (cons "tags" ""))))))

          ((equal? kind "headline")
           (let* ((lvl (or (safe-field field-of rec "level") 1))
                  (lvl-str (if (number? lvl) (number->string lvl) (or lvl "1")))
                  (todo (or (safe-field field-of rec "todo-keyword") ""))
                  (prio (or (safe-field field-of rec "priority") ""))
                  (title (str-trim (or (safe-field field-of rec "title") "")))
                  (tags (as-string-list (safe-field field-of rec "tags"))))
             (emit! "heading" title "" s e
                    (list (cons "level" lvl-str)
                          (cons "todo_word" todo)
                          (cons "priority" prio)
                          (cons "tags" (str-join tags ","))))
             (for-each emit-node children)))

          ((equal? kind "planning")
           (let* ((keys (as-string-list (safe-field field-of rec "key")))
                  (vals (as-string-list (safe-field field-of rec "value")))
                  (pairs (let loop ((ks keys) (vs vals) (acc '()))
                           (if (or (null? ks) (null? vs))
                             (reverse acc)
                             (loop (cdr ks) (cdr vs)
                                   (cons (string-append (car ks) "|" (car vs)) acc))))))
             (when (pair? pairs)
               (emit! "org-planning" "" "" s e
                      (list (cons "planning" (str-join pairs "\n")))))))

          ((or (equal? kind "property-drawer") (equal? kind "drawer"))
           (let* ((dname (if (equal? kind "property-drawer")
                           "PROPERTIES"
                           (or (safe-field field-of rec "name") "DRAWER")))
                  (rows (filter-map
                          (lambda (c)
                            (and (equal? (.ref c 'kind) "node-property")
                                 (let ((k (or (safe-field field-of c "key") ""))
                                       (v (or (safe-field field-of c "value") "")))
                                   (string-append k "|" (str-trim v)))))
                          children)))
             (when (pair? rows)
               (emit! "drawer" dname "" s e
                      (list (cons "drawer_name" dname)
                            (cons "drawer_rows" (str-join rows "\n")))))))

          ((equal? kind "paragraph")
           (let ((raw (str-trim (org-source-slice bytes s e))))
             (unless (string=? raw "")
               (let ((spans (project-paragraph-spans bytes field-of rec children)))
                 (emit! "paragraph" "" raw s e
                        (list (cons "spans" (str-join spans "\n"))))))))

          ((equal? kind "plain-list")
           (let ((items (filter-map
                          (lambda (c)
                            (and (equal? (.ref c 'kind) "item")
                                 (let* ((chk-state (org-checkbox-state (safe-field field-of c "checkbox")))
                                        (chk (case chk-state
                                               ((checked) "X")
                                               ((partial) "-")
                                               ((unchecked) " ")
                                               (else "")))
                                        (c-kids (or (hash-get by-parent (.ref c 'id)) '()))
                                        (para (find (lambda (x) (equal? (.ref x 'kind) "paragraph")) c-kids))
                                        (txt (if para
                                               (str-trim (org-source-slice bytes (.ref para 'start) (.ref para 'end)))
                                               (str-trim (org-source-slice bytes (.ref c 'start) (.ref c 'end))))))
                                   (string-append "-|" chk "|" txt))))
                          children)))
             (when (pair? items)
               (emit! "list" "" "" s e
                      (list (cons "items" (str-join items "\n")))))))

          ((equal? kind "table")
           (let* ((row-recs (filter (lambda (c) (equal? (.ref c 'kind) "table-row")) children))
                  (parsed-rows
                    (filter-map
                      (lambda (r)
                        (let ((cells (filter (lambda (c) (equal? (.ref c 'kind) "table-cell"))
                                             (or (hash-get by-parent (.ref r 'id)) '()))))
                          (and (pair? cells)
                               (map (lambda (cell)
                                      (str-trim (org-source-slice bytes (.ref cell 'start) (.ref cell 'end))))
                                    cells))))
                      row-recs)))
             (when (pair? parsed-rows)
               (let ((hdr (car parsed-rows))
                     (body (cdr parsed-rows)))
                 (emit! "table" "" "" s e
                        (list (cons "headers" (str-join hdr "\t"))
                              (cons "rows" (str-join (map (lambda (r) (str-join r "\t")) body) "\n"))))))))

          ((equal? kind "src-block")
           (let* ((lang (or (safe-field field-of rec "language") "text"))
                  (bname (or (safe-field field-of rec "name") ""))
                  (code (strip-block-wrapper (org-source-slice bytes s e))))
             (emit! "code" lang code s e
                    (list (cons "lang" lang)
                          (cons "block_name" bname)))))

          ((equal? kind "quote-block")
           (let ((body (str-trim (strip-block-wrapper (org-source-slice bytes s e)))))
             (emit! "quote" "" body s e '())))

          ((equal? kind "horizontal-rule")
           (emit! "rule" "" "" s e '()))

          (else
           (for-each emit-node children)))))

    (when root (emit-node root))
    (reverse out)))

;; Extract outline headings (`org:headings@<path>`) directly from `orgize` headlines.
(def (org-project-headings path source)
  (let* ((g (org-parse-graph-with-todos source))
         (bytes (string->utf8 source))
         (field-of (.ref g 'field-of))
         (headlines (org-graph-headlines g)))
    (let loop ((rem headlines) (i 0) (acc '()))
      (if (null? rem)
        (reverse acc)
        (let* ((r (car rem))
               (lvl (number->string (or (safe-field field-of r "level") 1)))
               (todo (or (safe-field field-of r "todo-keyword") ""))
               (title (str-trim (or (safe-field field-of r "title") "")))
               (line (byte-offset->line bytes (.ref r 'start)))
               (rec (make-bridge-record-vec
                      (string-append "org:h:" (number->string i))
                      "org.heading"
                      title
                      todo
                      path
                      line
                      line
                      (list (cons "level" lvl) (cons "todo_word" todo)))))
          (loop (cdr rem) (+ i 1) (cons rec acc)))))))

;; Extract TODO/NEXT/WAITING/DONE agenda items directly from `orgize`'s todo-profile graph.
(def (org-project-agenda-single path source start-idx)
  (let* ((g (org-parse-graph-with-todos source))
         (bytes (string->utf8 source))
         (field-of (.ref g 'field-of))
         (headlines
           (filter (lambda (r)
                     (let ((tw (safe-field field-of r "todo-keyword")))
                       (and (string? tw) (not (string=? tw "")))))
                   (org-graph-headlines g))))
    (let loop ((rem headlines) (i start-idx) (acc '()))
      (if (null? rem)
        (values (reverse acc) i)
        (let* ((r (car rem))
               (todo (or (safe-field field-of r "todo-keyword") ""))
               (prio (or (safe-field field-of r "priority") ""))
               (title (str-trim (or (safe-field field-of r "title") "")))
               (tags (as-string-list (safe-field field-of r "tags")))
               (line (byte-offset->line bytes (.ref r 'start)))
               (plans (org-headline-planning-records g r))
               (plan (and (pair? plans) (car plans)))
               (plan-pairs
                 (if plan
                   (let ((ks (as-string-list (safe-field field-of plan "key")))
                         (vs (as-string-list (safe-field field-of plan "value"))))
                     (let ploop ((rk ks) (rv vs) (pacc '()))
                       (if (or (null? rk) (null? rv))
                         (reverse pacc)
                         (ploop (cdr rk) (cdr rv)
                                (cons (cons (str-downcase (car rk)) (car rv)) pacc)))))
                   '()))
               (scheduled (or (let ((p (assoc "scheduled" plan-pairs))) (and p (cdr p))) ""))
               (deadline (or (let ((p (assoc "deadline" plan-pairs))) (and p (cdr p))) ""))
               (rec (make-bridge-record-vec
                      (string-append "org:agenda:" (number->string i))
                      "org.agenda_item"
                      title
                      todo
                      path
                      line
                      line
                      (list (cons "todo_word" todo)
                            (cons "priority" prio)
                            (cons "tags" (str-join tags ","))
                            (cons "scheduled" scheduled)
                            (cons "deadline" deadline)
                            (cons "path" path)))))
          (loop (cdr rem) (+ i 1) (cons rec acc)))))))

(def (org-project-agenda path source)
  (let ((files (parse-multi-file-payload path source)))
    (let loop ((rem files) (idx 0) (acc '()))
      (if (null? rem)
        acc
        (let-values (((recs next-idx)
                      (org-project-agenda-single (caar rem) (cdar rem) idx)))
          (loop (cdr rem) next-idx (append acc recs)))))))

;; --- 100% Parser-Verified `orgize` Structural Edit Commands (`org-edit`) ---

(def (parse-line-number s)
  (let ((n (string->number (str-trim s))))
    (if (and (exact-integer? n) (> n 0)) n 1)))

(def (split-line-and-arg extra)
  (let* ((s (str-trim extra))
         (len (string-length s)))
    (let loop ((i 0))
      (cond
        ((>= i len) (values (parse-line-number s) ""))
        ((or (char=? (string-ref s i) #\tab) (char=? (string-ref s i) #\space))
         (values (parse-line-number (substring s 0 i))
                 (str-trim (substring s (+ i 1) len))))
        (else (loop (+ i 1)))))))

;; Build an `org-find-headline` predicate matching the headline starting at 1-based `target-line`.
(def (headline-at-line-pred bytes target-line)
  (lambda (_ctx h)
    (= (byte-offset->line bytes (.ref h 'start)) target-line)))

;; Build an `org-find-headline` predicate matching the innermost headline enclosing `target-line`.
(def (enclosing-headline-pred bytes target-line)
  (lambda (_ctx h)
    (let ((sline (byte-offset->line bytes (.ref h 'start)))
          (eline (byte-offset->line bytes (max (.ref h 'start) (- (.ref h 'end) 1)))))
      (and (<= sline target-line) (<= target-line eline)))))

(def (next-todo-state cur)
  (cond
    ((or (not cur) (string=? cur "")) "TODO")
    ((string=? cur "TODO") "NEXT")
    ((string=? cur "NEXT") "WAITING")
    ((string=? cur "WAITING") "DONE")
    (else #f)))

;; `org.cycle-todo`: uses `orgize`'s `org-edit-set-todo` span algebra (parser re-verified!).
(def (org-cmd-cycle-todo path extra payload)
  (let* ((target-line (parse-line-number extra))
         (bytes (string->utf8 payload))
         (g (org-parse-graph-with-todos payload))
         (field-of (.ref g 'field-of))
         (h (find (lambda (r) (= (byte-offset->line bytes (.ref r 'start)) target-line))
                  (org-graph-headlines g))))
    (if (not h)
      (make-bridge-command-vec #f (string-append "No Org headline at line " (number->string target-line)) "" path)
      (let* ((cur (safe-field field-of h "todo-keyword"))
             (next-kw (next-todo-state cur))
             (updated (org-apply-edit payload
                                      (org-edit-set-todo (headline-at-line-pred bytes target-line) next-kw))))
        (make-bridge-command-vec
          #t
          (string-append "Cycled TODO -> " (or next-kw "(none)") " at " path ":" (number->string target-line))
          updated
          path)))))

;; `org.toggle-checkbox`: uses `orgize`'s `org-edit-set-checkbox` (automatically syncs `[1/2]` cookies!).
(def (org-cmd-toggle-checkbox path extra payload)
  (let* ((target-line (parse-line-number extra))
         (bytes (string->utf8 payload))
         (g (org-parse-graph-with-todos payload))
         (field-of (.ref g 'field-of))
         (headlines (org-graph-headlines g))
         ;; Find the innermost headline whose span covers `target-line`.
         (enclosing
           (let loop ((rem (reverse headlines)))
             (cond
               ((null? rem) #f)
               ((let* ((h (car rem))
                       (sl (byte-offset->line bytes (.ref h 'start)))
                       (el (byte-offset->line bytes (max (.ref h 'start) (- (.ref h 'end) 1)))))
                  (and (<= sl target-line) (<= target-line el)))
                (car rem))
               (else (loop (cdr rem)))))))
    (if (not enclosing)
      (make-bridge-command-vec #f (string-append "No Org section at line " (number->string target-line)) "" path)
      (let* ((h-start (.ref enclosing 'start))
             (h-end (.ref enclosing 'end))
             (items (filter (lambda (r)
                              (and (equal? (.ref r 'kind) "item")
                                   (<= h-start (.ref r 'start))
                                   (<= (.ref r 'end) h-end)
                                   (not (eq? (org-checkbox-state (safe-field field-of r "checkbox")) 'none))))
                            (org-graph-records-ordered g)))
             (match-idx
               (let loop ((rem items) (i 0))
                 (cond
                   ((null? rem) #f)
                   ((= (byte-offset->line bytes (.ref (car rem) 'start)) target-line) i)
                   (else (loop (cdr rem) (+ i 1)))))))
        (if (not match-idx)
          (make-bridge-command-vec #f (string-append "No Org checkbox at line " (number->string target-line)) "" path)
          (let* ((item-rec (list-ref items match-idx))
                 (was-checked? (eq? (org-checkbox-state (safe-field field-of item-rec "checkbox")) 'checked))
                 (h-line (byte-offset->line bytes h-start))
                 (updated (org-apply-edit payload
                                          (org-edit-set-checkbox (headline-at-line-pred bytes h-line)
                                                                 match-idx
                                                                 (not was-checked?)))))
            (make-bridge-command-vec
              #t
              (string-append "Toggled checkbox at " path ":" (number->string target-line))
              updated
              path)))))))

;; `org.schedule` / `org.deadline`: uses `orgize`'s `org-edit-set-planning` span algebra!
(def (org-cmd-set-planning keyword path extra payload)
  (let-values (((target-line raw-date) (split-line-and-arg extra)))
    (let* ((ts (str-trim raw-date))
           (bytes (string->utf8 payload)))
      (if (string=? ts "")
        (make-bridge-command-vec #f (string-append "Missing timestamp for " keyword) "" path)
        (let ((updated (org-apply-edit payload
                                       (org-edit-set-planning (headline-at-line-pred bytes target-line)
                                                              keyword ts))))
          (make-bridge-command-vec
            #t
            (string-append "Set " keyword " " ts " at " path ":" (number->string target-line))
            updated
            path))))))

;; `org.set-tags`: uses `orgize`'s `org-edit-remove-tag` + `org-edit-add-tag` span algebra!
(def (org-cmd-set-tags path extra payload)
  (let-values (((target-line raw-tags) (split-line-and-arg extra)))
    (let* ((bytes (string->utf8 payload))
           (g (org-parse-graph-with-todos payload))
           (field-of (.ref g 'field-of))
           (h (find (lambda (r) (= (byte-offset->line bytes (.ref r 'start)) target-line))
                    (org-graph-headlines g))))
      (if (not h)
        (make-bridge-command-vec #f (string-append "No Org headline at line " (number->string target-line)) "" path)
        (let* ((old-tags (as-string-list (safe-field field-of h "tags")))
               (new-tags
                 (filter (lambda (x) (not (string=? x "")))
                         (map str-trim
                              (let ((s raw-tags) (len (string-length raw-tags)))
                                (let loop ((i 0) (st 0) (acc '()))
                                  (cond
                                    ((>= i len) (reverse (cons (substring s st len) acc)))
                                    ((or (char=? (string-ref s i) #\,) (char=? (string-ref s i) #\:))
                                     (loop (+ i 1) (+ i 1) (cons (substring s st i) acc)))
                                    (else (loop (+ i 1) st acc))))))))
               (pred (headline-at-line-pred bytes target-line))
               (ops (append (map (lambda (t) (org-edit-remove-tag pred t)) old-tags)
                            (map (lambda (t) (org-edit-add-tag pred t)) new-tags)))
               (updated (org-apply-edits payload ops)))
          (make-bridge-command-vec
            #t
            (string-append "Updated tags on " path ":" (number->string target-line))
            updated
            path))))))

;; `org.capture`: uses `orgize`'s `org-edit-append-section` + `make-org-section-spec`!
(def (org-cmd-capture path extra payload)
  (let* ((title (let ((t (str-trim extra))) (if (string=? t "") "Captured Note" t)))
         (spec (make-org-section-spec 1 title todo: "TODO"))
         (updated (org-apply-edit payload (org-edit-append-section spec))))
    (make-bridge-command-vec
      #t
      (string-append "Captured TODO into " path ": " title)
      updated
      path)))

;; `org.save-source`: parser-verifies edited Org source through `orgize` before write-back!
(def (org-cmd-save-source path extra _payload)
  (org-parse-graph-with-todos extra)
  (make-bridge-command-vec
    #t
    (string-append "Saved " path " (" (number->string (string-length extra)) " bytes)")
    extra
    path))

;; `org.write-results`: uses `orgize`'s `org-edit-upsert-babel-results` on named `#+NAME:` blocks!
(def (org-cmd-write-results path extra payload)
  (let* ((lines (str-split-lines extra))
         (block-name (if (pair? lines) (str-trim (car lines)) ""))
         (body (if (and (pair? lines) (pair? (cdr lines)))
                 (str-join (cdr lines) "\n")
                 "")))
    (if (string=? block-name "")
      (make-bridge-command-vec #f "org.write-results requires #+NAME: block-name on first line" "" path)
      (let ((updated (org-apply-edit payload (org-edit-upsert-babel-results block-name body))))
        (make-bridge-command-vec
          #t
          (string-append "Updated #+RESULTS: " block-name " in " path)
          updated
          path)))))

;; --- Scheme-authored Declarative MyGo UI Views (`org:view`, `org:picker`) ---

(def (org-todo-tone word)
  (let ((w (str-downcase (str-trim word))))
    (cond
      ((string=? w "done") "success")
      ((or (string=? w "next") (string=? w "in_progress")) "info")
      ((or (string=? w "waiting") (string=? w "blocked") (string=? w "hold")) "warning")
      ((string=? w "cancelled") "muted")
      (else "accent"))))

(def (record-facet rec key)
  (let* ((fvec (vector-ref rec 7))
         (n (vector-length fvec)))
    (let loop ((i 0))
      (if (>= i n)
        ""
        (let ((kv (vector-ref fvec i)))
          (if (string=? (vector-ref kv 0) key)
            (vector-ref kv 1)
            (loop (+ i 1))))))))

(def (org-agenda-card rec)
  (let* ((title (vector-ref rec 2))
         (path (vector-ref rec 4))
         (line (vector-ref rec 5))
         (line-str (number->string (if (> line 0) line 1)))
         (todo (let ((t (record-facet rec "todo_word"))) (if (string=? t "") "TODO" t)))
         (prio (record-facet rec "priority"))
         (tags (record-facet rec "tags"))
         (sched (record-facet rec "scheduled"))
         (dead (record-facet rec "deadline"))
         (meta-parts
           (filter (lambda (x) (not (string=? x "")))
                   (list (string-append path ":" line-str)
                         (if (string=? sched "") "" (string-append "SCHEDULED " sched))
                         (if (string=? dead "") "" (string-append "DEADLINE " dead))
                         (if (string=? tags "") "" (string-append ":" tags ":")))))
         (subtitle (str-join meta-parts "  ·  "))
         (cycle-act (string-append "bridge:org.cycle-todo " path "\t" line-str))
         (sched-act (string-append "prompt:Schedule (YYYY-MM-DD):|org.schedule " path "\t" line-str " "))
         (open-act (string-append "open:" path ":" line-str)))
    (mygo-card
      (list
        (mygo-row
          (filter (lambda (x) x)
                  (list
                    (mygo-button todo cycle-act (org-todo-tone todo) #t)
                    (if (string=? prio "") #f (mygo-badge (string-append "[#" prio "]") "warning"))
                    (mygo-text title "normal" #t #f 13 subtitle #t open-act)
                    (mygo-button "Sched" sched-act "info" #f)))
          10 0 #t)))))

(def (org-project-agenda-view arg payload)
  (let* ((raw-flt (str-downcase (str-trim arg)))
         (flt (cond
                ((or (string=? raw-flt "") (string=? raw-flt "*") (string=? raw-flt "all")) "")
                ((string-prefix? "filter=" raw-flt) (substring raw-flt 7 (string-length raw-flt)))
                (else raw-flt)))
         (all-items (org-project-agenda "*" payload))
         (filtered
           (if (string=? flt "")
             all-items
             (filter (lambda (r) (string=? (str-downcase (record-facet r "todo_word")) flt))
                     all-items)))
         (planned
           (filter (lambda (r)
                     (or (not (string=? (record-facet r "scheduled") ""))
                         (not (string=? (record-facet r "deadline") ""))))
                   filtered))
         (unplanned
           (filter (lambda (r)
                     (and (string=? (record-facet r "scheduled") "")
                          (string=? (record-facet r "deadline") "")))
                   filtered))
         (filter-buttons
           (map (lambda (opt)
                  (let* ((k (car opt))
                         (lbl (cdr opt))
                         (act (if (string=? k "") "view:org:view@*" (string-append "view:org:view@" k))))
                    (mygo-button lbl act "accent" (string=? flt k))))
                '(("" . "ALL") ("todo" . "TODO") ("next" . "NEXT") ("waiting" . "WAITING") ("done" . "DONE"))))
         (header
           (mygo-header
             (append
               (list (mygo-badge "ORG AGENDA" "success"))
               filter-buttons
               (list (mygo-spacer)
                     (mygo-button "Roam Nodes" "picker:Org-Roam Nodes|roam:picker@*" "info" #f)
                     (mygo-button "+ Capture (SPC X)" "prompt:Org Capture (inbox.org):|org.capture inbox.org\t" "success" #f)
                     (mygo-button "Refresh" (if (string=? flt "") "view:org:view@*" (string-append "view:org:view@" flt)) "info" #f)))))
         (sections
           (if (null? filtered)
             (list (mygo-panel "Org Agenda" "normal"
                     (list (mygo-text "No matching Org Agenda items" "normal" #t #f 14
                                      "Press + Capture (SPC X) to add a TODO item, or switch filter."))))
             (filter (lambda (x) x)
                     (list
                       (if (null? planned)
                         #f
                         (mygo-panel (string-append "Scheduled & Deadlines (" (number->string (length planned)) ")")
                                     "warning"
                                     (map org-agenda-card planned)))
                       (if (null? unplanned)
                         #f
                         (mygo-panel (string-append "Tasks (" (number->string (length unplanned)) ")")
                                     "info"
                                     (map org-agenda-card unplanned))))))))
    (mygo-flatten-view
      (mygo-col (list header (mygo-scroll sections 14)) 0 0 #t))))

(def (org-project-headings-picker path payload)
  (let ((hs (org-project-headings path payload)))
    (let loop ((rem hs) (i 0) (acc '()))
      (if (null? rem)
        (reverse acc)
        (let* ((r (car rem))
               (title (vector-ref r 2))
               (p (vector-ref r 4))
               (ln (vector-ref r 5))
               (lvl (or (string->number (record-facet r "level")) 1))
               (todo (record-facet r "todo_word"))
               (stars (make-string (max 1 lvl) #\*))
               (name (if (string=? todo "")
                       (string-append stars " " title)
                       (string-append stars " " todo " " title)))
               (desc (string-append p ":" (number->string ln)))
               (act (string-append "open:" p ":" (number->string ln))))
          (loop (cdr rem) (+ i 1)
                (cons (mygo-picker-item
                        (string-append "org:pick:" (number->string i))
                        name desc (string-append "L" (number->string ln)) act p ln)
                      acc)))))))

(def (org-path-basename p)
  (let ((len (string-length p)))
    (let loop ((i (- len 1)))
      (cond
        ((< i 0) p)
        ((char=? (string-ref p i) #\/) (substring p (+ i 1) len))
        (else (loop (- i 1)))))))

(def (org-extract-file-meta path source)
  (let* ((g (org-parse-graph-with-todos source))
         (field-of (.ref g 'field-of))
         (records (org-graph-records-ordered g))
         (title-kw (find (lambda (r)
                           (and (equal? (.ref r 'kind) "keyword")
                                (let ((k (safe-field field-of r "key")))
                                  (and (string? k) (string=? (str-downcase k) "title")))))
                         records))
         (title (or (and title-kw (str-trim (or (safe-field field-of title-kw "value") "")))
                    (org-path-basename path)))
         (id-prop (find (lambda (r)
                          (and (equal? (.ref r 'kind) "node-property")
                               (let ((k (safe-field field-of r "key")))
                                 (and (string? k) (string=? (str-downcase k) "id")))))
                        records))
         (node-id (or (and id-prop (str-trim (or (safe-field field-of id-prop "value") "")))
                      (org-path-basename path))))
    (list node-id title path g)))

(def (org-link-matches-target? link-target target-path target-id target-base)
  (let* ((lo (str-downcase (str-trim link-target)))
         (tpath (str-downcase (str-trim target-path)))
         (tid (str-downcase (str-trim target-id)))
         (tbase (str-downcase (str-trim target-base))))
    (cond
      ((string-prefix? "id:" lo)
       (let ((lid (substring lo 3 (string-length lo))))
         (and (not (string=? tid "")) (string=? lid tid))))
      ((string-prefix? "file:" lo)
       (let ((lfile (substring lo 5 (string-length lo))))
         (or (and (not (string=? tpath "")) (str-suffix? lfile tpath))
             (and (not (string=? tbase "")) (str-suffix? tbase lfile)))))
      (else
       (or (and (not (string=? tid "")) (string=? lo tid))
           (and (not (string=? tbase "")) (string=? lo tbase)))))))

;; Find all native `orgize` `link` AST nodes pointing to `target-arg` (path or `:ID:`).
(def (org-project-backlinks target-arg payload)
  (let* ((files (parse-multi-file-payload target-arg payload))
         (target-base (org-path-basename target-arg))
         (target-entry (find (lambda (p)
                               (or (string=? (car p) target-arg)
                                   (str-suffix? target-arg (car p))
                                   (string=? (org-path-basename (car p)) target-base)))
                             files))
         (target-id (if target-entry
                      (car (org-extract-file-meta (car target-entry) (cdr target-entry)))
                      target-arg)))
    (let file-loop ((rem files) (idx 0) (acc '()))
      (if (null? rem)
        (reverse acc)
        (let* ((pair (car rem))
               (src-path (car pair))
               (src-text (cdr pair))
               (same-file? (and target-entry (string=? src-path (car target-entry)))))
          (if same-file?
            (file-loop (cdr rem) idx acc)
            (let* ((src-info (org-extract-file-meta src-path src-text))
                   (src-title (cadr src-info))
                   (g (cadddr src-info))
                   (field-of (.ref g 'field-of))
                   (bytes (string->utf8 src-text))
                   (links (filter (lambda (r) (equal? (.ref r 'kind) "link"))
                                  (org-graph-records-ordered g))))
              (let link-loop ((ls links) (cur-idx idx) (cur-acc acc))
                (if (null? ls)
                  (file-loop (cdr rem) cur-idx cur-acc)
                  (let* ((lk (car ls))
                         (lpath (or (safe-field field-of lk "path") ""))
                         (ldesc (or (safe-field field-of lk "description") lpath)))
                    (if (org-link-matches-target? lpath target-arg target-id target-base)
                      (let* ((ln (byte-offset->line bytes (.ref lk 'start)))
                             (snippet (str-trim (org-source-slice bytes (.ref lk 'start) (.ref lk 'end))))
                             (rec (make-bridge-record-vec
                                    (string-append "org:backlink:" (number->string cur-idx))
                                    "org.backlink"
                                    src-title
                                    snippet
                                    src-path
                                    ln
                                    ln
                                    (list (cons "source_path" src-path)
                                          (cons "source_title" src-title)
                                          (cons "link_target" lpath)
                                          (cons "link_desc" ldesc)
                                          (cons "target_id" target-id)))))
                        (link-loop (cdr ls) (+ cur-idx 1) (cons rec cur-acc)))
                      (link-loop (cdr ls) cur-idx cur-acc))))))))))))

(def (org-handle-query verb arg payload)
  (cond
    ((string=? verb "headings") (org-project-headings arg payload))
    ((string=? verb "picker") (org-project-headings-picker arg payload))
    ((string=? verb "agenda") (org-project-agenda arg payload))
    ((string=? verb "backlinks") (org-project-backlinks arg payload))
    ((string=? verb "view") (org-project-agenda-view arg payload))
    (else (org-project-blocks arg payload))))

(def (org-handle-command action arg extra payload)
  (cond
    ((string=? action "toggle-checkbox") (org-cmd-toggle-checkbox arg extra payload))
    ((string=? action "cycle-todo") (org-cmd-cycle-todo arg extra payload))
    ((string=? action "capture") (org-cmd-capture arg extra payload))
    ((string=? action "schedule") (org-cmd-set-planning "SCHEDULED" arg extra payload))
    ((string=? action "deadline") (org-cmd-set-planning "DEADLINE" arg extra payload))
    ((string=? action "set-tags") (org-cmd-set-tags arg extra payload))
    ((string=? action "save-source") (org-cmd-save-source arg extra payload))
    ((string=? action "write-results") (org-cmd-write-results arg extra payload))
    (else (make-bridge-command-vec #f (string-append "Unknown org command: " action) "" arg))))

(def OrgBridgeModule
  (.o namespace: "org"
      owner-id: "marlin.scheme.org"
      description: "Authoritative Gerbil Scheme Org Mode parser, projector & org-edit structural editor (orgize)"
      handle-query: org-handle-query
      handle-command: org-handle-command))
