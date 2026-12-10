;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Multi-file GitOps Artifact directory planning, materialization, Org
;;; Directory Contract validation, and workspace layout vector projection.

(import (only-in :clan/poo/object .get .o .ref .slot? object?)
        (only-in :std/list/list filter-map)
        (only-in :marlin-agent-core/interface LabOrgDirectory)
        (only-in "./admit.ss"
                 ordered-entries
                 admit-organization!
                 normalize-committed-row)
        (only-in "./org-projection.ss"
                 emit-artifact-headline!
                 project-context-org))
(export plan-artifact-directory
        validate-artifact-directory
        materialize-artifact-directory!
        artifacts-project-workspace-layout)

(def (render-topology-file catalog collections)
  (call-with-output-string
    (lambda (port)
      (parameterize ((current-output-port port))
        (displayln ":PROPERTIES:")
        (displayln ":ID: " (.get catalog identity) "-topology")
        (displayln ":CONTRACT_ID: context.gitops.topology.v1")
        (displayln ":CONTRACT_REVISION: 1")
        (displayln ":PROJECT_ID: " (.get catalog project))
        (displayln ":END:")
        (displayln "#+title: " (.get catalog project) " GitOps Artifact Topology")
        (displayln "#+language: en")
        (newline)
        (displayln "* Contract")
        (displayln ":PROPERTIES:")
        (displayln ":CONTRACT_ID: context.gitops.topology.v1")
        (displayln ":CONTRACT_SCOPE: document")
        (displayln ":END:")
        (newline)
        (displayln "#+begin_src scheme :org-contract")
        (displayln "(assert-org-element \"topology.file-contract\" error")
        (displayln "  (bindings")
        (displayln "   (bind file-properties (org-elements property-drawer (child-of scope))))")
        (displayln "  (org-elements node-property (child-of file-properties)")
        (displayln "                (property key \"CONTRACT_ID\")")
        (displayln "                (property value \"context.gitops.topology.v1\"))")
        (displayln "  (expect exactly 1))")
        (newline)
        (displayln "(assert-org-element \"topology.entry-sources\" error")
        (displayln "  (bindings)")
        (displayln "  (org-elements node-property (descendant-of scope)")
        (displayln "                (property key \"ENTRY_SOURCE\"))")
        (displayln "  (expect at-least 1))")
        (displayln "#+end_src")
        (for-each
         (lambda (ckv)
           (let* ((ckey (car ckv))
                  (cdef (cdr ckv))
                  (entry-rel (string-append (.get cdef directory) "/" (.get cdef index-file))))
             (newline)
             (displayln "* Collection " ckey)
             (displayln ":PROPERTIES:")
             (displayln ":ID: topo-" ckey)
             (displayln ":ARCH_COMPONENT: " (.get catalog project) "/" ckey)
             (displayln ":ENTRY_SOURCE: " entry-rel)
             (displayln ":END:")
             (displayln "Declarative GitOps Artifact collection entry.")))
         collections)))))

(def (render-collection-file catalog ckey cdef col-rows)
  (call-with-output-string
    (lambda (port)
      (parameterize ((current-output-port port))
        (displayln ":PROPERTIES:")
        (displayln ":ID: collection-" ckey "-root")
        (displayln ":CONTRACT_ID: " (.get cdef contract-id))
        (displayln ":CONTRACT_REVISION: 1")
        (displayln ":PROJECT_ID: " (.get catalog project))
        (displayln ":COLLECTION_KEY: " ckey)
        (displayln ":END:")
        (displayln "#+title: Collection " ckey)
        (displayln "#+language: en")
        (newline)
        (displayln "* Contract")
        (displayln ":PROPERTIES:")
        (displayln ":CONTRACT_ID: " (.get cdef contract-id))
        (displayln ":CONTRACT_SCOPE: document")
        (displayln ":END:")
        (newline)
        (displayln "#+begin_src scheme :org-contract")
        (displayln "(assert-org-element \"collection.file-contract\" error")
        (displayln "  (bindings")
        (displayln "   (bind file-properties (org-elements property-drawer (child-of scope))))")
        (displayln "  (org-elements node-property (child-of file-properties)")
        (displayln "                (property key \"CONTRACT_ID\")")
        (displayln "                (property value \"" (.get cdef contract-id) "\"))")
        (displayln "  (expect exactly 1))")
        (displayln "#+end_src")
        (for-each
         (lambda (r)
           (newline)
           (emit-artifact-headline!
            "*"
            (string-append (symbol->string ckey) "-" (.get r id))
            (.get r payload)))
         col-rows)))))

(def (plan-artifact-directory catalog rows)
  (let* ((normalized (map (cut normalize-committed-row catalog <>) rows))
         (index-org (project-context-org catalog normalized))
         (collections (ordered-entries (.get catalog collections)
                                       '(topology evidence work patches receipts)))
         (topo-rel "shared/topology/topology.org")
         (topo-org (render-topology-file catalog collections))
         (col-files
          (filter-map
           (lambda (ckv)
             (let* ((ckey (car ckv))
                    (cdef (cdr ckv))
                    (rel (string-append (.get cdef directory) "/" (.get cdef index-file)))
                    (col-rows (filter (lambda (r)
                                        (eq? (.get (.get r payload) collection) ckey))
                                      normalized)))
               ;; `shared/topology/topology.org` is already emitted as the canonical topology entry
               (and (not (equal? rel topo-rel))
                    (let ((path rel)
                          (content (render-collection-file catalog ckey cdef col-rows)))
                      (.o path content)))))
           collections))
         (files (cons* (.o path: "context.org" content: index-org)
                       (.o path: topo-rel content: topo-org)
                       col-files)))
    (.o index-org files)))

(def (validate-artifact-directory root-directory)
  (let* ((proto (.get LabOrgDirectory profile-prototype))
         (profile (.o (:: @ proto) directory: (string-copy root-directory))))
    ((.get LabOrgDirectory validate) profile)))

(def (materialize-artifact-directory! catalog rows root-directory)
  (let ((plan (plan-artifact-directory catalog rows)))
    (create-directory* root-directory)
    (create-directory* (path-expand "artifacts" root-directory))
    (create-directory* (path-expand "data" root-directory))
    (for-each
     (lambda (entry)
       (let (full (path-expand (.get entry path) root-directory))
         (create-directory* (path-directory full))
         (call-with-output-file full
           (lambda (port) (display (.get entry content) port)))))
     (.get plan files))
    (let (validation (validate-artifact-directory root-directory))
      (unless (and (.get validation complete?) (.get validation passed?))
        (error "Materialized GitOps Artifact directory failed Org Contract validation" validation))
      (.o plan validation))))

(def (artifacts-project-workspace-layout catalog)
  (unless (object? catalog)
    (error "Workspace layout projection requires a POO ArtifactCatalog"))
  (let* ((org (.get catalog organization))
         (_admitted (admit-organization! org))
         (layout (.get catalog workspace-layout))
         (session-db (.get layout session-db))
         (context-db (.get layout context-db))
         (search-dir (.get layout search-dir))
         (ledger-suffix (.get layout process-ledger-suffix))
         (project-id (string-append (.get layout project-prefix) (.get catalog project)))
         (default-session-id (string-append (.get layout session-prefix) (.get layout default-session)))
         (agent-key (.get layout default-agent-key))
         (agents (.get org agents)))
    (unless (and (symbol? agent-key) (.slot? agents agent-key))
      (error "Workspace layout default-agent-key is undeclared in Organization" agent-key))
    (let ((agent-id (.get (.ref agents agent-key) identity)))
      (vector session-db
              context-db
              search-dir
              ledger-suffix
              project-id
              default-session-id
              agent-id))))
