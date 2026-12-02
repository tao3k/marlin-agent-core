;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Pure rooted-vector C-ABI projection over `agentic-ai-lab`'s Stage 13
;;; `OrgContextSession.` (`ObligationGraph × DisclosureGraph` fused ASCENT
;;; Two-Zone progressive disclosure), native ISO GQL Org Element slicing,
;;; and bi-temporal (`valid-time × knowledge-time`) causal-cone assessment.
;;; Zero JSON over FFI, zero disk I/O, fail-closed.

(import (only-in :clan/poo/object .ref .slot? object?)
        (only-in :std/error exception->string)
        (only-in :tao3k/yuanxu/graph/types
                 yuanxu-graph-nodes
                 yuanxu-graph-edges)
        (only-in :tao3k/agentic-ai-lab/modules/ai-agentic-context/funs-org-elements-gql
                 agentic-ai-lab-ai-agentic-context-ready-task-slices)
        (only-in :tao3k/agentic-ai-lab/modules/graph-engine/obligation-graph
                 make-evidence-fact)
        (only-in :tao3k/agentic-ai-lab/modules/graph-engine/org-temporal-gql-context
                 make-org-bitemporal-mutation)
        (only-in :tao3k/agentic-ai-lab/modules/graph-engine/org-context-session
                 open-org-context-session
                 org-context-session-project-frontier
                 org-context-session->wire-alist)
        (only-in "./abi-vectors.ss"
                 +marlin-graph-engine-abi-version+
                 non-empty-string?))

(export marlin-graph-engine-solve-org-context-vector)

(def (error-org-context-vector (diag : :string))
  (vector +marlin-graph-engine-abi-version+
          #f "" 'error #f
          '#() '#() '#() '#() '#() 0 diag #f ""
          "" "" "" '#() 0 0 "" '#() '#(0 0) '#("" #t #t)
          '#(#() #() #())))

(def (decode-bitemporal-mutations-vector (mut-vec : :vector) (cut : :fixnum))
  (let loop ((i 0) (acc '()))
    (if (>= i (vector-length mut-vec))
      (reverse acc)
      (let ((row (vector-ref mut-vec i)))
        (cond
         ((non-empty-string? row)
          (loop (+ i 1)
                (cons (make-org-bitemporal-mutation
                       (string-append "mut:" (number->string i) ":" row)
                       row cut cut)
                      acc)))
         ((and (vector? row) (= (vector-length row) 4)
               (non-empty-string? (vector-ref row 0))
               (non-empty-string? (vector-ref row 1))
               (fixnum? (vector-ref row 2))
               (fixnum? (vector-ref row 3)))
          (loop (+ i 1)
                (cons (make-org-bitemporal-mutation
                       (vector-ref row 0)
                       (vector-ref row 1)
                       (vector-ref row 2)
                       (vector-ref row 3))
                      acc)))
         (else
          (error "invalid bitemporal mutation entry (expected subject-string or #(id subject vt kt))" row)))))))

(def (format-contract-advisory entry)
  (cond
   ((string? entry) entry)
   ((hash-table? entry)
    (let ((id (or (hash-get entry "id") (hash-get entry "assertion_id") "advisory"))
          (msg (or (hash-get entry "message") "")))
      (string-append id ": " msg)))
   (else "")))

(def (decode-evidence-vector (ev-vec : :vector) (cut : :fixnum))
  (let loop ((i 0) (acc '()))
    (if (>= i (vector-length ev-vec))
      (reverse acc)
      (let ((row (vector-ref ev-vec i)))
        (unless (and (vector? row) (= (vector-length row) 3)
                     (non-empty-string? (vector-ref row 0))
                     (string? (vector-ref row 1))
                     (symbol? (vector-ref row 2)))
          (error "invalid OrgContextSession evidence tuple (expected #(id payload origin-tier))" row))
        (loop (+ i 1)
              (cons (make-evidence-fact
                     (vector-ref row 0)
                     (vector-ref row 1)
                     cut: cut
                     origin-tier: (vector-ref row 2)
                     endorsed?: #t)
                    acc))))))

(def (decode-string-vector (vec : :vector) (label : :string))
  (let loop ((i 0) (acc '()))
    (if (>= i (vector-length vec))
      (reverse acc)
      (let ((el (vector-ref vec i)))
        (unless (non-empty-string? el)
          (error "invalid string element in OrgContextSession input vector" label el))
        (loop (+ i 1) (cons el acc))))))

(def (decode-symbol-vector (vec : :vector) (label : :string))
  (let loop ((i 0) (acc '()))
    (if (>= i (vector-length vec))
      (reverse acc)
      (let ((el (vector-ref vec i)))
        (cond
         ((symbol? el) (loop (+ i 1) (cons el acc)))
         ((non-empty-string? el) (loop (+ i 1) (cons (string->symbol el) acc)))
         (else (error "invalid symbol element in OrgContextSession input vector" label el)))))))

(def (alist-ref-default alist key default)
  (let ((pair (assq key alist)))
    (if pair (cdr pair) default)))

(def (format-omission-entry tbl)
  (if (hash-table? tbl)
    (let ((pid (or (hash-get tbl "property_id") ""))
          (depth (or (hash-get tbl "depth") 0))
          (bytes (or (hash-get tbl "omitted_bytes") 0))
          (reason (or (hash-get tbl "reason") "folded")))
      (string-append pid ":depth=" (number->string depth)
                     ":bytes=" (number->string bytes)
                     ":reason=" (if (symbol? reason) (symbol->string reason) reason)))
    ""))

(def (compute-org-gql-audit session)
  (with-catch
   (lambda (_) (values "" '() 0 0))
   (lambda ()
     (let* ((ccg (.ref session 'compiled-context-graph))
            (eg (.ref ccg 'org-element-graph))
            (g (.ref eg 'graph))
            (node-count (length (yuanxu-graph-nodes g)))
            (edge-count (length (yuanxu-graph-edges g)))
            (ready (agentic-ai-lab-ai-agentic-context-ready-task-slices eg))
            (gql-text (or (.ref ready 'gql) ""))
            (slice-ids (map (lambda (s)
                              (let ((pid (if (.slot? s 'propertyId) (.ref s 'propertyId) "")))
                                (if (non-empty-string? pid) pid (.ref s 'headlineIdentity))))
                            (.ref ready 'slices))))
       (values gql-text slice-ids node-count edge-count)))))

;;; Solves a pure Org Context work-graph via `agentic-ai-lab`'s Stage 13
;;; `OrgContextSession.` (`ObligationGraph × DisclosureGraph` Two-Zone Turn Packet
;;; with built-in always-on bi-temporal causal-cone assessment) and ISO GQL
;;; `ready-task-slices`.
;;;
;;; Input 6-slot, 8-slot, or 9-slot rooted vector:
;;;   #(entry-path entry-org-text evidence-vec focus-ids-vec case-signals-vec cut
;;;     [max-disclosed-bytes defeater-ids-vec [bitemporal-mutations-vec]])
;;; Output 25-slot rooted vector:
;;;   0..13:  version, ok?, entry-doc-digest, frontier-mode, governance-healthy?,
;;;           discharged-vec, unsatisfied-vec, blocked-vec, triggered-facets-vec,
;;;           facet-instructions-vec, max-disclosure-depth, rendered-progressive-org,
;;;           action-authorized?, projected-writeback-org
;;;   14..24: zone1-prefix-digest, zone1-prefix-text, zone2-frontier-text,
;;;           omission-summary-vec, compression-ratio-pct, budget-shed-count,
;;;           gql-query-text, gql-ready-slice-ids-vec,
;;;           #(org-node-count org-edge-count),
;;;           #(bitemporal-cone-digest cone-dirty? incomparable-or-unknown?),
;;;           #(root-invalidated-vec cascade-invalidated-vec contract-advisories-vec)
(def (marlin-graph-engine-solve-org-context-vector input)
  (with-catch
   (lambda (exn)
     (error-org-context-vector (exception->string exn)))
   (lambda ()
     (unless (and (vector? input) (or (= (vector-length input) 6)
                                      (= (vector-length input) 8)
                                      (= (vector-length input) 9)))
       (error "invalid OrgContextSession request vector (expected 6, 8, or 9 slots)"))
     (let* ((entry-path (vector-ref input 0))
            (entry-org-text (vector-ref input 1))
            (evidence-vec (vector-ref input 2))
            (focus-ids-vec (vector-ref input 3))
            (signals-vec (vector-ref input 4))
            (cut (vector-ref input 5))
            (max-bytes (if (and (>= (vector-length input) 8)
                                (fixnum? (vector-ref input 6))
                                (> (vector-ref input 6) 0))
                         (vector-ref input 6)
                         #f))
            (defeater-ids (if (and (>= (vector-length input) 8)
                                   (vector? (vector-ref input 7)))
                            (decode-string-vector (vector-ref input 7) "defeater-ids")
                            '()))
            (bitemp-muts (if (and (= (vector-length input) 9)
                                  (vector? (vector-ref input 8)))
                           (decode-bitemporal-mutations-vector (vector-ref input 8) cut)
                           '())))
       (unless (and (non-empty-string? entry-path)
                    (non-empty-string? entry-org-text)
                    (vector? evidence-vec)
                    (vector? focus-ids-vec)
                    (vector? signals-vec)
                    (fixnum? cut) (> cut 0))
         (error "invalid OrgContextSession request field types"))
       (let* ((evs (decode-evidence-vector evidence-vec cut))
              (focus-ids (decode-string-vector focus-ids-vec "focus-ids"))
              (signals (decode-symbol-vector signals-vec "case-signals"))
              (session (open-org-context-session
                        entry-path
                        source-resolver: (lambda (_p) entry-org-text)
                        evidence: evs
                        focus-property-ids: focus-ids
                        defeater-property-ids: defeater-ids
                        case-signals: signals
                        max-disclosed-bytes: max-bytes
                        bitemporal-mutations: bitemp-muts
                        cut: cut))
              (projected-res (org-context-session-project-frontier
                              session
                              proposer-role: 'observed-fact))
              (projected-session (if (.ref projected-res 'accepted?)
                                   (.ref projected-res 'session)
                                   session))
              (projected-org (if (and (.ref projected-res 'accepted?)
                                      (string? (.ref projected-session 'entry-org-text)))
                               (.ref projected-session 'entry-org-text)
                               entry-org-text))
              (wire (org-context-session->wire-alist session))
              (discharged (alist-ref-default wire 'discharged-obligation-ids '()))
              (raw-instrs (alist-ref-default wire 'triggered-facet-instructions '()))
              (instr-vec
               (list->vector
                (map (lambda (pair)
                       (vector (car pair) (cadr pair)))
                     raw-instrs)))
              (omission-vec
               (list->vector
                (map format-omission-entry
                     (alist-ref-default wire 'omission-receipt '()))))
              (comp-tbl (alist-ref-default wire 'compression-metrics #f))
              (comp-pct (if (and (hash-table? comp-tbl)
                                 (fixnum? (hash-get comp-tbl "compression_ratio_pct")))
                          (hash-get comp-tbl "compression_ratio_pct")
                          0))
              (budget-shed (alist-ref-default wire 'budget-shed-count 0))
              (zone1-digest (alist-ref-default wire 'zone1-prefix-digest ""))
              (zone1-text (alist-ref-default wire 'zone1-prefix-text ""))
              (zone2-text (alist-ref-default wire 'zone2-frontier-text ""))
              ((values gql-text ready-slices node-count edge-count)
               (compute-org-gql-audit projected-session))
              (cone-vec (vector (alist-ref-default wire 'bitemporal-cone-digest "")
                                (alist-ref-default wire 'cone-dirty? #t)
                                (alist-ref-default wire 'cone-incomparable-or-unknown? #t)))
              (stage16-vec
               (vector (list->vector (alist-ref-default wire 'bitemporal-root-invalidated-ids '()))
                       (list->vector (alist-ref-default wire 'bitemporal-cascade-invalidated-ids '()))
                       (list->vector (map format-contract-advisory
                                          (alist-ref-default wire 'contract-advisories '()))))))
         (vector +marlin-graph-engine-abi-version+
                 #t
                 (alist-ref-default wire 'entry-doc-digest "")
                 (alist-ref-default wire 'frontier-mode 'quiescent-fixed-point)
                 (alist-ref-default wire 'governance-healthy? #f)
                 (list->vector discharged)
                 (list->vector (alist-ref-default wire 'unsatisfied-obligation-ids '()))
                 (list->vector (alist-ref-default wire 'blocked-obligation-ids '()))
                 (list->vector (alist-ref-default wire 'triggered-facets '()))
                 instr-vec
                 (alist-ref-default wire 'max-disclosure-depth 0)
                 (alist-ref-default wire 'rendered-progressive-org "")
                 (alist-ref-default wire 'action-authorized? #f)
                 projected-org
                 zone1-digest
                 zone1-text
                 zone2-text
                 omission-vec
                 comp-pct
                 budget-shed
                 gql-text
                 (list->vector ready-slices)
                 (vector node-count edge-count)
                 cone-vec
                 stage16-vec))))))
