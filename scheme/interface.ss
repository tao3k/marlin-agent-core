;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Import Lab's native declarations for use inside Marlin's selected modules.
(import (only-in :clan/poo/object .get .o)
        (only-in :tao3k/agentic-ai-lab/modules/ai-agentic-context/interface Context)
        (only-in :tao3k/agentic-ai-lab/modules/funflow/interface Funflow)
        (only-in :tao3k/agentic-ai-lab/modules/funflow/durable-dag
                 FunflowNode. EffectClass. PureCAS. VerifiedEpistemic. FencedEffect.
                 WorkspaceTopology.
                 OrchestratorStrategy. ParallelFrontierStrategy.
                 TieredModelStrategy. DurableGovernedStrategy.)
        (only-in :tao3k/agentic-ai-lab/modules/durable/work
                 DurableWorkPolicy. RepoNode. WorktreeNode. TaskNode. SubTaskNode.
                 DetourNode. BlockerDetourNode. SideQuestDetourNode.
                 DetourExitState. CompletedExit. ParkedExit. CancelledExit. PromotedToTaskExit.
                 AnchorKind. MainlineStepAnchor. InvariantGateAnchor.
                 DurableWorkExports)
        (only-in :tao3k/agentic-ai-lab/modules/ai-agentic-context/features/durable/objects
                 ContextDurableExports)
        (only-in :tao3k/agentic-ai-lab/modules/temporal-causality/interface TemporalCausality)
        (only-in :tao3k/agentic-ai-lab/modules/temporal-causality/runtime/durable-journal
                 journal-open journal-close! journal-receive! journal-begin! journal-commit!
                 journal-put! journal-get journal-rows journal-verify! journal-pack journal-hash)
        (only-in :orgize/languages/org/modules/org-contract/config OrgDirectoryProfile.)
        (only-in :orgize/languages/org/modules/org-contract/directory-runtime org-directory-validate)
        (rename-in (only-in :tao3k/agentic-ai-lab/modules/gitops/interface GitOps)
                   (GitOps LabGitOps))
        (rename-in (only-in :tao3k/agentic-ai-lab/modules/sandbox/interface Sandbox)
                   (Sandbox LabSandboxModule))
        (only-in :tao3k/agentic-ai-lab/modules/sandbox/features/nono/feature
                 SandboxNonoExports)
        (only-in :tao3k/agentic-ai-lab/modules/sandbox/features/nono/profile-interface
                 nono-sandbox-profile)
        (only-in :tao3k/agentic-ai-lab/modules/sandbox/features/fanout/types
                 SandboxClosureContract FanoutScenarioContract
                 SharedContextBindingContract BarrierWritebackContract
                 FanoutPlanContract)
        (only-in :tao3k/agentic-ai-lab/modules/sandbox/features/fanout/objects
                 SandboxFanoutExports
                 SandboxClosure. FanoutScenario. SharedContextBinding.
                 BarrierWritebackContract. FanoutPlan.)
        (only-in :tao3k/agentic-ai-lab/modules/sandbox/features/fanout/funs
                 sandbox-closure-freeze sandbox-closure-derive
                 sandbox-derive-attenuated-profile sandbox-fanout-validate
                 sandbox-fanout-admit sandbox-fanout-receipt-admitted?
                 sandbox-fanout-estimate-token-savings)
        (only-in :tao3k/agentic-ai-lab/modules/module-authoring/interface
                 yuanxu-module-interface agentic-ai-lab-modules
                 agentic-ai-lab-module-closure agentic-ai-lab-module-names
                 agentic-ai-lab-module-option-schemas
                 agentic-ai-lab-module-validation-receipts))
(export LabContext LabFunflow LabDurableWork LabContextDurable
        LabTemporal LabGitOps LabSandbox LabSandboxNono LabSandboxFanout
        LabDurableJournal LabOrgDirectory
        nono-sandbox-profile
        SandboxClosure. FanoutScenario. SharedContextBinding.
        BarrierWritebackContract. FanoutPlan.
        SandboxClosureContract FanoutScenarioContract
        SharedContextBindingContract BarrierWritebackContract
        FanoutPlanContract
        sandbox-closure-freeze sandbox-closure-derive
        sandbox-derive-attenuated-profile sandbox-fanout-validate
        sandbox-fanout-admit sandbox-fanout-receipt-admitted?
        sandbox-fanout-estimate-token-savings
        FunflowNode. EffectClass. PureCAS. VerifiedEpistemic. FencedEffect.
        WorkspaceTopology.
        DurableWorkPolicy. RepoNode. WorktreeNode. TaskNode. SubTaskNode.
        DetourNode. BlockerDetourNode. SideQuestDetourNode.
        DetourExitState. CompletedExit. ParkedExit. CancelledExit. PromotedToTaskExit.
        AnchorKind. MainlineStepAnchor. InvariantGateAnchor.
        OrchestratorStrategy. ParallelFrontierStrategy.
        TieredModelStrategy. DurableGovernedStrategy.
        yuanxu-module-interface agentic-ai-lab-modules
        agentic-ai-lab-module-closure agentic-ai-lab-module-names
        agentic-ai-lab-module-option-schemas
        agentic-ai-lab-module-validation-receipts)

(def LabContext (.get Context core exports))
(def LabFunflow (.get Funflow core exports))
(def LabDurableWork DurableWorkExports)
(def LabContextDurable ContextDurableExports)
(def LabTemporal (.get TemporalCausality core exports))
(def LabSandbox (.get LabSandboxModule core exports))
(def LabSandboxNono SandboxNonoExports)
(def LabSandboxFanout SandboxFanoutExports)

(def LabDurableJournal
  (.o open: journal-open
      close!: journal-close!
      receive!: journal-receive!
      begin!: journal-begin!
      commit!: journal-commit!
      put!: journal-put!
      get: journal-get
      rows: journal-rows
      verify!: journal-verify!
      pack: journal-pack
      hash: journal-hash))

(def LabOrgDirectory
  (.o profile-prototype: OrgDirectoryProfile.
      validate: org-directory-validate))
