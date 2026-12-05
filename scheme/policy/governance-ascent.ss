;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Layer 2 of the Higher-Order AI Governance Plane:
;;; `:gerbil-ascent` higher-order relational fixpoint, stratified CaMeL taint
;;; analysis, multi-hop delegation/scope governance, and incremental premise
;;; retraction sessions.

(import (only-in :clan/poo/object .o .ref)
        (only-in :std/list/list filter)
        (only-in :gerbil-ascent/program/higher-order
                 relational-relation-type
                 relational-arrow-type
                 relational-typed-source
                 relational-typed-function
                 relational-typed-apply
                 relational-typed-union
                 relational-typed-join
                 relational-typed-project
                 relational-typed-fix
                 relational-typed-compile)
        (only-in :gerbil-ascent/program/func
                 gerbil-ascent-program
                 gerbil-ascent-relation
                 gerbil-ascent-rule
                 gerbil-ascent-atom
                 gerbil-ascent-negation
                 gerbil-ascent-variable)
        (only-in :gerbil-ascent/program/scheme-language
                 relational-admit
                 relational-solve
                 relational-query-name)
        (only-in :gerbil-ascent/program/session
                 gerbil-ascent-open-session
                 gerbil-ascent-session-run
                 gerbil-ascent-session-replace-source!)
        (only-in :gerbil-ascent/applications/taint-paths
                 gerbil-ascent-taint-path-program)
        (only-in "./governance-profiles.ss" sha256-digest))

(export solve-ascent-transitive-closure
        solve-ascent-camel-taint-paths
        solve-ascent-delegation-and-scope-governance
        run-ascent-incremental-retraction-session)

;;; True Higher-Order Relational Policy Combinator powered by
;;; `:gerbil-ascent/program/higher-order`:
;;;   closure-builder : (Rel(2) -> Rel(2)) -> (Rel(2) -> Rel(2))
;;; Compiles a typed higher-order lambda + `relational-typed-fix` into a finite
;;; positive ASCENT Datalog program and solves exact transitive closure over
;;; `domain-atoms` (e.g. arbitrary-depth OBO delegation chains, cross-scope
;;; data flows, or cross-tenant trust graphs).
(def (solve-ascent-transitive-closure domain-atoms edge-pairs
                                            input-budget: (input-budget 128)
                                            derived-budget: (derived-budget 1024)
                                            output-budget: (output-budget 2048))
  (let* ((r2 (relational-relation-type 2 domain-atoms))
         (rr (relational-arrow-type r2 r2))
         (closure-builder
          (relational-typed-function
           rr
           (lambda (step-fn)
             (relational-typed-function
              r2
              (lambda (seed)
                (relational-typed-fix
                 (relational-typed-function
                  r2
                  (lambda (acc)
                    (relational-typed-union
                     seed
                     (relational-typed-apply step-fn acc))))))))))
         (edges-term (relational-typed-source 'gov_edges r2 edge-pairs))
         (step-term
          (relational-typed-function
           r2
           (lambda (paths)
             (relational-typed-project
              (relational-typed-join paths edges-term 1 0)
              '(0 3)))))
         (applied-term
          (relational-typed-apply
           (relational-typed-apply closure-builder step-term)
           edges-term)))
    (let-values (((program output-rel)
                  (relational-typed-compile
                   applied-term input-budget derived-budget output-budget)))
      (let* ((solved (relational-solve (relational-admit program)))
             (rows (relational-query-name solved output-rel))
             (digest-val (sha256-digest
                          (list 'marlin.ascent.transitive-closure.v1
                                domain-atoms edge-pairs rows))))
        (.o kind: 'marlin.ascent.transitive-closure-receipt.v1
            closure-rows: rows
            output-relation: output-rel
            proof-digest: digest-val)))))

;;; Stratified Datalog CaMeL Taint-Path & Declassification Engine built directly
;;; on `:gerbil-ascent/applications/taint-paths`:
;;;   - `edges`:      (list (list from to) ...)    — multi-hop data/context/prompt flows
;;;   - `sources`:    (list (list node) ...)       — untrusted chatroom/external/confidential roots
;;;   - `sinks`:      (list (list node) ...)       — OS process / disk write / external egress sinks
;;;   - `sanitizers`: (list (list node) ...)       — verified human gates / explicit declassification nodes
;;; Returns exact `taint_path` & `taint_alert` rows plus fail-closed `clean?` verdict.
(def (solve-ascent-camel-taint-paths edges sources sinks sanitizers
                                     input-budget: (input-budget 2048)
                                     fact-budget: (fact-budget 4096)
                                     output-budget: (output-budget 8192))
  (let* ((prog (gerbil-ascent-taint-path-program
                edges sources sinks sanitizers
                input-budget fact-budget output-budget))
         (solved (relational-solve (relational-admit prog)))
         (paths (relational-query-name solved 'taint_path))
         (alerts (relational-query-name solved 'taint_alert))
         (clean-flag (null? alerts))
         (digest-val (sha256-digest
                      (list 'marlin.ascent.camel-taint.v1
                            edges sources sinks sanitizers alerts))))
    (.o kind: 'marlin.ascent.camel-taint-receipt.v1
        clean?: clean-flag
        taint-paths: paths
        taint-alerts: alerts
        proof-digest: digest-val)))

;;; Multi-Hop Stratified Datalog Governance Fixpoint across:
;;;   - Arbitrary-depth OBO delegation chains (`delegates(parent, child)`)
;;;   - Revoked roots (`revoked_actor(actor)`) propagating transitively to ALL
;;;     downstream delegated agents (`fenced_actor(actor)`)
;;;   - Shared context entries (`context_entry(entry, scope)`) flowing along
;;;     prompt/context edges (`context_flow(from, to)`) into target scopes
;;;     (`target_scope(node, scope)`) where `narrower_scope(entry_scope, target_scope)`
;;;     triggers `scope_exfiltration_alert(entry, node)` UNLESS blocked by an
;;;     explicit owner declassification (`declassified_entry(entry)`).
;;;   - Active execution breaker trip (`breaker_tripped(breaker)`) fencing every
;;;     bound tool execution (`breaker_blocked_tool(tool)`).
(def (solve-ascent-delegation-and-scope-governance
      delegation-edges: (delegation-edges '())
      revoked-actors: (revoked-actors '())
      context-entries: (context-entries '())
      context-flows: (context-flows '())
      target-scopes: (target-scopes '())
      declassified-entries: (declassified-entries '())
      tripped-breakers: (tripped-breakers '())
      breaker-tools: (breaker-tools '()))
  (let ((p (gerbil-ascent-variable 'p))
        (c (gerbil-ascent-variable 'c))
        (x (gerbil-ascent-variable 'x))
        (y (gerbil-ascent-variable 'y))
        (e (gerbil-ascent-variable 'e))
        (s1 (gerbil-ascent-variable 's1))
        (s2 (gerbil-ascent-variable 's2))
        (b (gerbil-ascent-variable 'b))
        (t (gerbil-ascent-variable 't)))
    (def (a name . terms) (gerbil-ascent-atom name terms))
    ;; Strict 5-scope visibility order: private < direct-message < channel < workspace < external
    (def narrower-pairs
      '((private direct-message) (private channel) (private workspace) (private external)
        (direct-message channel) (direct-message workspace) (direct-message external)
        (channel workspace) (channel external)
        (workspace external)))
    (let* ((prog
            (gerbil-ascent-program
             (list
              (gerbil-ascent-relation 'delegates 2 delegation-edges)
              (gerbil-ascent-relation 'revoked_actor 1 revoked-actors)
              (gerbil-ascent-relation 'fenced_actor 1 '())
              (gerbil-ascent-relation 'context_entry 2 context-entries)
              (gerbil-ascent-relation 'context_flow 2 context-flows)
              (gerbil-ascent-relation 'entry_reaches 2 '())
              (gerbil-ascent-relation 'target_scope 2 target-scopes)
              (gerbil-ascent-relation 'narrower_scope 2 narrower-pairs)
              (gerbil-ascent-relation 'declassified_entry 1 declassified-entries)
              (gerbil-ascent-relation 'scope_exfiltration_alert 2 '())
              (gerbil-ascent-relation 'breaker_tripped 1 tripped-breakers)
              (gerbil-ascent-relation 'breaker_tool 2 breaker-tools)
              (gerbil-ascent-relation 'breaker_blocked_tool 1 '()))
             (list
              ;; Rule 1: Transitive revocation propagation along OBO delegation chains
              (gerbil-ascent-rule (list (a 'fenced_actor p))
                                  (list (a 'revoked_actor p)))
              (gerbil-ascent-rule (list (a 'fenced_actor c))
                                  (list (a 'fenced_actor p) (a 'delegates p c)))
              ;; Rule 2: Multi-hop context reachability & stratified anti-exfiltration alert
              (gerbil-ascent-rule (list (a 'entry_reaches e e))
                                  (list (a 'context_entry e s1)))
              (gerbil-ascent-rule (list (a 'entry_reaches e y))
                                  (list (a 'entry_reaches e x) (a 'context_flow x y)))
              (gerbil-ascent-rule (list (a 'scope_exfiltration_alert e y))
                                  (list (a 'context_entry e s1)
                                        (a 'entry_reaches e y)
                                        (a 'target_scope y s2)
                                        (a 'narrower_scope s1 s2)
                                        (gerbil-ascent-negation 'declassified_entry (list e))))
              ;; Rule 3: Tripped execution circuit breaker fences all bound tools
              (gerbil-ascent-rule (list (a 'breaker_blocked_tool t))
                                  (list (a 'breaker_tripped b) (a 'breaker_tool b t))))
             4096 8192 16384))
           (solved (relational-solve (relational-admit prog)))
           (fenced (relational-query-name solved 'fenced_actor))
           (exfil-alerts (relational-query-name solved 'scope_exfiltration_alert))
           (blocked-tools (relational-query-name solved 'breaker_blocked_tool))
           (clean-flag (and (null? exfil-alerts) (null? blocked-tools)))
           (digest-val (sha256-digest
                        (list 'marlin.ascent.governance-fixpoint.v1
                              fenced exfil-alerts blocked-tools))))
      (.o kind: 'marlin.ascent.governance-fixpoint-receipt.v1
          clean?: clean-flag
          fenced-actors: fenced
          scope-exfiltration-alerts: exfil-alerts
          breaker-blocked-tools: blocked-tools
          proof-digest: digest-val))))

;;; Layer 2B: Live ASCENT Incremental Session Deletion / Premise Withdrawal.
;;; Opens one stateful ASCENT session over `initial-edges` -> solves cut 1 ->
;;; incrementally replaces the edge relation with `revised-edges` via
;;; `gerbil-ascent-session-replace-source!` -> solves cut 2.
;;; Computes exact `revoked-reach` (pairs valid in cut 1 that lost all grounded
;;; support in cut 2) and `surviving-reach` (pairs retaining an independent path).
(def (run-ascent-incremental-retraction-session initial-edges revised-edges)
  (let ((x (gerbil-ascent-variable 'x))
        (y (gerbil-ascent-variable 'y))
        (z (gerbil-ascent-variable 'z)))
    (def (a name . terms) (gerbil-ascent-atom name terms))
    (let* ((prog
            (gerbil-ascent-program
             (list (gerbil-ascent-relation 'auth_edge 2 initial-edges)
                   (gerbil-ascent-relation 'auth_reach 2 '()))
             (list (gerbil-ascent-rule (list (a 'auth_reach x y))
                                       (list (a 'auth_edge x y)))
                   (gerbil-ascent-rule (list (a 'auth_reach x z))
                                       (list (a 'auth_reach x y) (a 'auth_edge y z))))
             1024 4096 8192))
           (session (gerbil-ascent-open-session prog))
           (res1 (gerbil-ascent-session-run session))
           (before-rows ((.ref res1 'rows-of) 'auth_reach))
           (_ (gerbil-ascent-session-replace-source! session 'auth_edge revised-edges))
           (res2 (gerbil-ascent-session-run session))
           (after-rows ((.ref res2 'rows-of) 'auth_reach))
           (revoked-rows (filter (lambda (r) (not (member r after-rows))) before-rows))
           (surviving-rows (filter (lambda (r) (and (member r after-rows) #t)) before-rows))
           (digest-val (sha256-digest
                        (list 'marlin.ascent.incremental-retraction.v1
                              before-rows after-rows revoked-rows))))
      (.o kind: 'marlin.ascent.incremental-retraction-receipt.v1
          before-reach: before-rows
          after-reach: after-rows
          revoked-reach: revoked-rows
          surviving-reach: surviving-rows
          proof-digest: digest-val))))
