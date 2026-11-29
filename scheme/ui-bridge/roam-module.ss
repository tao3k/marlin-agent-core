;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Modular Org-Roam Backlinks & Node Graph (`roam` namespace) for
;;; `scheme/ui-bridge`, built directly on Gerbil `orgize` via
;;; `marlin-context-org-source-graph`. Zero Rust/Go parser duplication.
(import (only-in :clan/poo/object .get .o)
        (only-in :std/list/list filter find)
        (only-in :marlin-agent-core/context-system/org-source marlin-context-org-source-graph)
        "./record.ss")
(export RoamBridgeModule
        roam-project-nodes
        roam-project-backlinks)

(def (safe-field field-of rec key)
  (let ((val (field-of rec key)))
    (and val (not (null? val)) val)))

(def (path-basename p)
  (let ((len (string-length p)))
    (let loop ((i (- len 1)))
      (cond
        ((< i 0) p)
        ((char=? (string-ref p i) #\/) (substring p (+ i 1) len))
        (else (loop (- i 1)))))))

;; Extract `(node-id title file-path)` for one Org file using `orgize`.
(def (extract-file-node path source)
  (let* ((projected (marlin-context-org-source-graph source))
         (g (.get projected graph))
         (field-of (.get g field-of))
         (records (.get g records))
         (title-kw (find (lambda (r)
                           (and (equal? (.get r kind) "keyword")
                                (let ((k (safe-field field-of r "key")))
                                  (and (string? k) (string=? (str-downcase k) "title")))))
                         records))
         (title (or (and title-kw (safe-field field-of title-kw "value"))
                    (path-basename path)))
         (id-prop (find (lambda (r)
                          (and (equal? (.get r kind) "node-property")
                               (let ((k (safe-field field-of r "key")))
                                 (and (string? k) (string=? (str-downcase k) "id")))))
                        records))
         (node-id (or (and id-prop (safe-field field-of id-prop "value"))
                      (path-basename path))))
    (list node-id title path)))

(def (roam-project-nodes arg payload)
  (let ((files (parse-multi-file-payload arg payload)))
    (let loop ((rem files) (i 0) (acc '()))
      (if (null? rem)
        (reverse acc)
        (let* ((pair (car rem))
               (path (car pair))
               (src (cdr pair))
               (info (extract-file-node path src))
               (nid (car info))
               (title (cadr info))
               (rec (make-bridge-record-vec
                      (string-append "roam:node:" (number->string i))
                      "roam.node"
                      title
                      nid
                      path
                      1
                      1
                      (list (cons "node_id" nid)
                            (cons "path" path)
                            (cons "basename" (path-basename path))))))
          (loop (cdr rem) (+ i 1) (cons rec acc)))))))

(def (link-matches-target? link-target target-path target-id target-base)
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

;; Find all `.org` lines in the workspace bundle linking to `target-arg` (path or node id).
(def (roam-project-backlinks target-arg payload)
  (let* ((files (parse-multi-file-payload target-arg payload))
         (target-base (path-basename target-arg))
         (target-entry (find (lambda (p)
                               (or (string=? (car p) target-arg)
                                   (str-suffix? target-arg (car p))
                                   (string=? (path-basename (car p)) target-base)))
                             files))
         (target-id (if target-entry
                      (car (extract-file-node (car target-entry) (cdr target-entry)))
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
            (let* ((src-info (extract-file-node src-path src-text))
                   (src-title (cadr src-info))
                   (lines (str-split-lines src-text)))
              (let line-loop ((ls lines) (ln 1) (cur-idx idx) (cur-acc acc))
                (if (null? ls)
                  (file-loop (cdr rem) cur-idx cur-acc)
                  (let* ((line (car ls))
                         (links (extract-org-links-in-text line))
                         (matched (find (lambda (lk)
                                          (link-matches-target? (car lk) target-arg target-id target-base))
                                        links)))
                    (if matched
                      (let ((rec (make-bridge-record-vec
                                   (string-append "roam:backlink:" (number->string cur-idx))
                                   "roam.backlink"
                                   src-title
                                   (str-trim line)
                                   src-path
                                   ln
                                   ln
                                   (list (cons "source_path" src-path)
                                         (cons "source_title" src-title)
                                         (cons "link_target" (car matched))
                                         (cons "link_desc" (cdr matched))
                                         (cons "target_id" target-id)))))
                        (line-loop (cdr ls) (+ ln 1) (+ cur-idx 1) (cons rec cur-acc)))
                      (line-loop (cdr ls) (+ ln 1) cur-idx cur-acc))))))))))))

(def (roam-handle-query verb arg payload)
  (cond
    ((string=? verb "backlinks") (roam-project-backlinks arg payload))
    ((string=? verb "graph") (roam-project-nodes arg payload))
    (else (roam-project-nodes arg payload))))

(def RoamBridgeModule
  (.o namespace: "roam"
      owner-id: "marlin.scheme.roam"
      description: "Org-Roam node index and backlink graph powered by orgize"
      handle-query: roam-handle-query
      handle-command: #f))
