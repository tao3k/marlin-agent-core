;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Boundary: Module owns Marlin Gerbil policy and runtime contracts for agent edits.
;;; Aggregated Gerbil runtime test entrypoint.

(import "../yanxu/Marlin/policy/yuanxu-policy-test"
        "yuanxu-design165-integration-test"
        "../yanxu/Marlin/brief-to-draft/brief-to-draft-options-test"
        "../yanxu/Marlin/envrc/envrc-test"
        "../yanxu/Marlin/ui/ui-workbench-test"
        "../yanxu/Marlin/emacs/helm/ui-helm-test"
        "../yanxu/Marlin/ui-mygo/ui-mygo-test"
        "../yanxu/Marlin/emacs/workspaces/ui-workspaces-test"
        "../yanxu/Marlin/ui-bridge/ui-bridge-test"
        "../yanxu/Marlin/emacs/core/ui-emacs-test"
        "../yanxu/Marlin/emacs/magit/ui-magit-test"
        "../yanxu/Marlin/emacs/modeline/ui-modeline-test"
        "../yanxu/Marlin/emacs/modes/ui-modes-test"
        "../yanxu/Marlin/emacs/core/emacs-profiles-test"
        "../yanxu/Marlin/ui/task-workbench-tabs-test"
        "../yanxu/Marlin/ui/end-to-end-task-workflow-test"
        "../yanxu/Marlin/context-system/context-org-contract-test"
        "../yanxu/Marlin/context-system/context-org-boundary-test"
        "../yanxu/Marlin/context-system/context-progressive-dispatch-test"
        "../yanxu/Marlin/context-system/context-durable-orchestrator-test"
        "../yanxu/Marlin/artifacts/artifacts-gitops-catalog-test"
        "../yanxu/Marlin/context-system/git-worktree-context-test"
        "../yanxu/Marlin/context-system/context-batch-test"
        "../yanxu/Marlin/context-system/context-causal-test"
        "../yanxu/Marlin/deck-runtime/deck-runtime-test"
        "../yanxu/Marlin/deck-runtime/deck-runtime-loop-graph-test"
        "../yanxu/Marlin/policy/graph-loop-continuation-abi-projection-test"
        "../yanxu/Marlin/graph-engine/graph-engine-test"
        "../yanxu/Marlin/graph-engine/graph-engine-c-abi-test"
        "../yanxu/Marlin/graph-engine/graph-engine-governed-context-test"
        "../yanxu/Marlin/policy/governance-policy-test"
        "../yanxu/Marlin/policy/graph-kv-routing-test"
        "../yanxu/Marlin/policy/agent-policy-routing-abi-projection-test"
        "../yanxu/Marlin/ast-style/ast-style-test"
        "scheme-arch-guard-test")

(export yuanxu-design165-integration-test
        brief-to-draft-options-test
        marlin-ui-helm-test
        ui-mygo-test
        ui-workspaces-test
        ui-bridge-test
        ui-emacs-test
        ui-magit-test
        ui-modeline-test
        ui-modes-test
        emacs-profiles-test
        task-workbench-tabs-test
        end-to-end-task-workflow-test
        context-progressive-dispatch-test
        context-durable-orchestrator-test
        artifacts-gitops-catalog-test
        git-worktree-context-test
        marlin-graph-engine-test
        marlin-graph-engine-c-abi-test
        marlin-graph-engine-governed-context-test
        marlin-governance-policy-test
        marlin-graph-kv-routing-test
        ast-style-test
        scheme-arch-guard-test)
