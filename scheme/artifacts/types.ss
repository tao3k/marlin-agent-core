;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

(import (only-in :clan/poo/object .cc)
        (only-in :clan/poo/type Bool Fun List Nullable Object Pair Record String Symbol Type.))
(export ArtifactRoleContract
        ArtifactAgentContract
        ArtifactOrganizationContract
        ArtifactKindContract
        ArtifactKindsContract
        ArtifactDomainContract
        ArtifactCollectionContract
        ArtifactWorkspaceLayoutContract
        ArtifactCatalogContract
        ArtifactExchangeRequest
        ArtifactProjection
        ArtifactsContract)

(def SymbolListType (List Symbol))
(def SodPairType (Pair Symbol Symbol))

(def ArtifactRoleContract
  (Record identity: [String]
          title: [String]
          capabilities: [SymbolListType]
          review-eligible?: [Bool]))

(def ArtifactAgentContract
  (Record identity: [String]
          role: [Symbol]
          parent: [(Nullable Symbol)]
          domains: [SymbolListType]))

(def ArtifactOrganizationContract
  (Record identity: [String]
          roles: [Object]
          agents: [Object]
          sod-pairs: [(List SodPairType)]))

(def ArtifactKindContract
  (Record kind: [Symbol]
          media: [Symbol]
          collection: [Symbol]
          required-capability: [Symbol]
          review-required?: [Bool]
          contract-id: [String]))

(def ArtifactKindsContract
  (Record git-patch: [ArtifactKindContract]
          test-receipt: [ArtifactKindContract]))

(def ArtifactDomainContract
  (Record identity: [Symbol]
          path: [String]
          worktree-scope: [Symbol]))

(def ArtifactCollectionContract
  (Record identity: [Symbol]
          domain: [Symbol]
          directory: [String]
          index-file: [String]
          contract-id: [String]
          allowed-kinds: [SymbolListType]))

(def ArtifactWorkspaceLayoutContract
  (Record session-db: [String]
          context-db: [String]
          search-dir: [String]
          process-ledger-suffix: [String]
          project-prefix: [String]
          session-prefix: [String]
          default-session: [String]
          default-agent-key: [Symbol]))

(def ArtifactCatalogContract
  (Record identity: [String]
          project: [String]
          contract-id: [String]
          contract-revision: [String]
          organization: [ArtifactOrganizationContract]
          domains: [Object]
          collections: [Object]
          kinds: [ArtifactKindsContract]
          workspace-layout: [ArtifactWorkspaceLayoutContract]))

(def ArtifactExchangeRequest (.cc Type. .element?: vector?))
(def ArtifactProjection (.cc Type. .element?: vector?))

(def ArtifactsContract
  (.cc (Record prototypes: [Object]
               kinds: [ArtifactKindsContract]
               organization: [ArtifactOrganizationContract]
               catalog: [ArtifactCatalogContract]
               admit-record: [(Fun Object <- ArtifactCatalogContract Object)]
               project-context-org: [(Fun String <- ArtifactCatalogContract (List Object))]
               inspect-context-org: [(Fun Object <- ArtifactCatalogContract String)]
               plan-artifact-directory: [(Fun Object <- ArtifactCatalogContract (List Object))]
               materialize-artifact-directory!: [(Fun Object <- ArtifactCatalogContract (List Object) String)]
               validate-artifact-directory: [(Fun Object <- String)]
               project-workspace-layout: [(Fun ArtifactProjection <- ArtifactCatalogContract)]
               exchange: [(Fun ArtifactProjection <- ArtifactExchangeRequest)])
       identity: 'marlin/artifacts))
