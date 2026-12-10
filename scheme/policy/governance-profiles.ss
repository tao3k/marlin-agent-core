;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Layer 1 of the Higher-Order AI Governance Plane:
;;; canonical content-digest utility and atomic POO Governance Profiles
;;; extending `agentic-ai-lab/modules/governance`.

(import (only-in :clan/poo/object .o .ref)
        (only-in :std/crypto/digest sha256)
        (only-in :std/encoding/hex hex-encode)
        (only-in :std/list/list append-map)
        (only-in :tao3k/agentic-ai-lab/modules/governance/interface
                 AgenticAILabGovernanceProfile.
                 agentic-ai-lab-governance-threat-model
                 agentic-ai-lab-governance-evaluate))

(export sha256-digest
        make-marlin-governance-profile
        compose-governance-profiles
        evaluate-marlin-governance-profile)

;;; Canonical content-digest utility (SHA-256, `sha256:<64-hex>`).
(def (sha256-digest value)
  (string-append
   "sha256:"
   (hex-encode
    (sha256
     (string->utf8
      (call-with-output-string "" (lambda (port) (write value port))))))))

;;; Builds a contract-validated `AgenticAILabGovernanceProfile` specialized via
;;; gerbil-poo prototype inheritance (`:: @ AgenticAILabGovernanceProfile.`).
(def (make-marlin-governance-profile profile-id rev owner-name
                                     threat-model-id threat-list
                                     source-list: (source-list '())
                                     ontology-obj: (ontology-obj (.o))
                                     policies-obj: (policies-obj (.o)))
  (let ((tm (agentic-ai-lab-governance-threat-model threat-model-id threat-list)))
    (.o (:: @ AgenticAILabGovernanceProfile.)
        identity: profile-id
        revision: rev
        owner: owner-name
        ontology: ontology-obj
        policies: policies-obj
        source-assets: source-list
        threat-model: tm)))

;;; Higher-order atomic POO combinator: composes multiple independent
;;; `AgenticAILabGovernanceProfile`s into one unified Profile.
;;; Monotonicity invariant: every threat and source asset from every child
;;; profile is preserved, so composing profiles can NEVER silence an exposed
;;; high/critical threat.
(def (compose-governance-profiles composed-id composed-rev composed-owner profiles)
  (when (null? profiles)
    (error "compose-governance-profiles requires at least one governance profile"))
  (let* ((all-threats
          (append-map (lambda (p) (.ref (.ref p 'threat-model) 'threats)) profiles))
         (all-sources
          (append-map (lambda (p) (.ref p 'source-assets)) profiles))
         (member-ids
          (map (lambda (p) (.ref p 'identity)) profiles))
         (composed-model-id (string-append composed-id "/threat-model")))
    (make-marlin-governance-profile
     composed-id composed-rev composed-owner
     composed-model-id all-threats
     source-list: all-sources
     ontology-obj: (.o composed-from: member-ids)
     policies-obj: (.o composition-mode: 'monotonic-conjunction))))

;;; Evaluates a Profile via `agentic-ai-lab-governance-evaluate` and wraps the
;;; assessment with a canonical `sha256:...` digest for downstream Cedar proof binding.
(def (evaluate-marlin-governance-profile profile context-obj)
  (let* ((assessment-val (agentic-ai-lab-governance-evaluate profile context-obj))
         (unresolved-val (.ref assessment-val 'unresolved-threats))
         (ready? (.ref assessment-val 'handoff-ready?))
         (digest-val (sha256-digest
                      (list 'marlin.governance-assessment.v1
                            (.ref assessment-val 'profile-identity)
                            (.ref assessment-val 'model-identity)
                            unresolved-val
                            ready?))))
    (.o kind: 'marlin.governance.assessment-receipt.v1
        assessment: assessment-val
        handoff-ready?: ready?
        unresolved-threats: unresolved-val
        assessment-digest: digest-val
        runtime-executed?: #f)))
