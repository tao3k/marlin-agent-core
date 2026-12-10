;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Native `orgize` AST parser & projection layer for `scheme/emacs/org-mode`
;;; (`org:parse`, `org:headings`, `org:agenda`, `org:backlinks`).
(import (only-in :clan/poo/object .ref)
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
                 +org-edit-default-done-keywords+)
        "../../ui-elements/bridge-record.ss")
(export org-parse-graph-with-todos
        byte-offset->line
        safe-field
        as-string-list
        org-project-blocks
        org-project-headings
        org-project-agenda
        org-project-backlinks)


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
         (records (org-graph-records-ordered g))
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
                            (cons "path" path)
                            (cons "task_id"
                                  (let ((tp (find (lambda (p)
                                                    (and (equal? (.ref p 'kind) "node-property")
                                                         (>= (.ref p 'start) (.ref r 'start))
                                                         (<= (.ref p 'end) (.ref r 'end))
                                                         (let ((k (safe-field field-of p "key")))
                                                           (and (string? k) (string=? (str-downcase k) "task_id")))))
                                                  records)))
                                    (if tp (str-trim (or (safe-field field-of tp "value") "")) "")))
                            (cons "worktree"
                                  (let ((wp (find (lambda (p)
                                                    (and (equal? (.ref p 'kind) "node-property")
                                                         (>= (.ref p 'start) (.ref r 'start))
                                                         (<= (.ref p 'end) (.ref r 'end))
                                                         (let ((k (safe-field field-of p "key")))
                                                           (and (string? k) (string=? (str-downcase k) "worktree")))))
                                                  records)))
                                    (if wp (str-trim (or (safe-field field-of wp "value") "")) "")))
                            (cons "task_status"
                                  (let ((sp (find (lambda (p)
                                                    (and (equal? (.ref p 'kind) "node-property")
                                                         (>= (.ref p 'start) (.ref r 'start))
                                                         (<= (.ref p 'end) (.ref r 'end))
                                                         (let ((k (safe-field field-of p "key")))
                                                           (and (string? k) (string=? (str-downcase k) "task_status")))))
                                                  records)))
                                    (if sp (str-trim (or (safe-field field-of sp "value") "")) "")))))))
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

