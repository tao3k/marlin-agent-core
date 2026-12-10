;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Boundary: Marlin `(agent-tooling +sandbox)` POO profiles inheriting directly
;;; from `agentic-ai-lab`'s `(sandbox +nono +fanout)`.
;;; Retires ad hoc `repro-sandbox.ss` in favor of declarative NONO closures.

(import (only-in :clan/poo/object .def .o object?)
        (only-in "../../../interface.ss"
                 LabSandbox LabSandboxNono LabSandboxFanout
                 SandboxClosure. FanoutScenario. SharedContextBinding.
                 BarrierWritebackContract. FanoutPlan.
                 sandbox-closure-freeze sandbox-fanout-admit
                 sandbox-fanout-estimate-token-savings)
        (only-in "../../objects.ss" ToolingCatalogValue)
        (only-in "../../funcs.ss" deftool extend-tooling-catalog)
        "funcs.ss")

(export ReproNonoProfile.
        CompilerSutNonoProfile.
        SmokeMatrixNonoProfile.
        BenchmarkSweepNonoProfile.
        SandboxFanoutToolDeclaration
        ToolingCatalogWithSandboxFanoutValue
        AgentToolingSandboxExports
        EnableAgentToolingSandbox)

;;; Replaces retired `ReproSandboxConfig.` with a declarative NONO closure profile.
(.def (ReproNonoProfile. @ SandboxClosure.)
  readonly-inputs: '(".")
  scope-level: 'readonly-closure
  network-mode: 'blocked
  private-data-present?: #t
  untrusted-input-present?: #t
  external-egress-enabled?: #f
  cpu-budget: 2
  memory-mb-budget: 2048
  timeout-ms: 60000
  acl-epoch: 1
  kv-prefix-digest: "sha256:marlin-repro-nono-v1")

;;; Replaces retired `CompilerSUTReproSandboxConfig` for heavy compiler/SUT audits.
(.def (CompilerSutNonoProfile. @ ReproNonoProfile.)
  cpu-budget: 4
  memory-mb-budget: 8192
  timeout-ms: 120000
  kv-prefix-digest: "sha256:marlin-compiler-sut-nono-v1")

;;; Canonical Marlin parallel smoke-test matrix fan-out profile (5-6+ SubAgents).
(.def (SmokeMatrixNonoProfile. @ FanoutPlan.)
  plan-id: "marlin-smoke-matrix"
  closure: (sandbox-closure-freeze
            (.o (:: @ ReproNonoProfile.)
                cpu-budget: 6
                memory-mb-budget: 6144
                timeout-ms: 180000
                kv-prefix-digest: "sha256:marlin-smoke-matrix-prefix-v1"))
  schedule-mode: 'parallel-matrix
  max-concurrency: 6
  max-process-budget: 8)

;;; Canonical Marlin serialized CPU-pinned benchmark sweep profile (`max-concurrency = 1`).
(.def (BenchmarkSweepNonoProfile. @ FanoutPlan.)
  plan-id: "marlin-benchmark-sweep"
  closure: (sandbox-closure-freeze
            (.o (:: @ CompilerSutNonoProfile.)
                cpu-budget: 2
                memory-mb-budget: 4096
                timeout-ms: 300000
                kv-prefix-digest: "sha256:marlin-benchmark-sweep-prefix-v1"))
  schedule-mode: 'serialized-pinned
  max-concurrency: 1
  max-process-budget: 4)

;;; Declarative LLM-callable tool for dynamic NONO sandbox SubAgent fan-out.
(deftool SandboxFanoutToolDeclaration
  name: sandbox_fanout
  description: "Freeze a declarative NONO sandbox closure and dynamically fan out bounded SubAgents sharing the parent SharedContext KV prefix. Use schedule_mode 'parallel-matrix' for concurrent smoke tests or 'serialized-pinned' (max_concurrency=1) for jitter-free benchmarks."
  capability: sandbox-fanout
  timeout-seconds: 300
  output-bytes: 131072
  params:
  ((plan_id string "Unique identifier for this fan-out execution plan" required?: #t)
   (schedule_mode string "Execution schedule mode" required?: #t enum: ("parallel-matrix" "serialized-pinned"))
   (max_concurrency integer "Maximum concurrent SubAgent workers (must be 1 for serialized-pinned)" required?: #t)
   (readonly_inputs string-array "Read-only input paths frozen into the NONO closure" required?: #t)
   (scenarios string-array "Ordered SubAgent scenario specifications to execute inside attenuated child sandboxes" required?: #t)
   (kv_prefix_digest string "Parent SharedContext KV prefix digest reused by all SubAgents" required?: #f)))

(def ToolingCatalogWithSandboxFanoutValue
  (extend-tooling-catalog ToolingCatalogValue (list SandboxFanoutToolDeclaration)))

(def AgentToolingSandboxExports
  (.o (feature := 'sandbox)
      (lab-sandbox := LabSandbox)
      (lab-nono := LabSandboxNono)
      (lab-fanout := LabSandboxFanout)
      (repro-profile := ReproNonoProfile.)
      (compiler-sut-profile := CompilerSutNonoProfile.)
      (smoke-matrix-profile := SmokeMatrixNonoProfile.)
      (benchmark-sweep-profile := BenchmarkSweepNonoProfile.)
      (fanout-tool := SandboxFanoutToolDeclaration)
      (catalog-with-fanout := ToolingCatalogWithSandboxFanoutValue)
      (freeze-closure := sandbox-closure-freeze)
      (admit-fanout := sandbox-fanout-admit)
      (admit-and-project := admit-and-project-sandbox-fanout)
      (estimate-token-savings := sandbox-fanout-estimate-token-savings)))

(def (EnableAgentToolingSandbox (inherited :~ object?))
  (.o (:: self inherited)
      (sandbox := AgentToolingSandboxExports)))
