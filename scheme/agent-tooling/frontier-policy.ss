;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Marlin Host POO Composition over `agentic-ai-lab`'s Evidence-Chain &
;;; Bi-Temporal Frontier Library (`scheme/tooling/frontier-policy.ss`).
;;;
;;; Strict 4-Layer Boundary:
;;;   - `agentic-ai-lab` (`modules/evidence-assessment/evidence-chain-frontier.ss`)
;;;     owns the pure ASCENT + Bi-Temporal Evidence-Chain Library & policy prototype
;;;     (`EvidenceChainFrontierPolicy.`, `reconcile-evidence-chain-frontier`).
;;;   - `marlin-agent-core` composes `agentic-ai-lab`'s prototype via POO `.mix`,
;;;     adding ONLY host-side dossier directory configuration (`prior-dossier-dirs`),
;;;     and invokes `agentic-ai-lab` inside Marlin's Scheme VM.
;;;   - `lambda-aitia` supplies raw deterministic Git blob & prior-artifact
;;;     observations (no duplicated evidence-chain reasoning authority).
;;;   - `deterministic-engineering-qnt` (DE) owns ONLY DE formal libraries,
;;;     Org contracts, and DE verification sub-agents.

(import (only-in :clan/poo/object .mix .o .ref)
        (only-in :clan/poo/type Type. define-type element?)
        (only-in :std/encoding/json json->string)
        (only-in :tao3k/agentic-ai-lab/modules/evidence-assessment/evidence-chain-frontier
                 EvidenceChainFrontierPolicy.
                 evidence-chain-frontier-policy?
                 reconcile-evidence-chain-frontier))

(export FrontierDedupPolicyContract
        FrontierDedupPolicy.
        DefaultFrontierDedupPolicy
        IncrementalAuditFrontierPolicy
        default-case-cache-dir
        case-dossier-dir
        extend-frontier-policy
        frontier-policy->hash
        frontier-policy->json
        reconcile-evidence-chain-frontier)

;; External audit case / dossier cache root (never store generated DET-*.org inside DE library).
;; Resolution order: $AITIA_CASE_CACHE_DIR -> $XDG_CACHE_HOME/aitia/cases -> $HOME/.cache/aitia/cases.
(def (default-case-cache-dir)
  (let ((explicit (getenv "AITIA_CASE_CACHE_DIR" #f)))
    (if (and (string? explicit) (> (string-length explicit) 0))
      explicit
      (let ((xdg (getenv "XDG_CACHE_HOME" #f)))
        (if (and (string? xdg) (> (string-length xdg) 0))
          (string-append xdg "/aitia/cases")
          (let ((home (getenv "HOME" "/tmp")))
            (string-append home "/.cache/aitia/cases")))))))

(def (case-dossier-dir case-id)
  (string-append (default-case-cache-dir) "/" case-id "/dossiers"))

(define-type (FrontierDedupPolicyContract @ Type.)
  .element?:
  (lambda (x)
    (and (evidence-chain-frontier-policy? x)
         (let ((dirs (.ref x 'prior-dossier-dirs)))
           (and (list? dirs) (andmap string? dirs))))))

;; Compose directly on top of `agentic-ai-lab`'s `EvidenceChainFrontierPolicy.`!
(def FrontierDedupPolicy.
  (.o (:: @ EvidenceChainFrontierPolicy.)
      prior-dossier-dirs: '()))

(def DefaultFrontierDedupPolicy
  (.o (:: @ FrontierDedupPolicy.)))

(def IncrementalAuditFrontierPolicy
  (.o (:: @ FrontierDedupPolicy.)
      prior-dossier-dirs: '()
      skip-covered-unchanged?: #t
      reopen-on-digest-change?: #t
      reopen-on-dirty?: #t
      propagate-bitemporal-mutations?: #t
      forbid-backtracking?: #t
      require-strong-refutation-evidence?: #t
      require-strong-evidence-for-all?: #f
      exit-gate-target-pct: 90))

(def (extend-frontier-policy base-policy override-obj)
  (let ((merged (.mix override-obj base-policy)))
    (unless (element? FrontierDedupPolicyContract merged)
      (error "Invalid Marlin FrontierDedupPolicy extension" merged))
    merged))

(def (frontier-policy->hash cfg)
  (unless (element? FrontierDedupPolicyContract cfg)
    (error "Invalid Marlin FrontierDedupPolicy" cfg))
  (hash (priorDossierDirs (list->vector (.ref cfg 'prior-dossier-dirs)))
        (skipCoveredUnchanged (.ref cfg 'skip-covered-unchanged?))
        (reopenOnDigestChange (.ref cfg 'reopen-on-digest-change?))
        (reopenOnDirty (.ref cfg 'reopen-on-dirty?))
        (propagateBitemporalMutations (.ref cfg 'propagate-bitemporal-mutations?))
        (forbidBacktracking (.ref cfg 'forbid-backtracking?))
        (requireStrongRefutationEvidence (.ref cfg 'require-strong-refutation-evidence?))
        (requireStrongEvidenceForAll (.ref cfg 'require-strong-evidence-for-all?))
        (exitGateTargetPct (.ref cfg 'exit-gate-target-pct))))

(def (frontier-policy->json cfg)
  (json->string (frontier-policy->hash cfg)))
