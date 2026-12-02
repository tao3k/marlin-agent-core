;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Pure rooted-vector C-ABI projection over `agentic-ai-lab`'s
;;; `OrgContextSession.` (`ObligationGraph × DisclosureGraph` fused ASCENT
;;; progressive disclosure). Zero JSON over FFI, zero disk I/O, fail-closed.

(import (only-in :clan/poo/object .ref)
        (only-in :std/error exception->string)
        (only-in :tao3k/agentic-ai-lab/modules/graph-engine/obligation-graph
                 make-evidence-fact)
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
          '#() '#() '#() '#() '#() 0 diag #f ""))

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

;;; Solves a pure Org Context work-graph via `agentic-ai-lab`'s fused ASCENT
;;; `OrgContextSession.` (`ObligationGraph × DisclosureGraph`).
;;;
;;; Input 6-slot rooted vector:
;;;   #(entry-path entry-org-text evidence-vec focus-ids-vec case-signals-vec cut)
;;; Output 14-slot rooted vector:
;;;   #(version ok? entry-doc-digest frontier-mode governance-healthy?
;;;     discharged-vec unsatisfied-vec blocked-vec
;;;     triggered-facets-vec facet-instructions-vec
;;;     max-disclosure-depth rendered-progressive-org action-authorized?
;;;     projected-writeback-org)
(def (marlin-graph-engine-solve-org-context-vector input)
  (with-catch
   (lambda (exn)
     (error-org-context-vector (exception->string exn)))
   (lambda ()
     (unless (and (vector? input) (= (vector-length input) 6))
       (error "invalid OrgContextSession request vector (expected 6 slots)"))
     (let* ((entry-path (vector-ref input 0))
            (entry-org-text (vector-ref input 1))
            (evidence-vec (vector-ref input 2))
            (focus-ids-vec (vector-ref input 3))
            (signals-vec (vector-ref input 4))
            (cut (vector-ref input 5)))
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
                        case-signals: signals
                        cut: cut))
              (projected-res (org-context-session-project-frontier
                              session
                              proposer-role: 'observed-fact))
              (projected-org (if (and (.ref projected-res 'accepted?)
                                      (string? (.ref (.ref projected-res 'session) 'entry-org-text)))
                               (.ref (.ref projected-res 'session) 'entry-org-text)
                               entry-org-text))
              (wire (org-context-session->wire-alist session))
              (raw-instrs (alist-ref-default wire 'triggered-facet-instructions '()))
              (instr-vec
               (list->vector
                (map (lambda (pair)
                       (vector (car pair) (cadr pair)))
                     raw-instrs))))
         (vector +marlin-graph-engine-abi-version+
                 #t
                 (alist-ref-default wire 'entry-doc-digest "")
                 (alist-ref-default wire 'frontier-mode 'quiescent-fixed-point)
                 (alist-ref-default wire 'governance-healthy? #f)
                 (list->vector (alist-ref-default wire 'discharged-obligation-ids '()))
                 (list->vector (alist-ref-default wire 'unsatisfied-obligation-ids '()))
                 (list->vector (alist-ref-default wire 'blocked-obligation-ids '()))
                 (list->vector (alist-ref-default wire 'triggered-facets '()))
                 instr-vec
                 (alist-ref-default wire 'max-disclosure-depth 0)
                 (alist-ref-default wire 'rendered-progressive-org "")
                 (alist-ref-default wire 'action-authorized? #f)
                 projected-org))))))
