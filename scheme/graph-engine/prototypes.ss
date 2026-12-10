;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; POO prototypes and projection identity constants for Marlin's GraphEngine
;;; boundary (`SCM-POO-001`: prototypes stay out of `funcs.ss`).

(import (only-in :clan/poo/object .def))

(export +marlin-projection-package+
        +marlin-projection-object-system+
        +marlin-compiled-loop-graph-type-id+
        +marlin-compiled-loop-graph-schema-id+
        +marlin-loop-continuation-type-id+
        +marlin-loop-continuation-schema-id+
        MarlinLoopContinuation.
        MarlinCompiledLoopGraph.
        MarlinGovernedContextResult.)

(def +marlin-projection-package+ "marlin-agent-core")
(def +marlin-projection-object-system+ "gerbil-poo")
(def +marlin-compiled-loop-graph-type-id+ "marlin.deck-runtime.compiled-loop-graph")
(def +marlin-compiled-loop-graph-schema-id+ "marlin.deck-runtime.compiled-loop-graph.v1")
(def +marlin-loop-continuation-type-id+ "marlin.agent.gerbil-loop-continuation")
(def +marlin-loop-continuation-schema-id+ "marlin.agent.gerbil_loop_graph_continuation.v1")

(.def MarlinLoopContinuation.
  type_id: +marlin-loop-continuation-type-id+
  schema_id: +marlin-loop-continuation-schema-id+)

(.def MarlinCompiledLoopGraph.
  type_id: +marlin-compiled-loop-graph-type-id+
  schema_id: +marlin-compiled-loop-graph-schema-id+
  object_system: +marlin-projection-object-system+
  package: +marlin-projection-package+
  module: ":marlin-agent-core/graph-engine/funcs")

(.def MarlinGovernedContextResult.
  kind: 'marlin.graph-engine.governed-context.v1
  runtime-executed?: #f)
