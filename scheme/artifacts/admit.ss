;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Pure Organization & GitOps Artifact admission rules, separation-of-duties
;;; checks, and canonical committed-row normalization.

(import (only-in :clan/poo/object .alist/sort .call .get .o .ref .slot? object?)
        (only-in :std/crypto/digest sha256)
        (only-in :std/encoding/hex hex-encode)
        (only-in :std/list/list filter-map find)
        (only-in :std/string/misc string-trim)
        (only-in :marlin-agent-core/interface LabDurableJournal)
        (only-in :marlin-agent-core/context-system/org-contract
                 marlin-context-org-contract-source))
(export nonempty-text?
        hex-id?
        sha256-hex
        opt-slot
        ordered-entries
        symbols->csv
        csv->symbols
        admit-organization!
        admit-artifact-record
        normalize-committed-row)

(def (nonempty-text? v)
  (and (string? v) (< 0 (string-length v) 512)))

(def (hex-id? value lengths)
  (and (string? value) (memv (string-length value) lengths)
       (andmap (lambda (char)
                 (or (char<=? #\0 char #\9) (char<=? #\a char #\f)))
               (string->list value))))

(def (sha256-hex text)
  (hex-encode (sha256 (string->utf8 text))))

(def (opt-slot obj key default)
  (if (and (object? obj) (.slot? obj key))
    (.ref obj key)
    default))

(def (ordered-entries catalog preferred-keys)
  (let* ((pairs (.alist/sort catalog))
         (preferred (filter-map (lambda (k) (assq k pairs)) preferred-keys))
         (extras (filter (lambda (kv) (not (memq (car kv) preferred-keys))) pairs)))
    (append preferred extras)))

(def (symbols->csv syms)
  (if (null? syms) ""
    (let loop ((rest (cdr syms)) (acc (symbol->string (car syms))))
      (if (null? rest) acc
        (loop (cdr rest) (string-append acc "," (symbol->string (car rest))))))))

(def (csv->symbols text)
  (if (or (not (string? text)) (string-empty? (string-trim text)))
    '()
    (let loop ((chars (string->list text)) (cur '()) (acc '()))
      (cond
       ((null? chars)
        (let (s (string-trim (list->string (reverse cur))))
          (reverse (if (string-empty? s) acc (cons (string->symbol s) acc)))))
       ((char=? (car chars) #\,)
        (let (s (string-trim (list->string (reverse cur))))
          (loop (cdr chars) '() (if (string-empty? s) acc (cons (string->symbol s) acc)))))
       (else (loop (cdr chars) (cons (car chars) cur) acc))))))

(def (admit-organization! org)
  (let ((roles (.get org roles))
        (agents (.get org agents)))
    (for-each
     (lambda (kv)
       (let loop ((key (car kv)) (seen '()))
         (when (memq key seen)
           (error "Cyclic Organization Agent hierarchy" key))
         (unless (.slot? agents key)
           (error "Unknown parent Agent in Organization" key))
         (let* ((agent (.ref agents key))
                (role-key (.get agent role))
                (parent (.get agent parent)))
           (unless (.slot? roles role-key)
             (error "Agent references undeclared Organization Role" key role-key))
           (when parent
             (unless (symbol? parent)
               (error "Organization Agent parent must be a symbol or #f" key parent))
             (loop parent (cons key seen))))))
     (.alist/sort agents))))

(def (incompatible-sod-roles? sod-pairs prod-role rev-role)
  ;; `sod-pairs` declares valid separation pairs or explicit forbidden overlaps;
  ;; same-agent review is always forbidden, and reviewer role must be review-eligible.
  (and (list? sod-pairs)
       (eq? prod-role rev-role)
       (find (lambda (p) (and (pair? p) (eq? (car p) prod-role) (eq? (cdr p) rev-role)))
             sod-pairs)))

(def (admit-artifact-record catalog spec)
  (unless (and (object? catalog) (object? spec))
    (error "Artifact admission requires POO catalog and record specification"))
  (let ((org (.get catalog organization))
        (kinds (.get catalog kinds))
        (domains (.get catalog domains))
        (collections (.get catalog collections)))
    (admit-organization! org)
    (let ((raw-kind (or (opt-slot spec 'artifact-kind #f) (opt-slot spec 'kind #f))))
      (unless (and (symbol? raw-kind) (.slot? kinds raw-kind))
        (error "Undeclared Artifact kind" raw-kind))
      (let* ((kind-def (.ref kinds raw-kind))
             (artifact-kind (.get kind-def kind))
             (media (.get kind-def media))
             (collection (or (opt-slot spec 'collection #f) (.get kind-def collection)))
             (_col (unless (and (symbol? collection) (.slot? collections collection))
                     (error "Undeclared Artifact Collection" collection)))
             (col-def (.ref collections collection))
             (_allowed (unless (memq artifact-kind (.get col-def allowed-kinds))
                         (error "Artifact kind is not admitted in Collection" artifact-kind collection)))
             (domain (.get col-def domain))
             (_dom (unless (and (symbol? domain) (.slot? domains domain))
                     (error "Collection references undeclared Artifact Domain" domain)))
             (directory (string-copy (.get col-def directory)))
             (producer (or (opt-slot spec 'producer #f) 'host-operator))
             (agents (.get org agents))
             (roles (.get org roles))
             (_prod (unless (and (symbol? producer) (.slot? agents producer))
                      (error "Undeclared producer Agent" producer)))
             (prod-def (.ref agents producer))
             (owner-role (.get prod-def role))
             (prod-role-def (.ref roles owner-role))
             (reviewer (opt-slot spec 'reviewer #f))
             (commit (opt-slot spec 'commit #f))
             (worktree (opt-slot spec 'worktree #f))
             (digest (opt-slot spec 'digest #f))
             (org-body (opt-slot spec 'org-body #f)))
        (unless (memq domain (.get prod-def domains))
          (error "Producer Agent outside Collection domain" producer domain))
        (unless (memq (.get kind-def required-capability) (.get prod-role-def capabilities))
          (error "Producer Role lacks required capability"
                 owner-role (.get kind-def required-capability)))
        (when (and (.get kind-def review-required?) (not reviewer))
          (error "Artifact kind requires independent Reviewer Agent" artifact-kind))
        (when reviewer
          (unless (and (symbol? reviewer) (.slot? agents reviewer))
            (error "Undeclared reviewer Agent" reviewer))
          (when (eq? reviewer producer)
            (error "Separation-of-duties violation: self-review refused" producer))
          (let* ((rev-def (.ref agents reviewer))
                 (rev-role (.get rev-def role))
                 (rev-role-def (.ref roles rev-role)))
            (when (equal? (.get rev-def identity) (.get prod-def identity))
              (error "Separation-of-duties violation: shared Agent identity" producer reviewer))
            (unless (.get rev-role-def review-eligible?)
              (error "Reviewer Role is not review-eligible" rev-role))
            (unless (memq domain (.get rev-def domains))
              (error "Reviewer Agent outside Collection domain" reviewer domain))
            (when (incompatible-sod-roles? (.get org sod-pairs) owner-role rev-role)
              (error "Separation-of-duties role conflict" owner-role rev-role))))
        (unless (and (hex-id? commit '(40 64))
                     (nonempty-text? worktree)
                     (hex-id? digest '(64)))
          (error "Invalid artifact commit, worktree, or sha256 digest"))
        (when org-body
          (unless (and (string? org-body) (equal? (sha256-hex org-body) digest))
            (error "Org artifact body sha256 does not match digest"))
          (let (cut (marlin-context-org-contract-source
                     (.o identity: (.get col-def index-file) generation: 1 source: org-body)))
            (unless (equal? (.get cut contract-identity) (.get kind-def contract-id))
              (error "Org artifact body CONTRACT_ID mismatch"
                     (.get cut contract-identity) (.get kind-def contract-id)))))
        (let ((kind 'marlin.artifact)
              (commit (string-copy commit))
              (worktree (string-copy worktree))
              (digest (string-copy digest))
              (producer-agent (string-copy (.get prod-def identity)))
              (reviewer-agent (and reviewer (string-copy (.get (.ref agents reviewer) identity))))
              (reviewer-role (and reviewer (.get (.ref agents reviewer) role)))
              (contract-id (string-copy (.get kind-def contract-id))))
          (.o kind artifact-kind media collection domain directory
              commit worktree digest
              producer producer-agent owner-role
              reviewer reviewer-agent reviewer-role
              contract-id))))))

(def (normalize-committed-row catalog entry)
  (cond
   ((and (object? entry) (.slot? entry 'id) (.slot? entry 'payload))
    (let ((id (string-copy (.get entry id)))
          (payload (admit-artifact-record catalog (.get entry payload))))
      (.o id payload)))
   ((object? entry)
    (let* ((payload (admit-artifact-record catalog entry))
           (id (.call LabDurableJournal hash (.call LabDurableJournal pack payload))))
      (.o id payload)))
   (else (error "Invalid committed artifact row" entry))))
