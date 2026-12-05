;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Pure rooted-vector C-ABI projection over `agentic-ai-lab`'s Stage 13
;;; `OrgContextSession.` (`ObligationGraph × DisclosureGraph` fused ASCENT
;;; Two-Zone progressive disclosure), native ISO GQL Org Element slicing,
;;; bi-temporal (`valid-time × knowledge-time`) causal-cone assessment, and
;;; `agentic-ai-lab`'s Evidence-Chain Frontier Reconciliation Library.
;;;
;;; Zero JSON over FFI vector shape, zero disk I/O, fail-closed, ZERO extra
;;; Rust FFI structs — Rust stays a thin projection frame over Scheme!

(import (only-in :clan/poo/object .o .ref .slot? object?)
        (only-in :std/encoding/json string->json JSONReadOptions)
        (only-in :std/error exception->string)
        (only-in :tao3k/yuanxu/graph/types
                 yuanxu-graph-nodes
                 yuanxu-graph-node-payload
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
        (only-in :tao3k/agentic-ai-lab/modules/evidence-assessment/evidence-chain-frontier
                 EvidenceChainFrontierPolicy.
                 make-evidence-chain-entry
                 make-evidence-chain-subject-state
                 reconcile-evidence-chain-frontier)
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

(def (string-starts-with? (s : :string) (prefix : :string)) => :boolean
  (let ((slen (string-length s))
        (plen (string-length prefix)))
    (if (and (>= slen plen)
             (string=? (substring s 0 plen) prefix))
      #t
      #f)))

(def (string-has-substring? (hay : :string) (needle : :string)) => :boolean
  (let ((hlen (string-length hay))
        (nlen (string-length needle)))
    (if (cond
         ((= nlen 0) #t)
         ((> nlen hlen) #f)
         (else
          (let loop ((i 0))
            (cond
             ((> (+ i nlen) hlen) #f)
             ((string=? (substring hay i (+ i nlen)) needle) #t)
             (else (loop (+ i 1)))))))
      #t
      #f)))

(def (json-obj-ref obj (key : :string))
  (if (hash-table? obj) (hash-get obj key) #f))

(def (json-list-or-empty v) => :list
  (cond
   ((list? v) v)
   ((vector? v) (vector->list v))
   (else '())))

(def (json-truthy? v) => :boolean
  (if (eq? v #t) #t #f))

(def (receipt-has-host-os-build-constraint? (traces : :list)) => :boolean
  (if (let loop ((xs traces))
        (if (null? xs)
          #f
          (let ((e (car xs)))
            (if (and (hash-table? e) (not (json-truthy? (json-obj-ref e "passed"))))
              (let ((fields (list (json-obj-ref e "outputExcerpt")
                                  (json-obj-ref e "diagnostic")
                                  (json-obj-ref e "error"))))
                (if (let floop ((fs fields))
                      (if (null? fs)
                        #f
                        (let ((txt (car fs)))
                          (if (and (string? txt)
                                   (or (string-has-substring? txt "build constraints exclude")
                                       (string-has-substring? txt "no buildable Go source files")
                                       (string-has-substring? txt "only supported on linux")))
                            #t
                            (floop (cdr fs))))))
                  #t
                  (loop (cdr xs))))
              (loop (cdr xs))))))
    #t
    #f))

;;; Pure Scheme tool-receipt -> (evidence-facts, dynamic-case-signals) projector.
;;; Consumes compact `ev:tool-receipt-json:*` JSON envelopes forwarded by Rust
;;; and derives all `observed-fact` Org evidence IDs and dynamic facet signals
;;; without hardcoding stage/evidence/signal policy in Rust!
(def (project-embedded-tool-receipts (ev-vec : :vector) (cut : :fixnum))
  (let ((ev-map (make-hash-table))
        (ev-order '())
        (sigs '()))
    (def (record-ev! (id : :string) (payload : :string))
      (unless (hash-key? ev-map id)
        (hash-put! ev-map id payload)
        (set! ev-order (cons id ev-order))))
    (def (record-sig! (sig : :symbol))
      (unless (memq sig sigs)
        (set! sigs (cons sig sigs))))
    (let loop ((i 0))
      (when (< i (vector-length ev-vec))
        (let ((row (vector-ref ev-vec i)))
          (when (and (vector? row)
                     (>= (vector-length row) 3)
                     (string? (vector-ref row 0))
                     (string-starts-with? (vector-ref row 0) "ev:tool-receipt-json:")
                     (non-empty-string? (vector-ref row 1))
                     (eq? (vector-ref row 2) 'observed-fact))
            (let* ((env (string->json (vector-ref row 1)
                                      (JSONReadOptions object-as-hash: #t)))
                   (tool (json-obj-ref env "tool"))
                   (completed? (json-truthy? (json-obj-ref env "completed")))
                   (resp (json-obj-ref env "response")))
              (when (and completed? (string? tool))
                (cond
                 ((string=? tool "workspace_search")
                  (record-ev! "ev:source-discovery-ok" "workspace_search completed"))
                 ((hash-table? resp)
                  (let* ((dcr (json-obj-ref resp "deConfigResolution"))
                         (act-mode (json-obj-ref dcr "activationMode"))
                         (turn1-discovery? (and (string? act-mode)
                                                (string=? act-mode "ai-on-demand-discovery")))
                         (de-proj (json-obj-ref resp "deMonitoringProjection"))
                         (en-mods (json-list-or-empty (json-obj-ref de-proj "enabledModules")))
                         (dag (json-obj-ref resp "dynamicDagEvaluation"))
                         (dag-waves (json-list-or-empty (json-obj-ref dag "funflowWaves")))
                         (qnt (json-obj-ref resp "formalOverlayExecution"))
                         (sem-gate (json-obj-ref resp "formalOverlaySemanticGate"))
                         (qnt-gate (and (hash-table? sem-gate) (json-obj-ref sem-gate "quint")))
                         (lean-gate (and (hash-table? sem-gate) (json-obj-ref sem-gate "lean")))
                         (qnt-gate-ok?
                          (and (or (not (hash-table? sem-gate))
                                   (json-truthy? (json-obj-ref sem-gate "valid")))
                               (or (not (hash-table? qnt-gate))
                                   (json-truthy? (json-obj-ref qnt-gate "valid")))))
                         (lean-gate-rejected?
                          (and (hash-table? lean-gate)
                               (not (json-truthy? (json-obj-ref lean-gate "valid")))))
                         (traces (json-list-or-empty (json-obj-ref resp "traceConformanceExecutions")))
                         (confirmed-wids (json-list-or-empty (json-obj-ref resp "confirmedReproWitnesses")))
                         (g2-dirty (json-list-or-empty (json-obj-ref resp "g2DirtyReproPatches")))
                         (repros (json-list-or-empty (json-obj-ref resp "reproSandboxExecutions")))
                         (cargo-members (json-list-or-empty (json-obj-ref resp "cargoWorkspaceMembers")))
                         (lean-cfg (json-obj-ref (json-obj-ref dcr "formalLibraries") "lean")))
                    (when (and (not turn1-discovery?) (pair? en-mods))
                      (record-ev! "ev:de-modules-activated"
                                  (string-append "de_modules="
                                                 (number->string (length en-mods)))))
                    (when (and (json-truthy? (json-obj-ref dag "admitted"))
                               (>= (length dag-waves) 2))
                      (record-ev! "ev:verification-dag-admitted"
                                  (string-append "dag_waves="
                                                 (number->string (length dag-waves)))))
                    (when (and qnt-gate-ok?
                               (json-truthy? (json-obj-ref qnt "machineExecuted"))
                               (json-truthy? (json-obj-ref qnt "passed"))
                               (json-truthy? (json-obj-ref qnt "countermodelVerified"))
                               (json-truthy? (json-obj-ref qnt "itfCounterexampleCaptured"))
                               (not (json-truthy? (json-obj-ref qnt "shadowImportOnlyCounterexample"))))
                      (let ((dig (json-obj-ref qnt "itfTraceDigest")))
                        (record-ev! "ev:quint-itf-captured"
                                    (if (non-empty-string? dig) dig "itf-captured"))))
                    (let* ((aligned-traces
                            (let tloop ((ts traces) (cnt 0) (nono? #f))
                              (if (null? ts)
                                (cons cnt nono?)
                                (let ((t (car ts)))
                                  (if (and (hash-table? t)
                                           (json-truthy? (json-obj-ref t "conformanceVerified"))
                                           (json-truthy? (json-obj-ref t "itfValueAlignmentVerified")))
                                    (tloop (cdr ts)
                                           (+ cnt 1)
                                           (or nono? (json-truthy? (json-obj-ref t "kernelNetworkBlocked"))))
                                    (tloop (cdr ts) cnt nono?)))))))
                      (when (>= (car aligned-traces) 1)
                        (record-ev! "ev:native-trace-aligned"
                                    (string-append "verified=" (number->string (car aligned-traces))
                                                   " nono=" (if (cdr aligned-traces) "true" "false")
                                                   " itf_aligned=true"))))
                    (let ((func-sec-and-diff?
                           (let rloop ((rs repros) (has-func? #f) (has-diff? #f))
                             (if (null? rs)
                               (and has-func? has-diff?)
                               (let ((r (car rs)))
                                 (if (hash-table? r)
                                   (let ((f? (or has-func? (json-truthy? (json-obj-ref r "funcSecAt1Verified"))))
                                         (d? (or has-diff? (non-empty-string? (json-obj-ref r "candidatePatchDiff")))))
                                     (rloop (cdr rs) f? d?))
                                   (rloop (cdr rs) has-func? has-diff?)))))))
                      (when (and (pair? confirmed-wids) (null? g2-dirty) func-sec-and-diff?)
                        (record-ev! "ev:repro-witness-confirmed"
                                    (string-append "confirmed=" (number->string (length confirmed-wids))
                                                   " func_sec=true g2=0"))))
                    (when (pair? cargo-members)
                      (record-sig! 'rust-cargo-workspace))
                    (when (receipt-has-host-os-build-constraint? traces)
                      (record-sig! 'host-os-build-constraint))
                    (when (or (and (json-truthy? (json-obj-ref lean-cfg "enable"))
                                   (not (json-truthy? (json-obj-ref lean-cfg "discharged"))))
                              lean-gate-rejected?)
                      (record-sig! 'lean-proof-enabled)))))))))
        (loop (+ i 1))))
    (let ((facts
           (map (lambda (id)
                  (make-evidence-fact id (hash-get ev-map id)
                                      cut: cut
                                      origin-tier: 'observed-fact
                                      endorsed?: #t))
                (reverse ev-order))))
      (values facts (reverse sigs)))))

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
        (if (string-starts-with? (vector-ref row 0) "ev:tool-receipt-json:")
          (loop (+ i 1) acc)
          (loop (+ i 1)
                (cons (make-evidence-fact
                       (vector-ref row 0)
                       (vector-ref row 1)
                       cut: cut
                       origin-tier: (vector-ref row 2)
                       endorsed?: #t)
                      acc)))))))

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

(def (sym-or-str->sym x fallback)
  (cond ((symbol? x) x)
        ((non-empty-string? x) (string->symbol x))
        (else fallback)))

(def (sym-or-str->str x)
  (cond ((symbol? x) (symbol->string x))
        ((string? x) x)
        (else "unknown")))

(def (trim-ascii-ws (s : :string)) => :string
  (let* ((len (string-length s))
         (start (let loop ((i 0))
                  (if (and (< i len) (char-whitespace? (string-ref s i)))
                    (loop (+ i 1))
                    i)))
         (end (let loop ((j len))
                (if (and (> j start) (char-whitespace? (string-ref s (- j 1))))
                  (loop (- j 1))
                  j))))
    (substring s start end)))

(def (split-csv-signal-symbols (csv : :string)) => :list
  (let ((len (string-length csv)))
    (let loop ((i 0) (start 0) (acc '()))
      (cond
       ((>= i len)
        (let* ((part (trim-ascii-ws (substring csv start len)))
               (acc2 (if (> (string-length part) 0)
                       (cons (string->symbol part) acc)
                       acc)))
          (reverse acc2)))
       ((char=? (string-ref csv i) #\,)
        (let* ((part (trim-ascii-ws (substring csv start i)))
               (acc2 (if (> (string-length part) 0)
                       (cons (string->symbol part) acc)
                       acc)))
          (loop (+ i 1) (+ i 1) acc2)))
       (else
        (loop (+ i 1) start acc))))))

(def (append-unique-symbols (xs : :list) (ys : :list)) => :list
  (let loop ((rest ys) (acc (reverse xs)))
    (if (null? rest)
      (reverse acc)
      (let ((el (car rest)))
        (if (memq el acc)
          (loop (cdr rest) acc)
          (loop (cdr rest) (cons el acc)))))))

;;; Pure Scheme auto-frontier focus & `:RULE_SIGNALS:` derivation directly from
;;; the parsed `.org` work-graph's `OrgContextSession.` (`active-frontier-obligation-ids`
;;; + `:RULE_SIGNALS:` on ready `OrgHeadline` nodes). Eliminates any hardcoded
;;; stage tables or `gate_now_satisfied` logic in Rust!
(def (derive-active-frontier-focus-and-signals probe-session)
  (let* ((wire (org-context-session->wire-alist probe-session))
         (active (alist-ref-default wire 'active-frontier-obligation-ids '()))
         (unsat (alist-ref-default wire 'unsatisfied-obligation-ids '()))
         (auto-focus (cond
                      ((pair? active) active)
                      ((pair? unsat) (list (car unsat)))
                      (else '())))
         (derived-signals
          (if (null? auto-focus)
            '()
            (let* ((ccg (.ref probe-session 'compiled-context-graph))
                   (eg (.ref ccg 'org-element-graph))
                   (g (.ref eg 'graph))
                   (nodes (yuanxu-graph-nodes g)))
              (let loop ((ns nodes) (acc '()))
                (if (null? ns)
                  acc
                  (let ((p (yuanxu-graph-node-payload (car ns))))
                    (if (and (object? p)
                             (.slot? p 'label)
                             (eq? (.ref p 'label) 'OrgHeadline)
                             (.slot? p 'propertyId)
                             (member (.ref p 'propertyId) auto-focus)
                             (.slot? p 'ruleSignalsCsv)
                             (non-empty-string? (.ref p 'ruleSignalsCsv)))
                      (loop (cdr ns)
                            (append-unique-symbols
                             acc
                             (split-csv-signal-symbols (.ref p 'ruleSignalsCsv))))
                      (loop (cdr ns) acc)))))))))
    (values auto-focus derived-signals)))

(def (string-index-of-sub (hay : :string) (needle : :string) (start : :fixnum))
  (let ((hlen (string-length hay))
        (nlen (string-length needle)))
    (cond
     ((= nlen 0) start)
     ((> (+ start nlen) hlen) #f)
     (else
      (let loop ((i start))
        (cond
         ((> (+ i nlen) hlen) #f)
         ((string=? (substring hay i (+ i nlen)) needle) i)
         (else (loop (+ i 1)))))))))

;;; Extract a declarative `#+begin_src json :evidence-chain-frontier ... #+end_src`
;;; block directly from the `.org` work-graph text so rounds/ledgers live 100% in
;;; Org + Scheme with zero Rust wiring changes!
(def (extract-org-evidence-chain-json (org-text : :string))
  (let* ((marker "#+begin_src json :evidence-chain-frontier")
         (end-marker "#+end_src")
         (pos (string-index-of-sub org-text marker 0)))
    (if (not pos)
      #f
      (let* ((after-marker (+ pos (string-length marker)))
             (nl (string-index-of-sub org-text "\n" after-marker))
             (body-start (if nl (+ nl 1) after-marker))
             (body-end (string-index-of-sub org-text end-marker body-start)))
        (if (and body-end (> body-end body-start))
          (trim-ascii-ws (substring org-text body-start body-end))
          #f)))))

(def (find-embedded-evidence-chain-json (entry-org-text : :string) (ev-vec : :vector))
  (let loop ((i 0))
    (if (>= i (vector-length ev-vec))
      (extract-org-evidence-chain-json entry-org-text)
      (let ((row (vector-ref ev-vec i)))
        (if (and (vector? row) (>= (vector-length row) 2)
                 (string? (vector-ref row 0))
                 (string=? (vector-ref row 0) "ev:evidence-chain-frontier")
                 (non-empty-string? (vector-ref row 1)))
          (vector-ref row 1)
          (loop (+ i 1)))))))

(def (extract-double-quoted-strings (s : :string)) => :list
  (let ((len (string-length s)))
    (let loop ((i 0) (acc '()))
      (if (>= i len)
        (reverse acc)
        (if (char=? (string-ref s i) #\")
          (let scan ((j (+ i 1)) (chars '()))
            (cond
             ((>= j len) (reverse acc))
             ((and (char=? (string-ref s j) #\\) (< (+ j 1) len))
              (scan (+ j 2) (cons (string-ref s (+ j 1)) chars)))
             ((char=? (string-ref s j) #\")
              (let ((tok (list->string (reverse chars))))
                (loop (+ j 1) (if (> (string-length tok) 0) (cons tok acc) acc))))
             (else
              (scan (+ j 1) (cons (string-ref s j) chars)))))
          (loop (+ i 1) acc))))))

(def (append-unique-strings (xs : :list) (ys : :list)) => :list
  (let loop ((rest ys) (acc (reverse xs)))
    (if (null? rest)
      (reverse acc)
      (let ((el (car rest)))
        (if (and (non-empty-string? el) (not (member el acc)))
          (loop (cdr rest) (cons el acc))
          (loop (cdr rest) acc))))))

(def (extract-requested-subjects-from-receipts (ev-vec : :vector) (known-subjects : :list)) => :list
  (let loop ((i 0) (acc '()))
    (if (>= i (vector-length ev-vec))
      (reverse acc)
      (let ((row (vector-ref ev-vec i)))
        (if (and (vector? row)
                 (>= (vector-length row) 3)
                 (string? (vector-ref row 0))
                 (string-starts-with? (vector-ref row 0) "ev:tool-receipt-json:")
                 (non-empty-string? (vector-ref row 1))
                 (eq? (vector-ref row 2) 'observed-fact))
          (let* ((env (with-catch (lambda (_) #f)
                                  (lambda ()
                                    (string->json (vector-ref row 1)
                                                  (JSONReadOptions object-as-hash: #t)))))
                 (req (and (hash-table? env) (json-obj-ref env "request")))
                 (fps (if (hash-table? req) (json-list-or-empty (json-obj-ref req "focusPaths")) '()))
                 (q (and (hash-table? req) (json-obj-ref req "query")))
                 (q-toks (if (and (string? q) (pair? known-subjects))
                           (let qloop ((ts (extract-double-quoted-strings q)) (matched '()))
                             (if (null? ts)
                               (reverse matched)
                               (let ((tok (car ts)))
                                 (if (member tok known-subjects)
                                   (qloop (cdr ts) (cons tok matched))
                                   (qloop (cdr ts) matched)))))
                           '()))
                 (acc1 (let fl ((xs fps) (a acc))
                         (if (null? xs)
                           a
                           (let ((p (car xs)))
                             (if (and (non-empty-string? p) (not (member p a)))
                               (fl (cdr xs) (cons p a))
                               (fl (cdr xs) a))))))
                 (acc2 (let ql ((xs q-toks) (a acc1))
                         (if (null? xs)
                           a
                           (let ((p (car xs)))
                             (if (and (non-empty-string? p) (not (member p a)))
                               (ql (cdr xs) (cons p a))
                               (ql (cdr xs) a)))))))
            (loop (+ i 1) acc2))
          (loop (+ i 1) acc))))))

;;; Pure Scheme composition of `agentic-ai-lab`'s Evidence-Chain Frontier Library
;;; over either an explicit `ev:evidence-chain-frontier` vector row or an embedded
;;; `#+begin_src json :evidence-chain-frontier` block inside the `.org` work-graph.
;;; Zero extra Rust FFI structs or C-ABI entrypoints required!
(def (evaluate-embedded-evidence-chain-frontier (entry-org-text : :string) (ev-vec : :vector) (cut : :fixnum))
  (let ((json-payload (find-embedded-evidence-chain-json entry-org-text ev-vec)))
    (if (not (non-empty-string? json-payload))
      (values #f '() "")
      (with-catch
       (lambda (_) (values #f '() ""))
       (lambda ()
         (let* ((tbl (string->json json-payload
                                   (JSONReadOptions object-as-hash: #t)))
                    (prior-raw (or (and (hash-table? tbl) (hash-get tbl "priorEntries")) '()))
                    (state-raw (or (and (hash-table? tbl) (hash-get tbl "subjectStates")) '()))
                    (cand-raw (or (and (hash-table? tbl) (hash-get tbl "candidateSubjects")) '()))
                    (req-raw (or (and (hash-table? tbl) (hash-get tbl "requestedSubjects")) '()))
                    (loc-raw (and (hash-table? tbl) (hash-get tbl "subjectLocWeights")))
                    (pol-raw (and (hash-table? tbl) (hash-get tbl "policy")))
                    (prior-entries
                     (map (lambda (e)
                            (make-evidence-chain-entry
                             (or (hash-get e "entryId") "prior")
                             (or (hash-get e "subject") "unknown")
                             (or (hash-get e "recordedDigest") "")
                             status: (sym-or-str->sym (hash-get e "status") 'verified)
                             source-kind: (sym-or-str->sym (hash-get e "sourceKind") 'evidence-record)
                             direction: (let ((d (hash-get e "direction")))
                                          (if d (sym-or-str->sym d 'verified) #f))
                             evidence-strength: (sym-or-str->sym (hash-get e "evidenceStrength") 'strong-executable)
                             evidence-kind: (sym-or-str->sym (hash-get e "evidenceKind") 'certified-dossier)
                             witness-digest: (or (hash-get e "witnessDigest") "")
                             loc-weight: (let ((w (hash-get e "locWeight")))
                                           (if (and (exact-integer? w) (> w 0)) w 1))))
                          (if (list? prior-raw) prior-raw '())))
                    (subject-states
                     (map (lambda (s)
                            (make-evidence-chain-subject-state
                             (or (hash-get s "subject") "unknown")
                             (or (hash-get s "currentDigest") "")
                             dirty?: (if (hash-get s "dirty") #t #f)
                             loc-weight: (let ((w (hash-get s "locWeight")))
                                           (if (and (exact-integer? w) (> w 0)) w 1))))
                          (if (list? state-raw) state-raw '())))
                    (candidates (if (list? cand-raw) cand-raw '()))
                    (known-subjects
                     (append-unique-strings
                      (map (lambda (e) (.ref e 'subject)) prior-entries)
                      (append-unique-strings
                       (map (lambda (s) (.ref s 'subject)) subject-states)
                       candidates)))
                    (receipt-requested
                     (extract-requested-subjects-from-receipts ev-vec known-subjects))
                    (requested
                     (append-unique-strings
                      (if (list? req-raw) req-raw '())
                      receipt-requested))
                    (loc-weights
                     (if (hash-table? loc-raw)
                       (let ((acc '()))
                         (hash-for-each
                          (lambda (k v)
                            (when (and (string? k) (exact-integer? v) (> v 0))
                              (set! acc (cons (cons k v) acc))))
                          loc-raw)
                         acc)
                       '()))
                    (pol (.o (:: @ EvidenceChainFrontierPolicy.)
                             (skip-covered-unchanged?
                              := (if (and (hash-table? pol-raw) (hash-key? pol-raw "skipCoveredUnchanged"))
                                   (if (hash-get pol-raw "skipCoveredUnchanged") #t #f)
                                   #t))
                             (reopen-on-digest-change?
                              := (if (and (hash-table? pol-raw) (hash-key? pol-raw "reopenOnDigestChange"))
                                   (if (hash-get pol-raw "reopenOnDigestChange") #t #f)
                                   #t))
                             (reopen-on-dirty?
                              := (if (and (hash-table? pol-raw) (hash-key? pol-raw "reopenOnDirty"))
                                   (if (hash-get pol-raw "reopenOnDirty") #t #f)
                                   #t))
                             (propagate-bitemporal-mutations?
                              := (if (and (hash-table? pol-raw) (hash-key? pol-raw "propagateBitemporalMutations"))
                                   (if (hash-get pol-raw "propagateBitemporalMutations") #t #f)
                                   #t))
                             (forbid-backtracking?
                              := (if (and (hash-table? pol-raw) (hash-key? pol-raw "forbidBacktracking"))
                                   (if (hash-get pol-raw "forbidBacktracking") #t #f)
                                   #t))
                             (require-strong-refutation-evidence?
                              := (if (and (hash-table? pol-raw) (hash-key? pol-raw "requireStrongRefutationEvidence"))
                                   (if (hash-get pol-raw "requireStrongRefutationEvidence") #t #f)
                                   #t))
                             (require-strong-evidence-for-all?
                              := (if (and (hash-table? pol-raw) (hash-key? pol-raw "requireStrongEvidenceForAll"))
                                   (if (hash-get pol-raw "requireStrongEvidenceForAll") #t #f)
                                   #f))
                             (exit-gate-target-pct
                              := (let ((t (and (hash-table? pol-raw) (hash-get pol-raw "exitGateTargetPct"))))
                                   (if (and (exact-integer? t) (>= t 1) (<= t 100)) t 90)))))
                    (res (reconcile-evidence-chain-frontier
                          prior-entries subject-states candidates
                          policy: pol cut: cut
                          requested-subjects: requested
                          subject-loc-weights: loc-weights))
                    (prog (.ref res 'progress-review))
                    (mut-subjs (.ref res 'bitemporal-mutation-subjects))
                    (org-muts
                     (map (lambda (subj)
                            (make-org-bitemporal-mutation
                             (string-append "ev-chain:" subj) subj cut cut))
                          mut-subjs))
                    (rendered-org
                     (call-with-output-string ""
                       (lambda (p)
                         (display "\n\n* Bi-Temporal & ASCENT Evidence-Chain Frontier (agentic-ai-lab Library)\n" p)
                         (display ":PROPERTIES:\n" p)
                         (display (string-append ":EVIDENCE_CHAIN_DIGEST: " (.ref res 'evidence-chain-digest) "\n") p)
                         (display (string-append ":EVIDENCE_CHAIN_CONE_DIRTY: "
                                                 (if (.ref res 'bitemporal-cone-dirty?) "true" "false") "\n") p)
                         (display (string-append ":COVERED_UNCHANGED_COUNT: "
                                                 (number->string (length (.ref res 'covered-unchanged))) "\n") p)
                         (display (string-append ":WRONG_DIRECTION_SEALED_COUNT: "
                                                 (number->string (length (.ref res 'wrong-direction-sealed))) "\n") p)
                         (display (string-append ":WEAK_EVIDENCE_REJECTED_COUNT: "
                                                 (number->string (length (.ref res 'weak-evidence-rejected))) "\n") p)
                         (display (string-append ":BACKTRACK_VIOLATION_COUNT: "
                                                 (number->string (length (.ref res 'backtrack-violations))) "\n") p)
                         (display (string-append ":STALE_REVERIFY_COUNT: "
                                                 (number->string (length (.ref res 'stale-reverify))) "\n") p)
                         (display (string-append ":UNEXPLORED_FRONTIER_COUNT: "
                                                 (number->string (length (.ref res 'unexplored-frontier))) "\n") p)
                         (display (string-append ":SUBJECT_COVERAGE_PCT: "
                                                 (number->string (.ref prog 'subject-coverage-pct)) "\n") p)
                         (display (string-append ":LOC_COVERAGE_PCT: "
                                                 (number->string (.ref prog 'loc-coverage-pct)) "\n") p)
                         (display (string-append ":COVERED_LOC: "
                                                 (number->string (.ref prog 'covered-loc)) "\n") p)
                         (display (string-append ":TOTAL_LOC: "
                                                 (number->string (.ref prog 'total-loc)) "\n") p)
                         (display (string-append ":EXIT_GATE_TARGET_PCT: "
                                                 (number->string (.ref prog 'exit-gate-target-pct)) "\n") p)
                         (display (string-append ":EXIT_GATE_REACHED: "
                                                 (if (.ref prog 'exit-gate-reached?) "true" "false") "\n") p)
                         (display (string-append ":REVIEW_PHASE_DECISION: "
                                                 (sym-or-str->str (.ref prog 'review-phase-decision)) "\n") p)
                         (display ":END:\n" p)
                         (when (pair? (.ref res 'backtrack-violations))
                           (display "** BACKTRACK_VIOLATIONS_REFUSED (Monotonic Evidence Chain — Cannot Re-Audit Sealed Subjects)\n" p)
                           (for-each (lambda (r)
                                       (display (string-append "- `" (car r) "` (sealed by " (cadr r)
                                                               ", direction=" (sym-or-str->str (caddr r)) ")\n") p))
                                     (.ref res 'backtrack-violations)))
                         (when (pair? (.ref res 'weak-evidence-rejected))
                           (display "** WEAK_EVIDENCE_REJECTED (Wrong-Direction / Refutation Lacks Strong Supporting Evidence)\n" p)
                           (for-each (lambda (r)
                                       (display (string-append "- `" (cadr r) "` (" (car r)
                                                               ", reason=" (sym-or-str->str (caddr r)) ")\n") p))
                                     (.ref res 'weak-evidence-rejected)))
                         (when (pair? (.ref res 'wrong-direction-sealed))
                           (display "** WRONG_DIRECTION_SEALED (Strong Supporting Evidence — Permanently Pruned)\n" p)
                           (for-each (lambda (r)
                                       (display (string-append "- `" (cadr r) "` (" (car r)
                                                               ", kind=" (sym-or-str->str (caddr r))
                                                               ", witness=" (cadddr r) ")\n") p))
                                     (.ref res 'wrong-direction-sealed)))
                         (when (pair? (.ref res 'covered-unchanged))
                           (if (or (<= cut 1) (pair? (.ref res 'backtrack-violations)))
                             (begin
                               (display "** ALREADY_COVERED_SKIP (Unchanged Digest — Do Not Re-Hunt)\n" p)
                               (for-each (lambda (r)
                                           (display (string-append "- `" (cadr r) "` (" (car r)
                                                                   ", status=" (sym-or-str->str (caddr r)) ")\n") p))
                                         (.ref res 'covered-unchanged)))
                             (display (string-append "** ALREADY_COVERED_SKIP: "
                                                     (number->string (length (.ref res 'covered-unchanged)))
                                                     " sealed subjects unchanged (folded on cut>1; do not revisit)\n")
                                      p)))
                         (when (pair? (.ref res 'stale-reverify))
                           (display "** STALE_REOPENED_BY_BITEMPORAL (Digest Changed or Dirty — Re-Verify)\n" p)
                           (for-each (lambda (r)
                                       (display (string-append "- `" (cadr r) "` (" (car r)
                                                               ", reason=" (sym-or-str->str (caddr r)) ")\n") p))
                                     (.ref res 'stale-reverify)))
                         (when (pair? (.ref res 'unexplored-frontier))
                           (display "** UNEXPLORED_FRONTIER_PRIORITY (Explore Untouched Paths First)\n" p)
                           (for-each (lambda (subj)
                                       (display (string-append "- `" subj "`\n") p))
                                     (.ref res 'unexplored-frontier)))))))
               (values res org-muts rendered-org)))))))

;;; Solves a pure Org Context work-graph via `agentic-ai-lab`'s Stage 13
;;; `OrgContextSession.` (`ObligationGraph × DisclosureGraph` Two-Zone Turn Packet
;;; with built-in always-on bi-temporal causal-cone assessment), ISO GQL
;;; `ready-task-slices`, and `agentic-ai-lab`'s Evidence-Chain Frontier Library.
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
            (explicit-bitemp-muts (if (and (= (vector-length input) 9)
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
       (let-values (((ev-chain-res derived-bitemp-muts frontier-org-appendix)
                     (evaluate-embedded-evidence-chain-frontier entry-org-text evidence-vec cut))
                    ((receipt-evs receipt-signals)
                     (project-embedded-tool-receipts evidence-vec cut)))
         (let* ((bitemp-muts (append explicit-bitemp-muts derived-bitemp-muts))
                (evs (append (decode-evidence-vector evidence-vec cut) receipt-evs))
                (focus-ids (decode-string-vector focus-ids-vec "focus-ids"))
                (signals (append-unique-symbols
                          (decode-symbol-vector signals-vec "case-signals")
                          receipt-signals))
                ((values effective-focus effective-signals)
                 (if (null? focus-ids)
                   (let* ((probe-session
                           (open-org-context-session
                            entry-path
                            source-resolver: (lambda (_p) entry-org-text)
                            evidence: evs
                            focus-property-ids: '()
                            defeater-property-ids: defeater-ids
                            case-signals: signals
                            max-disclosed-bytes: max-bytes
                            bitemporal-mutations: bitemp-muts
                            cut: cut)))
                     (let-values (((auto-focus auto-signals)
                                   (derive-active-frontier-focus-and-signals probe-session)))
                       (values auto-focus
                               (append-unique-symbols signals auto-signals))))
                   (values focus-ids signals)))
                (session (open-org-context-session
                          entry-path
                          source-resolver: (lambda (_p) entry-org-text)
                          evidence: evs
                          focus-property-ids: effective-focus
                          defeater-property-ids: defeater-ids
                          case-signals: effective-signals
                          max-disclosed-bytes: max-bytes
                          bitemporal-mutations: bitemp-muts
                          cut: cut))
                (projected-res (org-context-session-project-frontier
                                session
                                proposer-role: 'observed-fact))
                (projected-session (if (.ref projected-res 'accepted?)
                                     (.ref projected-res 'session)
                                     session))
                (base-projected-org (if (and (.ref projected-res 'accepted?)
                                             (string? (.ref projected-session 'entry-org-text)))
                                      (.ref projected-session 'entry-org-text)
                                      entry-org-text))
                (projected-org (string-append base-projected-org frontier-org-appendix))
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
                (zone2-text (string-append (alist-ref-default wire 'zone2-frontier-text "")
                                           frontier-org-appendix))
                (rendered-org (string-append (alist-ref-default wire 'rendered-progressive-org "")
                                             frontier-org-appendix))
                ((values gql-text ready-slices node-count edge-count)
                 (compute-org-gql-audit projected-session))
                (cone-dirty? (or (alist-ref-default wire 'cone-dirty? #t)
                                 (and ev-chain-res (.ref ev-chain-res 'bitemporal-cone-dirty?))))
                (cone-vec (vector (alist-ref-default wire 'bitemporal-cone-digest "")
                                  cone-dirty?
                                  (alist-ref-default wire 'cone-incomparable-or-unknown? #t)))
                (ev-backtrack-advisories
                 (if (and ev-chain-res (pair? (.ref ev-chain-res 'backtrack-violations)))
                   (map (lambda (r)
                          (string-append "evidence-chain-backtrack-forbidden: `" (car r)
                                         "` already sealed by " (cadr r)
                                         " (direction=" (sym-or-str->str (caddr r))
                                         "); advance to unexplored frontier"))
                        (.ref ev-chain-res 'backtrack-violations))
                   '()))
                (stage16-vec
                 (vector (list->vector (alist-ref-default wire 'bitemporal-root-invalidated-ids '()))
                         (list->vector (alist-ref-default wire 'bitemporal-cascade-invalidated-ids '()))
                         (list->vector (append (map format-contract-advisory
                                                    (alist-ref-default wire 'contract-advisories '()))
                                               ev-backtrack-advisories)))))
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
                   rendered-org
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
                   stage16-vec)))))))
