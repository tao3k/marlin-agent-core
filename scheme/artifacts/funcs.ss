;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Durable journal exchange and unified facade for Marlin GitOps Artifacts.
;;;
;;; Module layout:
;;;   - `admit.ss`:          Organization & Artifact admission + SoD validation
;;;   - `org-projection.ss`: Bidirectional Org-Contract rendering & AST inspection
;;;   - `layout.ss`:         Multi-file directory planning, materialization & layout
;;;   - `funcs.ss`:          Durable journal exchange & unified re-export facade

(import (only-in :clan/poo/object .get .o)
        (only-in :std/list/list filter-map)
        (only-in :marlin-agent-core/interface LabDurableJournal)
        (only-in "./objects.ss" DefaultArtifactCatalog)
        (only-in "./admit.ss" admit-artifact-record normalize-committed-row)
        (only-in "./org-projection.ss" project-context-org inspect-context-org)
        (only-in "./layout.ss"
                 plan-artifact-directory
                 validate-artifact-directory
                 materialize-artifact-directory!
                 artifacts-project-workspace-layout))
(export artifacts-admit-record
        artifacts-project-context-org
        artifacts-inspect-context-org
        artifacts-plan-artifact-directory
        artifacts-materialize-artifact-directory!
        artifacts-validate-artifact-directory
        artifacts-project-workspace-layout
        artifacts-exchange)

(def (record! journal record)
  (def id ((.get LabDurableJournal hash) ((.get LabDurableJournal pack) record)))
  (unless ((.get LabDurableJournal get) journal id)
    ((.get LabDurableJournal receive!) journal id record)
    ((.get LabDurableJournal begin!) journal id)
    ((.get LabDurableJournal put!) journal id record)
    ((.get LabDurableJournal commit!) journal)))

(def (recover-context journal (catalog DefaultArtifactCatalog))
  (def committed
    (filter-map
     (lambda (row)
       (and (equal? (.get row status) "applied")
            (eq? (.get row payload kind) 'marlin.artifact)
            (normalize-committed-row catalog row)))
     ((.get LabDurableJournal rows) journal)))
  (def source (project-context-org catalog committed))
  (def inspected (inspect-context-org catalog source))
  (def parsed-by-id (make-hash-table test: equal?))
  (for-each
   (lambda (entry) (hash-put! parsed-by-id (.get entry id) (.get entry payload)))
   (.get inspected artifacts))
  (unless (= (hash-length parsed-by-id) (length committed))
    (error "Missing Org artifact records"))
  (def ordered-digests
    (map
     (lambda (row)
       (let* ((id (.get row id))
              (expected (.get row payload))
              (parsed (hash-get parsed-by-id id))
              (raw ((.get LabDurableJournal get) journal id)))
         (unless (and raw parsed
                      (equal? (.get parsed digest) (.get expected digest))
                      (equal? (.get parsed commit) (.get expected commit))
                      (eq? (.get parsed artifact-kind) (.get expected artifact-kind))
                      (eq? (.get parsed collection) (.get expected collection))
                      (eq? (.get parsed producer) (.get expected producer)))
           (error "Org reference differs from the committed artifact" id))
         (.get expected digest)))
     committed))
  (vector source (list->vector ordered-digests)))

(def artifacts-admit-record admit-artifact-record)
(def artifacts-project-context-org project-context-org)
(def artifacts-inspect-context-org inspect-context-org)
(def artifacts-plan-artifact-directory plan-artifact-directory)
(def artifacts-materialize-artifact-directory! materialize-artifact-directory!)
(def artifacts-validate-artifact-directory validate-artifact-directory)

(def (artifacts-exchange request)
  (def (with-journal path action)
    (def journal ((.get LabDurableJournal open) path))
    (dynamic-wind void
      (lambda () ((.get LabDurableJournal verify!) journal) (action journal))
      (lambda () ((.get LabDurableJournal close!) journal))))
  (match request
    (#('workspace-layout)
     (artifacts-project-workspace-layout DefaultArtifactCatalog))
    (#('workspace-layout catalog)
     (artifacts-project-workspace-layout catalog))
    (#('restore path)
     (with-journal path (cut recover-context <> DefaultArtifactCatalog)))
    (#('restore path catalog)
     (with-journal path (cut recover-context <> catalog)))
    (#('record path kind commit worktree digest)
     (def record (admit-artifact-record
                  DefaultArtifactCatalog
                  (.o kind commit worktree digest)))
     (with-journal path
       (lambda (journal)
         (record! journal record)
         (recover-context journal DefaultArtifactCatalog))))
    (#('record-governed path spec)
     (def record (admit-artifact-record DefaultArtifactCatalog spec))
     (with-journal path
       (lambda (journal)
         (record! journal record)
         (recover-context journal DefaultArtifactCatalog))))
    (#('record-governed path spec catalog)
     (def record (admit-artifact-record catalog spec))
     (with-journal path
       (lambda (journal)
         (record! journal record)
         (recover-context journal catalog))))
    (else (error "Invalid artifact request"))))
