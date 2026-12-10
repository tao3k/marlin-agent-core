;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Single-source-of-truth Graph-KV routing, verbatim grounding, Open-EDB
;;; connected-component partitioning, bounded global-coupling fallback, and
;;; Arm 2-centric disposition policies.
;;;
;;; Design invariants:
;;; - Zero side effects, zero JSON serialization, zero regex extraction.
;;; - Pure POO values and fail-closed validation on all inputs.
;;; - Zero-JSON rooted Gambit heap vector projections (`marlin-graph-kv-project-*`)
;;;   for direct thin Rust `RootedSchemeObject` admission without duplicating
;;;   policy logic in `crates/marlin-agent-tooling`.

(import (only-in :clan/poo/object .cc .o .ref)
        (only-in :clan/poo/type Type. validate)
        (only-in :clan/poo/types/object-contract ObjectContract.)
        (only-in :std/string/misc string-contains))

(export select-difficulty-route
        verify-and-pull-raw
        extract-module-edges-from-edb
        partition-modules-by-edb-edges
        evaluate-global-fallback-trigger
        build-partitioned-audit-plan
        evaluate-epoch-compaction-action
        evaluate-campaign-disposition
        marlin-graph-kv-project-route-vector
        marlin-graph-kv-project-grounding-vector
        marlin-graph-kv-project-audit-plan-vector
        GraphKvRoutingPolicyContract
        GraphKvRoutingPolicy)

;; ===========================================================================
;; Shared pure helpers (fail-closed validation & canonical ordering)
;; ===========================================================================

(def (string-blank? s)
  (or (not (string? s))
      (let ((n (string-length s)))
        (let loop ((i 0))
          (cond ((>= i n) #t)
                ((char-whitespace? (string-ref s i)) (loop (+ i 1)))
                (else #f))))))

(def (require-non-blank-string val label)
  (when (string-blank? val)
    (error (string-append label " must be a non-blank string") val))
  val)

(def (insert-string-sorted item sorted)
  (cond
    ((null? sorted) (list item))
    ((string=? item (car sorted)) sorted)
    ((string<? item (car sorted)) (cons item sorted))
    (else (cons (car sorted) (insert-string-sorted item (cdr sorted))))))

(def (sort-unique-strings items)
  (let loop ((rest items) (acc '()))
    (if (null? rest)
      acc
      (loop (cdr rest) (insert-string-sorted (car rest) acc)))))

(def (insert-component-sorted comp sorted)
  (cond
    ((null? sorted) (list comp))
    ((string<? (car comp) (caar sorted)) (cons comp sorted))
    (else (cons (car sorted) (insert-component-sorted comp (cdr sorted))))))

(def (sort-components comps)
  (let loop ((rest comps) (acc '()))
    (if (null? rest)
      acc
      (loop (cdr rest) (insert-component-sorted (car rest) acc)))))

(def (scalar->sym v label)
  (cond ((symbol? v) v)
        ((and (string? v) (not (string-blank? v))) (string->symbol v))
        (else (error (string-append label " must be a symbol or non-blank string") v))))

(def (scalar->str v label)
  (cond ((and (string? v) (not (string-blank? v))) v)
        ((symbol? v) (symbol->string v))
        (else (error (string-append label " must be a non-blank string or symbol") v))))

(def (parse-edge-triple edge)
  (cond
    ((and (list? edge) (= (length edge) 3))
     (list (require-non-blank-string (car edge) "edge.from")
           (require-non-blank-string (scalar->str (cadr edge) "edge.rel") "edge.rel")
           (require-non-blank-string (caddr edge) "edge.to")))
    ((and (list? edge) (= (length edge) 2))
     (list (require-non-blank-string (car edge) "edge.from")
           "relates"
           (require-non-blank-string (cadr edge) "edge.to")))
    (else
     (error "edge must be (from rel to) or (from to)" edge))))

(def (parse-fact-entry entry label)
  (cond
    ((and (list? entry) (= (length entry) 2))
     (list (require-non-blank-string (car entry) (string-append label ".id"))
           (require-non-blank-string (cadr entry) (string-append label ".token"))
           #f))
    ((and (list? entry) (= (length entry) 3))
     (let ((span-id (caddr entry)))
       (when (and span-id (string-blank? span-id))
         (error (string-append label ".span-id must be #f or non-blank string") entry))
       (list (require-non-blank-string (car entry) (string-append label ".id"))
             (require-non-blank-string (cadr entry) (string-append label ".token"))
             span-id)))
    (else
     (error (string-append label " must be (id token) or (id token span-id)") entry))))

;; ===========================================================================
;; 1. Difficulty-Aware & Model-Trust Routing
;; ===========================================================================

(def (select-difficulty-route difficulty local-model-scope raw-evidence-available?)
  (unless (boolean? raw-evidence-available?)
    (error "raw-evidence-available? must be boolean" raw-evidence-available?))
  (unless (memq difficulty '(deterministic-check local-synthesis cross-module-reasoning))
    (error "unknown task difficulty" difficulty))
  (unless (memq local-model-scope '(full-verified restricted-verified-extraction disabled))
    (error "unknown local model scope" local-model-scope))
  (cond
    ((eq? difficulty 'deterministic-check)
     (.o route: 'deterministic-m1-bypass
         requires-verbatim-verification?: #f
         requires-raw-evidence?: #f
         allow-silent-drop?: #f
         rationale: "Deterministic check bypasses local and cloud LLMs completely."))
    ((not raw-evidence-available?)
     (error "raw-evidence-available? must be #t for synthesis, extraction, or cloud escalation"))
    ((or (eq? difficulty 'cross-module-reasoning)
         (eq? local-model-scope 'disabled))
     (.o route: 'direct-cloud-with-raw-evidence
         requires-verbatim-verification?: #f
         requires-raw-evidence?: #t
         allow-silent-drop?: #f
         rationale: "Route directly to frontier cloud with immutable raw evidence spans."))
    ((eq? local-model-scope 'restricted-verified-extraction)
     (.o route: 'restricted-source-verified-extraction
         requires-verbatim-verification?: #t
         requires-raw-evidence?: #t
         allow-silent-drop?: #f
         rationale: "Restricted local candidate extraction with verbatim check and raw-evidence escalation; silent fact dropping forbidden."))
    (else
     (.o route: 'local-verified-synthesis
         requires-verbatim-verification?: #t
         requires-raw-evidence?: #t
         allow-silent-drop?: #f
         rationale: "Local synthesis gated by deterministic verbatim critical-fact verification and raw-evidence escalation."))))

;; ===========================================================================
;; 2. Deterministic Verbatim Grounding & Immutable Raw-Evidence Pull Gate
;; ===========================================================================

(def (lookup-raw-span raw-spans span-id)
  (let ((entry (assoc span-id raw-spans)))
    (unless (and entry (not (string-blank? (cdr entry))))
      (error "missing immutable raw evidence span (fail-closed)" span-id))
    entry))

(def (render-escalation-prompt missing-crit missing-sec pulled-spans)
  (call-with-output-string
    (lambda (port)
      (display "GROUNDING_ESCALATION_WITH_RAW_EVIDENCE\n" port)
      (display "MISSING_CRITICAL_FACTS: " port)
      (display (if (null? missing-crit) "none" (string-join missing-crit ", ")) port)
      (newline port)
      (display "MISSING_SECONDARY_FACTS: " port)
      (display (if (null? missing-sec) "none" (string-join missing-sec ", ")) port)
      (newline port)
      (display "IMMUTABLE_RAW_EVIDENCE_SPANS:\n" port)
      (for-each
        (lambda (sp)
          (display "--- SPAN " port)
          (display (car sp) port)
          (display " ---\n" port)
          (display (cdr sp) port)
          (newline port))
        pulled-spans))))

(def (verify-and-pull-raw local-output critical-facts secondary-facts
                          secondary-recall-floor raw-spans requested-span-ids)
  (unless (string? local-output)
    (error "local-output must be a string" local-output))
  (unless (and (number? secondary-recall-floor)
               (>= secondary-recall-floor 0.0)
               (<= secondary-recall-floor 1.0))
    (error "secondary-recall-floor must be in [0.0, 1.0]" secondary-recall-floor))
  (let* ((crit-parsed (map (lambda (f) (parse-fact-entry f "critical-fact")) critical-facts))
         (sec-parsed (map (lambda (f) (parse-fact-entry f "secondary-fact")) secondary-facts))
         (req-ids (map (lambda (id) (require-non-blank-string id "requested-span-id"))
                       requested-span-ids))
         (crit-missing
          (let loop ((rest crit-parsed) (acc '()))
            (if (null? rest)
              (reverse acc)
              (let ((f (car rest)))
                (if (string-contains local-output (cadr f))
                  (loop (cdr rest) acc)
                  (loop (cdr rest) (cons f acc)))))))
         (sec-missing
          (let loop ((rest sec-parsed) (acc '()))
            (if (null? rest)
              (reverse acc)
              (let ((f (car rest)))
                (if (string-contains local-output (cadr f))
                  (loop (cdr rest) acc)
                  (loop (cdr rest) (cons f acc)))))))
         (crit-total (length crit-parsed))
         (crit-hit (- crit-total (length crit-missing)))
         (sec-total (length sec-parsed))
         (sec-hit (- sec-total (length sec-missing)))
         (sec-ratio (if (= sec-total 0) 1.0 (/ (exact->inexact sec-hit) (exact->inexact sec-total))))
         (missing-crit-ids (map car crit-missing))
         (missing-sec-ids (map car sec-missing))
         (accept? (and (null? missing-crit-ids)
                       (>= sec-ratio secondary-recall-floor)))
         (missing-span-ids
          (let loop ((rest (append crit-missing sec-missing)) (acc '()))
            (if (null? rest)
              acc
              (let ((sid (caddr (car rest))))
                (loop (cdr rest) (if sid (cons sid acc) acc))))))
         (pull-ids (sort-unique-strings (append req-ids missing-span-ids))))
    (if accept?
      (.o decision: 'accept-local
          critical-recalled: crit-hit
          critical-total: crit-total
          secondary-recalled: sec-hit
          secondary-total: sec-total
          secondary-recall-ratio: sec-ratio
          missing-critical-ids: '()
          missing-secondary-ids: missing-sec-ids
          pulled-spans: '()
          escalation-prompt: "")
      (begin
        (when (null? pull-ids)
          (error "grounding escalation requires at least one raw evidence span ID"))
        (let* ((pulled (map (lambda (sid) (lookup-raw-span raw-spans sid)) pull-ids))
               (prompt (render-escalation-prompt missing-crit-ids missing-sec-ids pulled)))
          (.o decision: 'escalate-with-raw-evidence
              critical-recalled: crit-hit
              critical-total: crit-total
              secondary-recalled: sec-hit
              secondary-total: sec-total
              secondary-recall-ratio: sec-ratio
              missing-critical-ids: missing-crit-ids
              missing-secondary-ids: missing-sec-ids
              pulled-spans: pulled
              escalation-prompt: prompt))))))

;; ===========================================================================
;; 3. Open-EDB Weak Connected-Component Partitioner & Global Fallback Policy
;; ===========================================================================

(def (extract-module-edges-from-edb entity-module-alist edge-rows)
  (let ((mod-of (make-hash-table))
        (seen (make-hash-table)))
    (for-each
      (lambda (pair)
        (hash-put! mod-of
                   (require-non-blank-string (car pair) "entity-id")
                   (require-non-blank-string (cdr pair) "module-id")))
      entity-module-alist)
    (let loop ((rest edge-rows) (acc '()))
      (if (null? rest)
        (reverse acc)
        (let* ((e (parse-edge-triple (car rest)))
               (src-mod (hash-get mod-of (car e)))
               (rel (cadr e))
               (dst-mod (hash-get mod-of (caddr e))))
          (if (and src-mod dst-mod (not (string=? src-mod dst-mod)))
            (let ((key (string-append src-mod "|" rel "|" dst-mod)))
              (if (hash-get seen key)
                (loop (cdr rest) acc)
                (begin
                  (hash-put! seen key #t)
                  (loop (cdr rest) (cons (list src-mod rel dst-mod) acc)))))
            (loop (cdr rest) acc)))))))

(def (partition-modules-by-edb-edges module-ids edges)
  (when (null? module-ids)
    (error "module-ids must be non-empty"))
  (let* ((sorted-mods (sort-unique-strings
                       (map (lambda (m) (require-non-blank-string m "module-id")) module-ids)))
         (parsed-edges (map parse-edge-triple edges))
         (mod-set (make-hash-table))
         (adj (make-hash-table))
         (visited (make-hash-table)))
    (for-each
      (lambda (m)
        (hash-put! mod-set m #t)
        (hash-put! adj m '()))
      sorted-mods)
    (for-each
      (lambda (e)
        (let ((a (car e))
              (b (caddr e)))
          (when (and (hash-get mod-set a)
                     (hash-get mod-set b)
                     (not (string=? a b)))
            (hash-put! adj a (cons b (hash-ref adj a)))
            (hash-put! adj b (cons a (hash-ref adj b))))))
      parsed-edges)
    (let loop ((rest sorted-mods) (comps '()))
      (if (null? rest)
        (sort-components comps)
        (let ((start (car rest)))
          (if (hash-get visited start)
            (loop (cdr rest) comps)
            (begin
              (hash-put! visited start #t)
              (let bfs ((queue (list start)) (comp '()))
                (if (null? queue)
                  (loop (cdr rest) (cons (sort-unique-strings comp) comps))
                  (let* ((cur (car queue))
                         (nbrs (hash-ref adj cur))
                         (next-q
                          (let add-nbrs ((ns nbrs) (q (cdr queue)))
                            (if (null? ns)
                              q
                              (let ((nb (car ns)))
                                (if (hash-get visited nb)
                                  (add-nbrs (cdr ns) q)
                                  (begin
                                    (hash-put! visited nb #t)
                                    (add-nbrs (cdr ns) (cons nb q)))))))))
                    (bfs next-q (cons cur comp))))))))))))

(def (evaluate-global-fallback-trigger policy audit-sequence suspect-modules total-components)
  (unless (and (integer? audit-sequence) (exact? audit-sequence) (> audit-sequence 0))
    (error "audit-sequence must be a positive exact integer" audit-sequence))
  (unless (and (integer? total-components) (exact? total-components) (>= total-components 0))
    (error "total-components must be a non-negative exact integer" total-components))
  (let* ((clean-suspects
          (sort-unique-strings
           (map (lambda (m) (require-non-blank-string m "suspect-module")) suspect-modules)))
         (policy-kind
          (cond
            ((eq? policy 'disabled) 'disabled)
            ((eq? policy 'on-suspect-unmodeled-edges) 'on-suspect-unmodeled-edges)
            ((and (pair? policy)
                  (memq (car policy) '(periodic periodic-or-suspect))
                  (integer? (cdr policy))
                  (exact? (cdr policy))
                  (> (cdr policy) 0))
             (car policy))
            (else
             (error "invalid global fallback policy" policy))))
         (every (if (pair? policy) (cdr policy) 0)))
    (cond
      ((eq? policy-kind 'disabled)
       (.o (trigger? := #f)
           (reason := 'disabled)
           audit-sequence
           (suspect-modules := clean-suspects)))
      ((<= total-components 1)
       (.o (trigger? := #f)
           (reason := 'already-single-component)
           audit-sequence
           (suspect-modules := clean-suspects)))
      (else
       (let* ((periodic-hit? (and (memq policy-kind '(periodic periodic-or-suspect))
                                  (= (modulo audit-sequence every) 0)))
              (suspect-hit? (and (memq policy-kind '(on-suspect-unmodeled-edges periodic-or-suspect))
                                 (pair? clean-suspects)))
              (reason
               (cond
                 ((and periodic-hit? suspect-hit?) 'periodic-and-suspect)
                 (periodic-hit? 'periodic-cadence)
                 (suspect-hit? 'suspect-unmodeled-edges)
                 (else 'not-triggered))))
         (.o (trigger? := (or periodic-hit? suspect-hit?))
             reason
             audit-sequence
             (suspect-modules := clean-suspects)))))))

(def (build-partitioned-audit-plan module-ids edges fallback-policy audit-sequence suspect-modules)
  (let* ((parsed-edges (map parse-edge-triple edges))
         (comp-lists (partition-modules-by-edb-edges module-ids parsed-edges))
         (comp-of (make-hash-table)))
    (let assign ((rest comp-lists) (idx 0))
      (unless (null? rest)
        (for-each (lambda (m) (hash-put! comp-of m idx)) (car rest))
        (assign (cdr rest) (+ idx 1))))
    (let* ((cross-dropped
            (let loop ((rest parsed-edges) (cnt 0))
              (if (null? rest)
                cnt
                (let* ((e (car rest))
                       (ca (hash-get comp-of (car e)))
                       (cb (hash-get comp-of (caddr e))))
                  (loop (cdr rest)
                        (if (and ca cb (not (= ca cb))) (+ cnt 1) cnt))))))
           (comp-objects
            (let build ((rest comp-lists) (idx 0) (acc '()))
              (if (null? rest)
                (reverse acc)
                (let* ((mods (car rest))
                       (internal
                        (let filt ((es parsed-edges) (kept '()))
                          (if (null? es)
                            (reverse kept)
                            (let* ((e (car es))
                                   (ca (hash-get comp-of (car e)))
                                   (cb (hash-get comp-of (caddr e))))
                              (if (and ca cb (= ca idx) (= cb idx))
                                (filt (cdr es) (cons e kept))
                                (filt (cdr es) kept)))))))
                  (build (cdr rest)
                         (+ idx 1)
                         (cons (.o component-index: idx
                                   module-ids: mods
                                   internal-edges: internal)
                               acc))))))
           (singletons
            (let count-s ((rest comp-lists) (n 0))
              (if (null? rest)
                n
                (count-s (cdr rest) (if (= (length (car rest)) 1) (+ n 1) n)))))
           (fallback (evaluate-global-fallback-trigger
                      fallback-policy audit-sequence suspect-modules (length comp-objects))))
      (.o (components := comp-objects)
          (component-count := (length comp-objects))
          (cross-component-edges-dropped := cross-dropped)
          (isolated-singletons := singletons)
          fallback))))

;; ===========================================================================
;; 4. Epoch Compaction Policy & Arm 2 Campaign Disposition
;; ===========================================================================

(def (evaluate-epoch-compaction-action pending-deltas optimal-r-star)
  (unless (and (integer? pending-deltas) (exact? pending-deltas) (>= pending-deltas 0))
    (error "pending-deltas must be a non-negative exact integer" pending-deltas))
  (unless (and (integer? optimal-r-star) (exact? optimal-r-star) (> optimal-r-star 0))
    (error "optimal-r-star must be a positive exact integer" optimal-r-star))
  (.o (action := (if (>= pending-deltas optimal-r-star) 'compact-epoch 'append-delta-tail))
      pending-deltas
      optimal-r-star))

(def (evaluate-campaign-disposition
      infra-checks-ok?: infra-ok?
      critical-recalled: crit-hit
      critical-total: crit-total
      secondary-recalled: sec-hit
      secondary-total: sec-total
      secondary-floor: (sec-floor 0.90)
      known-defects-detected: def-hit
      known-defects-total: def-total
      decoy-false-positives: decoy-fp
      max-decoy-false-positives: (max-fp 0)
      hybrid-cloud-usd: cloud-usd
      hybrid-local-gpu-hours: gpu-hours
      arm2-baseline-usd: arm2-usd
      hybrid-wall-ms: hybrid-wall-ms
      arm2-wall-ms: arm2-wall-ms
      local-gpu-rate-usd-per-hr: (gpu-rate 0.50)
      max-wall-ms-budget: (max-wall-ms #f))
  (unless (and (> arm2-usd 0.0) (> arm2-wall-ms 0.0) (>= gpu-hours 0.0) (>= gpu-rate 0.0))
    (error "baseline cost/wall must be positive and GPU hours/rate non-negative"))
  (let* ((sec-ratio (if (= sec-total 0) 1.0 (/ (exact->inexact sec-hit) (exact->inexact sec-total))))
         (quality-ok? (and (= crit-hit crit-total)
                           (>= sec-ratio sec-floor)
                           (= def-hit def-total)
                           (<= decoy-fp max-fp)))
         (hybrid-total-usd (+ cloud-usd (* gpu-hours gpu-rate)))
         (cost-delta-pct (* 100.0 (/ (- hybrid-total-usd arm2-usd) arm2-usd)))
         (latency-delta-pct (* 100.0 (/ (- hybrid-wall-ms arm2-wall-ms) arm2-wall-ms)))
         (break-even-rate (if (> gpu-hours 0.0)
                            (/ (- arm2-usd cloud-usd) gpu-hours)
                            #f))
         (disposition
          (cond
            ((not infra-ok?) 'reject-infra-gate)
            ((not quality-ok?) 'reject-quality-gate)
            ((and max-wall-ms (> hybrid-wall-ms max-wall-ms)) 'defer-latency-budget)
            ((> hybrid-total-usd arm2-usd) 'prefer-cloud-arm2-at-rate)
            (else 'adopt-within-envelope))))
    (.o disposition
        (infra-checks-ok? := infra-ok?)
        (quality-gate-passed? := quality-ok?)
        (secondary-recall-ratio := sec-ratio)
        hybrid-total-usd
        (cost-delta-pct-vs-arm2 := cost-delta-pct)
        (latency-delta-pct-vs-arm2 := latency-delta-pct)
        (break-even-usd-per-gpu-hr := break-even-rate))))

;; ===========================================================================
;; 5. Zero-JSON Rooted Gambit Heap Vector Projections (Scheme -> Rust C-ABI)
;; ===========================================================================

(def (marlin-graph-kv-project-route-vector req-vec)
  (unless (and (vector? req-vec) (= (vector-length req-vec) 3))
    (error "route projection request must be #(difficulty local-scope raw-available?)" req-vec))
  (let ((res (select-difficulty-route
              (scalar->sym (vector-ref req-vec 0) "difficulty")
              (scalar->sym (vector-ref req-vec 1) "local-scope")
              (vector-ref req-vec 2))))
    (vector 1
            (.ref res 'route)
            (.ref res 'requires-verbatim-verification?)
            (.ref res 'requires-raw-evidence?)
            (.ref res 'allow-silent-drop?)
            (.ref res 'rationale))))

(def (decode-fact-vector-entries vec label)
  (unless (vector? vec)
    (error (string-append label " must be a vector") vec))
  (map (lambda (slot)
         (unless (and (vector? slot) (or (= (vector-length slot) 2) (= (vector-length slot) 3)))
           (error (string-append label " entry must be a 2-or-3-slot vector") slot))
         (if (= (vector-length slot) 2)
           (list (vector-ref slot 0) (vector-ref slot 1))
           (list (vector-ref slot 0) (vector-ref slot 1) (vector-ref slot 2))))
       (vector->list vec)))

(def (marlin-graph-kv-project-grounding-vector req-vec)
  (unless (and (vector? req-vec) (= (vector-length req-vec) 6))
    (error "grounding projection request must be a 6-slot vector" req-vec))
  (let* ((local-output (vector-ref req-vec 0))
         (crit-facts (decode-fact-vector-entries (vector-ref req-vec 1) "critical-facts"))
         (sec-facts (decode-fact-vector-entries (vector-ref req-vec 2) "secondary-facts"))
         (floor-milli (vector-ref req-vec 3))
         (raw-spans-vec (vector-ref req-vec 4))
         (req-ids-vec (vector-ref req-vec 5)))
    (unless (and (integer? floor-milli) (exact? floor-milli) (>= floor-milli 0) (<= floor-milli 1000))
      (error "secondary-floor-milli must be exact integer in [0, 1000]" floor-milli))
    (let* ((raw-spans
            (map (lambda (sp)
                   (unless (and (vector? sp) (= (vector-length sp) 2))
                     (error "raw span must be #(span-id text)" sp))
                   (cons (vector-ref sp 0) (vector-ref sp 1)))
                 (vector->list raw-spans-vec)))
           (req-ids (vector->list req-ids-vec))
           (res (verify-and-pull-raw
                 local-output crit-facts sec-facts
                 (/ (exact->inexact floor-milli) 1000.0)
                 raw-spans req-ids)))
      (vector 1
              (.ref res 'decision)
              (.ref res 'critical-recalled)
              (.ref res 'critical-total)
              (.ref res 'secondary-recalled)
              (.ref res 'secondary-total)
              (list->vector (.ref res 'missing-critical-ids))
              (list->vector (.ref res 'missing-secondary-ids))
              (list->vector (map (lambda (sp) (vector (car sp) (cdr sp))) (.ref res 'pulled-spans)))
              (.ref res 'escalation-prompt)))))

(def (marlin-graph-kv-project-audit-plan-vector req-vec)
  (unless (and (vector? req-vec) (= (vector-length req-vec) 6))
    (error "audit-plan projection request must be a 6-slot vector" req-vec))
  (let* ((mod-ids (vector->list (vector-ref req-vec 0)))
         (edges (map (lambda (ev)
                       (unless (and (vector? ev) (= (vector-length ev) 3))
                         (error "edge entry must be #(from rel to)" ev))
                       (list (vector-ref ev 0) (vector-ref ev 1) (vector-ref ev 2)))
                     (vector->list (vector-ref req-vec 1))))
         (pol-sym (scalar->sym (vector-ref req-vec 2) "fallback-policy"))
         (pol-every (vector-ref req-vec 3))
         (audit-seq (vector-ref req-vec 4))
         (suspects (vector->list (vector-ref req-vec 5)))
         (policy
          (cond
            ((eq? pol-sym 'disabled) 'disabled)
            ((eq? pol-sym 'on-suspect-unmodeled-edges) 'on-suspect-unmodeled-edges)
            ((memq pol-sym '(periodic periodic-or-suspect)) (cons pol-sym pol-every))
            (else (error "unknown fallback-policy symbol" pol-sym))))
         (plan (build-partitioned-audit-plan mod-ids edges policy audit-seq suspects))
         (fb (.ref plan 'fallback)))
    (vector 1
            (.ref plan 'component-count)
            (list->vector
             (map (lambda (c)
                    (vector (.ref c 'component-index)
                            (list->vector (.ref c 'module-ids))
                            (list->vector
                             (map (lambda (e) (vector (car e) (cadr e) (caddr e)))
                                  (.ref c 'internal-edges)))))
                  (.ref plan 'components)))
            (.ref fb 'trigger?)
            (.ref fb 'reason)
            (.ref plan 'cross-component-edges-dropped))))

;; ===========================================================================
;; 6. Contract-Validated POO Policy Bundle
;; ===========================================================================

(def GraphKvRoutingProc (.cc Type. '.element? procedure?))

(def GraphKvRoutingPolicyContract
  (.cc ObjectContract.
       responsibilities: (.o select-difficulty-route: GraphKvRoutingProc
                             verify-and-pull-raw: GraphKvRoutingProc
                             extract-module-edges-from-edb: GraphKvRoutingProc
                             partition-modules-by-edb-edges: GraphKvRoutingProc
                             evaluate-global-fallback-trigger: GraphKvRoutingProc
                             build-partitioned-audit-plan: GraphKvRoutingProc
                             evaluate-epoch-compaction-action: GraphKvRoutingProc
                             evaluate-campaign-disposition: GraphKvRoutingProc
                             project-route-vector: GraphKvRoutingProc
                             project-grounding-vector: GraphKvRoutingProc
                             project-audit-plan-vector: GraphKvRoutingProc)))

(def GraphKvRoutingPolicy
  (validate GraphKvRoutingPolicyContract
            (.o select-difficulty-route
                verify-and-pull-raw
                extract-module-edges-from-edb
                partition-modules-by-edb-edges
                evaluate-global-fallback-trigger
                build-partitioned-audit-plan
                evaluate-epoch-compaction-action
                evaluate-campaign-disposition
                (project-route-vector := marlin-graph-kv-project-route-vector)
                (project-grounding-vector := marlin-graph-kv-project-grounding-vector)
                (project-audit-plan-vector := marlin-graph-kv-project-audit-plan-vector))))
