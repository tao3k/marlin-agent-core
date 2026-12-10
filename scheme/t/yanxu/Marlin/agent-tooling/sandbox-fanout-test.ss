;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

(import (only-in :clan/poo/object .cc .def .get .ref .slot?)
        (only-in :clan/poo/mop .new/checked)
        (only-in :clan/poo/type element?)
        (only-in :std/string/misc string-contains)
        (only-in :marlin-agent-core/init marlin-agent-core.init.exports)
        (only-in :marlin-agent-core/interface
                 FanoutScenarioContract SharedContextBinding. BarrierWritebackContract.)
        (only-in :marlin-agent-core/agent-tooling/types
                 ToolCapabilityIdType
                 NativeToolDeclarations)
        (only-in :marlin-agent-core/agent-tooling/objects
                 AitiaReviewToolDeclaration
                 ToolingCatalogValue
                 ToolingCatalogWithAitiaReviewValue)
        (only-in :marlin-agent-core/agent-tooling/funcs
                 deftool
                 extend-tooling-catalog
                 project-tool
                 project-tooling)
        (only-in :marlin-agent-core/agent-tooling/features/sandbox/types
                 NativeSandboxFanoutEnvelopeProjection)
        (only-in :marlin-agent-core/agent-tooling/features/sandbox/objects
                 SmokeMatrixNonoProfile.
                 BenchmarkSweepNonoProfile.
                 SandboxFanoutToolDeclaration
                 ToolingCatalogWithSandboxFanoutValue))

(def tooling (.get marlin-agent-core.init.exports Marlin agent-tooling))
(def declarations ((.get tooling project)))
(def bash-decl (vector-ref declarations 0))
(def bash-desc (vector-ref bash-decl 1))
(def bash-params (vector-ref bash-decl 4))
(def bash-p0 (vector-ref bash-params 0))
(def search-decl (vector-ref declarations 1))
(def search-desc (vector-ref search-decl 1))
(def search-params (vector-ref search-decl 4))
(def search-p0 (vector-ref search-params 0))
(unless (and (eq? (.get tooling identity) 'marlin/agent-tooling)
             (= (vector-length declarations) 2)
             (eq? (vector-ref bash-decl 0) 'bash)
             (string? bash-desc)
             (string-contains bash-desc "workspace_search")
             (eq? (vector-ref bash-decl 2) 'shell)
             (eq? (vector-ref bash-decl 3) 'ask)
             (vector? bash-params)
             (= (vector-length bash-params) 1)
             (eq? (vector-ref bash-p0 0) 'command)
             (eq? (vector-ref bash-p0 1) 'string)
             (string? (vector-ref bash-p0 2))
             (eq? (vector-ref bash-p0 3) #t)
             (eq? (vector-ref bash-p0 4) #f)
             (= (vector-ref bash-decl 5) 30)
             (= (vector-ref bash-decl 6) 65536)
             ;; Unified 1:1 SearchGateway tool: workspace_search (L0 + L1 + L2)
             (eq? (vector-ref search-decl 0) 'workspace_search)
             (string? search-desc)
             (<= (string-length search-desc) 1600)
             (string-contains search-desc "(brute-search ")
             (string-contains search-desc "(file-outline ")
             (string-contains search-desc "(read-file ")
             (string-contains search-desc "(find-symbols ")
             (string-contains search-desc "(find-impact ")
             (string-contains search-desc "(find-collisions ")
             (string-contains search-desc "(find-callers ")
             (string-contains search-desc "(ascent-fragment ")
             (string-contains search-desc "(solve-placement ")
             (string-contains search-desc "(solve-resolve ")
             (string-contains search-desc "(search-choice-program ")
             (string-contains search-desc "exclude-tests?: #t")
             (string-contains search-desc "symbol:")
             (string-contains search-desc "hot-path-module")
             (string-contains search-desc "provenance?: #t")
             (not (string-contains search-desc "@sym:"))
             (eq? (vector-ref search-decl 2) 'search)
             (eq? (vector-ref search-decl 3) 'ask)
             (vector? search-params)
             (= (vector-length search-params) 1)
             (eq? (vector-ref search-p0 0) 'query)
             (eq? (vector-ref search-p0 1) 'string)
             (string? (vector-ref search-p0 2))
             (eq? (vector-ref search-p0 3) #t)
             (eq? (vector-ref search-p0 4) #f)
             (= (vector-ref search-decl 5) 15)
             (= (vector-ref search-decl 6) 65536))
  (error "selected tooling declaration changed" declarations))

;; Declarative `deftool` macro + functional catalog composition (`extend-tooling-catalog`)
(deftool WorkspaceAuditTool
  name: workspace_audit
  description: "Run a structured multi-parameter workspace audit."
  capability: search
  timeout-seconds: 20
  output-bytes: 32768
  params:
  ((query string "Primary query" required?: #t)
   (mode string "Audit mode" required?: #f enum: ("fast" "deep"))
   (threshold number "Confidence threshold" required?: #f)
   (max_hits integer "Result cap" required?: #f)
   (include_tests boolean "Include tests" required?: #f)
   (paths string-array "Scoped paths" required?: #f)))
(def custom-proj (project-tool WorkspaceAuditTool))
(def custom-params (vector-ref custom-proj 4))
(def extended-proj (project-tooling (extend-tooling-catalog ToolingCatalogValue (list WorkspaceAuditTool))))
(unless (and (eq? (vector-ref custom-proj 0) 'workspace_audit)
             (= (vector-length custom-params) 6)
             (equal? (vector-ref custom-params 0) '#(query string "Primary query" #t #f))
             (equal? (vector-ref custom-params 1) '#(mode string "Audit mode" #f #("fast" "deep")))
             (equal? (vector-ref custom-params 2) '#(threshold number "Confidence threshold" #f #f))
             (equal? (vector-ref custom-params 3) '#(max_hits integer "Result cap" #f #f))
             (equal? (vector-ref custom-params 4) '#(include_tests boolean "Include tests" #f #f))
             (equal? (vector-ref custom-params 5) '#(paths string-array "Scoped paths" #f #f))
             (= (vector-length extended-proj) 3)
             (eq? (vector-ref (vector-ref extended-proj 2) 0) 'workspace_audit))
  (error "multi-parameter deftool or extend-tooling-catalog mismatch" custom-proj))

;; P1: Extensible non-shell/search capabilities (no required string param + 0-param tool)
(deftool GitRecentCommitsTool
  name: git_recent_commits
  description: "List recent git commits with optional diffstat."
  capability: git-inspect
  params:
  ((limit integer "Maximum commits to list" required?: #t)
   (include_stats boolean "Include diffstat" required?: #f)))

(deftool WorkspaceStatusTool
  name: workspace_status
  description: "Return bounded workspace health summary."
  capability: workspace-status
  params: ())

(def extensible-proj
  (project-tooling
    (extend-tooling-catalog ToolingCatalogValue
                            (list WorkspaceAuditTool GitRecentCommitsTool WorkspaceStatusTool))))
(unless (and (element? ToolCapabilityIdType 'git-inspect)
             (element? ToolCapabilityIdType 'workspace_status)
             (not (element? ToolCapabilityIdType 'BadCap))
             (not (element? ToolCapabilityIdType '1invalid))
             (element? NativeToolDeclarations extensible-proj)
             (= (vector-length extensible-proj) 5)
             (eq? (vector-ref (vector-ref extensible-proj 3) 2) 'git-inspect)
             (= (vector-length (vector-ref (vector-ref extensible-proj 3) 4)) 2)
             (eq? (vector-ref (vector-ref extensible-proj 4) 2) 'workspace-status)
             (= (vector-length (vector-ref (vector-ref extensible-proj 4) 4)) 0))
  (error "extensible capability deftool projection failed v0.19 contract" extensible-proj))

;; P3: Declarative read-only Aitia review capability declaration & opt-in catalog
(def aitia-catalog-proj (project-tooling ToolingCatalogWithAitiaReviewValue))
(def aitia-decl (vector-ref aitia-catalog-proj 2))
(def aitia-params (vector-ref aitia-decl 4))
(unless (and (element? NativeToolDeclarations aitia-catalog-proj)
             (= (vector-length aitia-catalog-proj) 3)
             (equal? aitia-decl (project-tool AitiaReviewToolDeclaration))
             (eq? (vector-ref aitia-decl 0) 'aitia_review_step)
             (eq? (vector-ref aitia-decl 2) 'review)
             (eq? (vector-ref aitia-decl 3) 'ask)
             (= (vector-length aitia-params) 11)
             (eq? (vector-ref (vector-ref aitia-params 0) 0) 'repo)
             (eq? (vector-ref (vector-ref aitia-params 1) 0) 'base_ref)
             (eq? (vector-ref (vector-ref aitia-params 2) 0) 'plan_sexp)
             (eq? (vector-ref (vector-ref aitia-params 3) 0) 'quint_overlay_name)
             (eq? (vector-ref (vector-ref aitia-params 4) 0) 'quint_overlay_source)
             (eq? (vector-ref (vector-ref aitia-params 5) 0) 'lean_overlay_name)
             (eq? (vector-ref (vector-ref aitia-params 6) 0) 'lean_overlay_source)
             (eq? (vector-ref (vector-ref aitia-params 7) 0) 'vault_dir)
             (eq? (vector-ref (vector-ref aitia-params 8) 0) 'open_edb_summary)
             (eq? (vector-ref (vector-ref aitia-params 9) 0) 'repro_witnesses)
             (eq? (vector-ref (vector-ref aitia-params 10) 0) 'repro_witness_specs)
             (= (vector-ref aitia-decl 5) 60)
             (= (vector-ref aitia-decl 6) 131072))
  (error "AitiaReviewToolDeclaration projection failed v0.19 contract" aitia-decl))

;; P4: `(agent-tooling +sandbox)` inherits Lab `(sandbox +nono +fanout)` and
;; projects rooted C-ABI vectors with zero JSON serialization in Scheme.
(unless (and (.slot? tooling 'sandbox)
             (eq? (.get (.get tooling sandbox) feature) 'sandbox))
  (error "(agent-tooling +sandbox) feature not attached to Marlin agent-tooling"))

(def sandbox-feature (.get tooling sandbox))
(def sandbox-catalog-proj (project-tooling ToolingCatalogWithSandboxFanoutValue))
(def sandbox-tool-decl (vector-ref sandbox-catalog-proj 2))
(unless (and (element? NativeToolDeclarations sandbox-catalog-proj)
             (= (vector-length sandbox-catalog-proj) 3)
             (eq? (vector-ref sandbox-tool-decl 0) 'sandbox_fanout)
             (eq? (vector-ref sandbox-tool-decl 2) 'sandbox-fanout))
  (error "SandboxFanoutToolDeclaration projection failed" sandbox-tool-decl))

(def (make-test-worker id wid scratch . maybe-core)
  (.new/checked FanoutScenarioContract
    (scenario-id := id)
    (worker-id := wid)
    (command := "cargo")
    (args := (list "test" "--test" id))
    (scratch-dir := scratch)
    (requested-scope-level := 'scratch-only)
    (requested-network-mode := 'blocked)
    (requested-cpu-budget := 1)
    (requested-memory-mb := 1024)
    (requested-timeout-ms := 60000)
    (requested-capabilities := '(process-run filesystem-read tmpdir))
    (cpu-pin-core := (if (null? maybe-core) #f (car maybe-core)))))

(def smoke-closure (.ref SmokeMatrixNonoProfile. 'closure))
(.def (MarlinSmokeRun. @ SmokeMatrixNonoProfile.)
  scenarios: (list (make-test-worker "smoke-1" "w1" "/tmp/marlin-nono/w1")
                   (make-test-worker "smoke-2" "w2" "/tmp/marlin-nono/w2")
                   (make-test-worker "smoke-3" "w3" "/tmp/marlin-nono/w3")
                   (make-test-worker "smoke-4" "w4" "/tmp/marlin-nono/w4")
                   (make-test-worker "smoke-5" "w5" "/tmp/marlin-nono/w5"))
  shared-context: (.cc SharedContextBinding.
                       session-id: "marlin-smoke-session"
                       base-context-cut: 4
                       kv-prefix-digest: (.ref smoke-closure 'kv-prefix-digest)
                       acl-epoch: (.ref smoke-closure 'acl-epoch)
                       disclosure-floor: 'l1-summary
                       taint-check-required?: #t)
  barrier-writeback: (.cc BarrierWritebackContract.
                          expected-worker-ids: '("w1" "w2" "w3" "w4" "w5")
                          atomic-commit?: #t
                          next-context-cut: 5
                          min-disclosure-on-failure: 'l3-defeater))

(def smoke-projected ((.get sandbox-feature admit-and-project) MarlinSmokeRun.))
(unless (and (element? NativeSandboxFanoutEnvelopeProjection smoke-projected)
             (eq? (vector-ref smoke-projected 0) 'agentic-ai-lab.agent-sandbox-fanout-admission.v1)
             (equal? (vector-ref smoke-projected 1) "marlin-smoke-matrix")
             (eq? (vector-ref smoke-projected 4) 'parallel-matrix)
             (= (vector-ref smoke-projected 5) 6)
             (= (vector-ref smoke-projected 9) 5)
             (= (vector-length (vector-ref smoke-projected 15)) 5))
  (error "Marlin +sandbox rooted C-ABI fanout projection mismatch" smoke-projected))

(def bench-closure (.ref BenchmarkSweepNonoProfile. 'closure))
(.def (MarlinBenchRun. @ BenchmarkSweepNonoProfile.)
  scenarios: (list (make-test-worker "bench-a" "b1" "/tmp/marlin-bench/b1" 0)
                   (make-test-worker "bench-b" "b2" "/tmp/marlin-bench/b2" 0))
  shared-context: (.cc SharedContextBinding.
                       session-id: "marlin-bench-session"
                       base-context-cut: 1
                       kv-prefix-digest: (.ref bench-closure 'kv-prefix-digest)
                       acl-epoch: (.ref bench-closure 'acl-epoch)
                       disclosure-floor: 'l1-summary
                       taint-check-required?: #t)
  barrier-writeback: (.cc BarrierWritebackContract.
                          expected-worker-ids: '("b1" "b2")
                          atomic-commit?: #t
                          next-context-cut: 2
                          min-disclosure-on-failure: 'l3-defeater))

(def bench-projected ((.get sandbox-feature admit-and-project) MarlinBenchRun.))
(unless (and (element? NativeSandboxFanoutEnvelopeProjection bench-projected)
             (eq? (vector-ref bench-projected 4) 'serialized-pinned)
             (= (vector-ref bench-projected 5) 1)
             (= (vector-ref (vector-ref (vector-ref bench-projected 15) 0) 11) 0))
  (error "Marlin +sandbox serialized-pinned benchmark projection mismatch" bench-projected))

(displayln "TOOLING-OK")
