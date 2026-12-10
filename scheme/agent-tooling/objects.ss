;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; A catalog can be extended through POO composition; the projection shape
;;; remains stable for any host that implements the declared capability.
(import (only-in :clan/poo/object .def .get .mix .o seal-object!)
        (only-in "../search-dsl/objects.ss" WorkspaceSearchToolSpecValue))
(export ToolParam.
        ToolDeclaration.
        ToolingCatalog.
        BashToolDeclaration
        WorkspaceSearchToolDeclaration
        AitiaReviewToolDeclaration
        AitiaReviewTools.
        ToolingCatalogValue
        ToolingCatalogWithAitiaReviewValue)

;;; Declarative typed parameter prototype projected as pure Scheme values
;;; across C-ABI (zero JSON strings in Scheme).
(.def ToolParam.
  name: 'input
  type: 'string
  description: ""
  required?: #t
  enum: #f)

(def BashCommandParam
  (seal-object!
    (.mix (.o name: 'command
              type: 'string
              description: "Shell command to execute in the workspace."
              required?: #t)
          ToolParam.)))

(def SearchQueryParam
  (seal-object!
    (.mix (.o name: 'query
              type: 'string
              description: "Search DSL S-expression query."
              required?: #t)
          ToolParam.)))

(.def ToolDeclaration.
  name: 'bash
  description: "Run a Bash command in the workspace after approval (builds, tests, git, or file edits). Do NOT use bash for codebase search, rg/grep, find, or directory/file listing — ALWAYS use workspace_search first."
  capability: 'shell
  governance: 'ask
  parameters: (list BashCommandParam)
  timeout-seconds: 30
  output-bytes: 65536)

(def BashToolDeclaration (seal-object! ToolDeclaration.))

(def WorkspaceSearchToolDeclaration
  (seal-object!
    (.mix (.o name: 'workspace_search
              description: (.get WorkspaceSearchToolSpecValue summary)
              capability: 'search
              governance: 'ask
              parameters: (list SearchQueryParam)
              timeout-seconds: 15
              output-bytes: 65536)
          ToolDeclaration.)))

(def AitiaReviewRepoParam
  (seal-object!
    (.mix (.o name: 'repo
              type: 'string
              description: "Target Git/JJ repository path to review (defaults to host workspace)."
              required?: #f)
          ToolParam.)))

(def AitiaReviewBaseRefParam
  (seal-object!
    (.mix (.o name: 'base_ref
              type: 'string
              description: "Base Git revision to diff against (defaults to HEAD)."
              required?: #f)
          ToolParam.)))

(def AitiaReviewPlanSexpParam
  (seal-object!
    (.mix (.o name: 'plan_sexp
              type: 'string
              description: "Declarative (aitia-review-plan ...) S-expression with dependencies, competing hypotheses, and evidence probes."
              required?: #f)
          ToolParam.)))

(def AitiaReviewQuintOverlayNameParam
  (seal-object!
    (.mix (.o name: 'quint_overlay_name
              type: 'string
              description: "Filename for an ephemeral Quint formal overlay (e.g. AuthGateOverlay.qnt)."
              required?: #f)
          ToolParam.)))

(def AitiaReviewQuintOverlaySourceParam
  (seal-object!
    (.mix (.o name: 'quint_overlay_source
              type: 'string
              description: "Executable Quint formal overlay source with @quint-extends and @countermodel."
              required?: #f)
          ToolParam.)))

(def AitiaReviewLeanOverlayNameParam
  (seal-object!
    (.mix (.o name: 'lean_overlay_name
              type: 'string
              description: "Filename for an ephemeral Lean 4 formal overlay (e.g. AuthGateOverlay.lean)."
              required?: #f)
          ToolParam.)))

(def AitiaReviewLeanOverlaySourceParam
  (seal-object!
    (.mix (.o name: 'lean_overlay_source
              type: 'string
              description: "Standalone Lean 4 overlay source with @lean-extends, @countermodel, and zero sorry/axiom."
              required?: #f)
          ToolParam.)))

(def AitiaReviewVaultDirParam
  (seal-object!
    (.mix (.o name: 'vault_dir
              type: 'string
              description: "External sidecar vault directory outside the target repository for archived overlay receipts."
              required?: #f)
          ToolParam.)))

(def AitiaReviewOpenEdbSummaryParam
  (seal-object!
    (.mix (.o name: 'open_edb_summary
              type: 'string
              description: "Optional JSON or comma-separated ASP semantic-open-edb.v1 concurrency/security signal summary (auto-populated from WorkspaceSearchIndex when omitted)."
              required?: #f)
          ToolParam.)))

(def AitiaReviewReproWitnessesParam
  (seal-object!
    (.mix (.o name: 'repro_witnesses
              type: 'string
              description: "Optional JSON array of concrete repro witness receipts bound to contextDigest and itfTraceDigest evaluated fail-closed by Aitia ASCENT."
              required?: #f)
          ToolParam.)))

(def AitiaReviewReproWitnessSpecsParam
  (seal-object!
    (.mix (.o name: 'repro_witness_specs
              type: 'string
              description: "Optional JSON array of repro witness sandbox specs executed live by Aitia in isolated git worktrees and audited by native Gerbil Scheme G2."
              required?: #f)
          ToolParam.)))

(def AitiaReviewToolDeclaration
  (seal-object!
    (.mix (.o name: 'aitia_review_step
              description: "Execute one read-only progressive FunFlow/ASCENT SDLC review step via aitia sidecar (actionAuthorized=false). Call with empty args or repo for discovery, then submit plan_sexp, optional Quint/Lean formal overlays, ASP open_edb_summary, repro_witness_specs, and concrete repro_witnesses."
              capability: 'review
              governance: 'ask
              parameters: (list AitiaReviewRepoParam
                                AitiaReviewBaseRefParam
                                AitiaReviewPlanSexpParam
                                AitiaReviewQuintOverlayNameParam
                                AitiaReviewQuintOverlaySourceParam
                                AitiaReviewLeanOverlayNameParam
                                AitiaReviewLeanOverlaySourceParam
                                AitiaReviewVaultDirParam
                                AitiaReviewOpenEdbSummaryParam
                                AitiaReviewReproWitnessesParam
                                AitiaReviewReproWitnessSpecsParam)
              timeout-seconds: 60
              output-bytes: 131072)
          ToolDeclaration.)))

(.def ToolingCatalog. declarations: '())
(.def BashTools.
  (declarations => append (list BashToolDeclaration)))
(.def SearchTools.
  (declarations => append (list WorkspaceSearchToolDeclaration)))
(.def AitiaReviewTools.
  (declarations => append (list AitiaReviewToolDeclaration)))
(def ToolingCatalogValue
  (seal-object! (.mix SearchTools. BashTools. ToolingCatalog.)))
(def ToolingCatalogWithAitiaReviewValue
  (seal-object! (.mix AitiaReviewTools. SearchTools. BashTools. ToolingCatalog.)))
