;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Layers 4 & 5 of the Higher-Order AI Governance Plane:
;;; strict one-shot `AuthorizedEffectToken` mediation and proof-bound Cedar
;;; policy / AuthoritySnapshot synthesis for the Rust execution boundary.

(import (only-in :clan/poo/object .o .ref)
        (only-in :tao3k/agentic-ai-lab/modules/governance/policy/authorized-effect-token
                 agentic-ai-lab-semantic-root
                 agentic-ai-lab-effect-binding
                 agentic-ai-lab-token-validity
                 agentic-ai-lab-authorized-effect-token
                 agentic-ai-lab-token-validation-context)
        (only-in :tao3k/agentic-ai-lab/modules/governance/policy/strict-mediation
                 agentic-ai-lab-strict-mediate
                 agentic-ai-lab-strict-mediation-result-state
                 agentic-ai-lab-strict-mediation-result-receipt)
        (only-in :tao3k/agentic-ai-lab/modules/authorization/providers/cedar/objects
                 agentic-ai-lab-cedar-policy
                 agentic-ai-lab-cedar-schema
                 agentic-ai-lab-cedar-entities
                 agentic-ai-lab-cedar-proof-binding
                 agentic-ai-lab-cedar-authority-context
                 agentic-ai-lab-cedar-runtime-capability
                 agentic-ai-lab-cedar-authority-snapshot
                 agentic-ai-lab-cedar-runtime-handoff
                 agentic-ai-lab-cedar-authorization-request
                 agentic-ai-lab-cedar-authority-snapshot->runtime
                 agentic-ai-lab-cedar-authorization-request->runtime)
        (only-in "./governance-profiles.ss" sha256-digest))

(export mint-governed-effect-token
        mediate-governed-effect-token
        synthesize-cedar-policies-from-ascent
        synthesize-marlin-cedar-authority-snapshot
        make-marlin-cedar-effect-request)

;; ===========================================================================
;; Layer 4: Strict One-Shot AuthorizedEffectToken Mediation
;; ===========================================================================

(def (mint-governed-effect-token token-id nonce-val
                                 bundle-digest policy-digest entity-digest
                                 decision-digest intent-digest
                                 attempt-id effect-kind runtime-id session-id
                                 lease-id revocation-epoch
                                 issued-at: (issued-at 1)
                                 not-before: (not-before 1)
                                 expiry: (expiry 1000))
  (let* ((root-val (agentic-ai-lab-semantic-root
                    bundle-digest policy-digest entity-digest decision-digest intent-digest))
         (binding-val (agentic-ai-lab-effect-binding
                       bundle-digest 1 policy-digest entity-digest decision-digest intent-digest
                       attempt-id effect-kind runtime-id session-id 1 1
                       "marlin-arena" 1 0 64 intent-digest lease-id))
         (validity-val (agentic-ai-lab-token-validity issued-at not-before expiry revocation-epoch))
         (token-val (agentic-ai-lab-authorized-effect-token
                     token-id nonce-val root-val binding-val validity-val 'strict '(ascent temporal cedar)
                     "marlin-governance-policy" "sig:poo-root")))
    (.o kind: 'marlin.governed-effect-bundle.v1
        semantic-root: root-val
        binding: binding-val
        token: token-val)))

(def (mediate-governed-effect-token state effect-bundle current-time expected-root observation)
  (let* ((token (.ref effect-bundle 'token))
         (ctx (agentic-ai-lab-token-validation-context
               (.ref effect-bundle 'semantic-root)
               (.ref effect-bundle 'binding)
               current-time
               (.ref state 'revocation-epoch)
               (.ref state 'consumed-nonces)))
         (res (agentic-ai-lab-strict-mediate state token ctx expected-root observation)))
    (.o kind: 'marlin.strict-mediation-outcome.v1
        next-state: (agentic-ai-lab-strict-mediation-result-state res)
        receipt: (agentic-ai-lab-strict-mediation-result-receipt res))))

;; ===========================================================================
;; Layer 5: Dynamic Cedar Synthesis & Proof-Bound Runtime Authority Snapshot
;; ===========================================================================

;;; Synthesizes concrete POO `CedarPolicy` artifacts directly from ASCENT
;;; fixpoint derivations (`fenced-actors` + `breaker-blocked-tools`) combined
;;; with Marlin's immutable baseline invariants (forbidding AI agents from
;;; breaker re-arm, scope promotion, and human gate resolution).
(def (synthesize-cedar-policies-from-ascent ascent-fixpoint-receipt)
  (let* ((fenced-rows (.ref ascent-fixpoint-receipt 'fenced-actors))
         (blocked-tool-rows (.ref ascent-fixpoint-receipt 'breaker-blocked-tools))
         (exfil-rows (.ref ascent-fixpoint-receipt 'scope-exfiltration-alerts))
         (baseline-policies
          (list
           (agentic-ai-lab-cedar-policy
            "marlin.forbid.agent-privileged-governance"
            (string-append
             "forbid (\n"
             "  principal in Marlin::Role::\"Agent\",\n"
             "  action in [\n"
             "    Marlin::Action::\"rearm_breaker\",\n"
             "    Marlin::Action::\"promote_context_scope\",\n"
             "    Marlin::Action::\"resolve_human_gate\",\n"
             "    Marlin::Action::\"unblock_matter\"\n"
             "  ],\n"
             "  resource\n"
             ");"))
           (agentic-ai-lab-cedar-policy
            "marlin.permit.verified-human-governance"
            (string-append
             "permit (\n"
             "  principal in Marlin::Role::\"VerifiedHuman\",\n"
             "  action in [\n"
             "    Marlin::Action::\"rearm_breaker\",\n"
             "    Marlin::Action::\"promote_context_scope\",\n"
             "    Marlin::Action::\"resolve_human_gate\"\n"
             "  ],\n"
             "  resource\n"
             ") when { context.step_up_fresh == true };"))))
         (ascent-fenced-policies
          (map (lambda (row)
                 (let ((actor-str (if (symbol? (car row))
                                    (symbol->string (car row))
                                    (car row))))
                   (agentic-ai-lab-cedar-policy
                    (string-append "marlin.ascent.forbid.fenced." actor-str)
                    (string-append
                     "forbid (principal == Marlin::Actor::\"" actor-str
                     "\", action, resource);"))))
               fenced-rows))
         (ascent-tool-policies
          (map (lambda (row)
                 (let ((tool-str (if (symbol? (car row))
                                   (symbol->string (car row))
                                   (car row))))
                   (agentic-ai-lab-cedar-policy
                    (string-append "marlin.ascent.forbid.breaker-tool." tool-str)
                    (string-append
                     "forbid (principal, action == Marlin::Action::\"" tool-str
                     "\", resource);"))))
               blocked-tool-rows))
         (ascent-exfil-policies
          (map (lambda (row)
                 (let ((entry-str (if (symbol? (car row))
                                    (symbol->string (car row))
                                    (car row)))
                       (target-str (if (symbol? (cadr row))
                                     (symbol->string (cadr row))
                                     (cadr row))))
                   (agentic-ai-lab-cedar-policy
                    (string-append "marlin.ascent.forbid.exfil." entry-str "." target-str)
                    (string-append
                     "forbid (principal, action, resource == Marlin::Resource::\"" target-str
                     "\");"))))
               exfil-rows))
         (ascent-scope-guard-policies
          (if (pair? exfil-rows)
            (list
             (agentic-ai-lab-cedar-policy
              "marlin.ascent.forbid.scope.external-unless-declassified"
              "forbid (principal, action, resource in Marlin::Scope::\"external\") unless { context.declassified == true };"))
            '())))
    (append baseline-policies
            ascent-fenced-policies
            ascent-tool-policies
            ascent-exfil-policies
            ascent-scope-guard-policies)))

;;; Fail-closed higher-order synthesis gate: constructs a proof-bound
;;; `CedarAuthoritySnapshot` + its runtime boundary hash projection ONLY IF:
;;;   1. POO `AgenticAILabGovernanceAssessment` has zero unresolved blocking threats;
;;;   2. ASCENT CaMeL taint-path proof has zero un-sanitized alerts (`clean? == #t`);
;;;   3. ASCENT delegation/scope/breaker fixpoint has zero scope exfiltrations;
;;;   4. Bi-Temporal Causal Cut is complete, replay-valid, and free of forbidden ancestors.
(def (synthesize-marlin-cedar-authority-snapshot
      composition-id profile-ids
      governance-receipt taint-receipt fixpoint-receipt temporal-receipt
      revocation-epoch: (revocation-epoch 1)
      policy-revision: (policy-revision 1)
      generation: (generation 1)
      capabilities: (capabilities
                     (list (agentic-ai-lab-cedar-runtime-capability
                            "Marlin::Action::\"dispatch_tool\"" 1
                            source-admission-required?: #t))))
  (let* ((gov-ok? (.ref governance-receipt 'handoff-ready?))
         (taint-ok? (.ref taint-receipt 'clean?))
         (exfil-ok? (null? (.ref fixpoint-receipt 'scope-exfiltration-alerts)))
         (temporal-ok? (.ref temporal-receipt 'admitted?))
         (reasons
          (append
           (if gov-ok? '() '(unresolved-governance-threats))
           (if taint-ok? '() '(ascent-camel-taint-alert))
           (if exfil-ok? '() '(ascent-scope-exfiltration-alert))
           (if temporal-ok? '() '(temporal-causal-cut-rejected)))))
    (if (pair? reasons)
      (.o kind: 'marlin.cedar-authority-synthesis-receipt.v1
          admitted?: #f
          rejection-reasons: reasons
          snapshot: #f
          runtime-projection: #f
          runtime-executed?: #f)
      (let* ((policy-list (synthesize-cedar-policies-from-ascent fixpoint-receipt))
             (schema-doc (agentic-ai-lab-cedar-schema
                          "{\"Marlin\":{\"entityTypes\":{\"Actor\":{},\"Role\":{},\"Resource\":{}},\"actions\":{}}}"))
             (entities-doc (agentic-ai-lab-cedar-entities "[]"))
             (origin-digest (sha256-digest (list 'marlin.profile-origin profile-ids)))
             (profile-digest (sha256-digest (list 'marlin.profile-bundle
                                                  (.ref governance-receipt 'assessment-digest)
                                                  (.ref taint-receipt 'proof-digest))))
             (indep-digest (sha256-digest (list 'marlin.independent-proofs
                                                (.ref fixpoint-receipt 'proof-digest)
                                                (.ref temporal-receipt 'proof-digest))))
             (cap-digest (sha256-digest (list 'marlin.capability-contract
                                              (map (lambda (c) (.ref c 'action)) capabilities))))
             (subject-digest (.ref temporal-receipt 'proof-digest))
             (proof-val
              (agentic-ai-lab-cedar-proof-binding
               composition-id
               profile-ids
               origin-digest
               profile-digest
               indep-digest
               cap-digest
               (.ref governance-receipt 'assessment-digest)
               subject-digest
               (list "poo-governance-assessment"
                     "gerbil-ascent-camel-taint"
                     "gerbil-ascent-delegation-scope-fixpoint"
                     "agentic-ai-lab-bitemporal-causality")))
             (auth-ctx
              (agentic-ai-lab-cedar-authority-context
               "marlin.backend.authority"
               "marlin.kernel.side-effects"
               generation
               profile-digest
               1
               policy-revision
               revocation-epoch))
             (snapshot-val
              (agentic-ai-lab-cedar-authority-snapshot
               auth-ctx proof-val policy-list schema-doc entities-doc capabilities))
             (runtime-proj (agentic-ai-lab-cedar-authority-snapshot->runtime snapshot-val)))
        (.o kind: 'marlin.cedar-authority-synthesis-receipt.v1
            admitted?: #t
            rejection-reasons: '()
            snapshot: snapshot-val
            policies: policy-list
            proof-binding: proof-val
            runtime-projection: runtime-proj
            runtime-executed?: #f)))))

(def (make-marlin-cedar-effect-request principal action resource context-obj
                                       mediation-outcome payload-bytes
                                       sequence: (seq 1))
  (let* ((receipt (.ref mediation-outcome 'receipt))
         (accepted? (.ref receipt 'accepted?)))
    (unless accepted?
      (error "cannot project CedarAuthorizationRequest from rejected strict mediation receipt"
             (.ref receipt 'code)))
    (let* ((before-root (string-append "sha256:" (.ref receipt 'before-root)))
           (after-root (string-append "sha256:" (.ref receipt 'after-root)))
           (consumption (.ref receipt 'consumption))
           (sem-root (string-append "sha256:" (.ref (.ref consumption 'semantic-root) 'digest)))
           (obs-digest (string-append "sha256:" (.ref consumption 'observation-digest)))
           (intent-digest (sha256-digest (list principal action resource seq)))
           (handoff (agentic-ai-lab-cedar-runtime-handoff
                     seq payload-bytes sem-root before-root after-root obs-digest))
           (req (agentic-ai-lab-cedar-authorization-request
                 principal action resource context-obj intent-digest handoff)))
      (.o kind: 'marlin.cedar-effect-request-receipt.v1
          request: req
          runtime-projection: (agentic-ai-lab-cedar-authorization-request->runtime req)
          runtime-executed?: #f))))
