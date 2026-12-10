;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; -*- Gerbil -*-
;;; Pure rooted-vector C-ABI projection & admission rules for GraphEngine
;;; (ABI version 1 flat vector schemas decoded directly by Rust
;;; `marlin-gerbil-scheme`, zero text/JSON serialization inside Scheme).

(import (only-in :clan/poo/object .ref .slot? object?))

(export +marlin-graph-engine-abi-version+
        opt-ref
        value->config-string
        non-empty-string?
        normalize-disclosure-depth
        disclosure-depth-rank
        marlin-graph-engine-project-dispatch-vector
        marlin-graph-engine-reconcile-receipt-vector
        marlin-graph-engine-project-workbench-tabs-vector
        marlin-graph-engine-project-governed-context-vector)

(def +marlin-graph-engine-abi-version+ 1)

(def +allowed-dispatch-operations+
  '(execute-frontier apply-steering converge-apex commit-settlement))

(def +allowed-scope-modes+ '(project detached))

(def +allowed-substrate-targets+ '(pure-memory sqlite-turso))

(def +terminal-actor-statuses+ '(settled failed aborted))

(def +allowed-disclosure-depths+ '(L0 L1 L2 L3))

(def +allowed-detour-modes+ '(mainline blocker-active side-quest-active))

(def (opt-ref obj key default)
  (if (and (object? obj) (.slot? obj key))
    (.ref obj key)
    default))

(def (value->config-string v)
  (cond
   ((string? v) v)
   ((symbol? v) (symbol->string v))
   ((number? v) (number->string v))
   ((boolean? v) (if v "true" "false"))
   ((not v) "none")
   (else "value")))

(def (non-empty-string? v)
  (and (string? v) (> (string-length v) 0)))

(def (normalize-disclosure-depth v)
  (cond
   ((memq v '(L0 l0 0)) 'L0)
   ((memq v '(L1 l1 1)) 'L1)
   ((memq v '(L2 l2 2)) 'L2)
   ((memq v '(L3 l3 3)) 'L3)
   ((string? v)
    (let ((u (string-upcase v)))
      (cond ((string=? u "L0") 'L0)
            ((string=? u "L1") 'L1)
            ((string=? u "L2") 'L2)
            ((string=? u "L3") 'L3)
            (else v))))
   (else v)))

(def (disclosure-depth-rank depth)
  (case depth
    ((L0) 0)
    ((L1) 1)
    ((L2) 2)
    ((L3) 3)
    (else -1)))

;;; Project a 7-slot dispatch request vector:
;;;   #(request-id task-id operation fencing-epoch scope-mode join-node-id substrate-target)
;;; into a 10-slot rooted ABI vector:
;;;   #(version admitted? request-id task-id operation fencing-epoch scope-mode join-node-id substrate-target reason)
(def (marlin-graph-engine-project-dispatch-vector input)
  (if (not (and (vector? input) (= (vector-length input) 7)))
    (vector +marlin-graph-engine-abi-version+ #f "" "" 'execute-frontier 0 'project #f 'pure-memory
            "invalid-dispatch-request-vector")
    (let ((req-id (vector-ref input 0))
          (task-id (vector-ref input 1))
          (op (vector-ref input 2))
          (epoch (vector-ref input 3))
          (scope-mode (vector-ref input 4))
          (join-node-id (vector-ref input 5))
          (substrate (vector-ref input 6)))
      (let ((reason
             (cond
              ((not (non-empty-string? req-id)) "empty-request-id")
              ((not (non-empty-string? task-id)) "empty-task-id")
              ((not (memq op +allowed-dispatch-operations+)) "unsupported-dispatch-operation")
              ((not (and (fixnum? epoch) (> epoch 0))) "invalid-fencing-epoch")
              ((not (memq scope-mode +allowed-scope-modes+)) "unsupported-scope-mode")
              ((not (or (not join-node-id) (non-empty-string? join-node-id))) "invalid-join-node-id")
              ((not (memq substrate +allowed-substrate-targets+)) "unsupported-substrate-target")
              ((and (eq? op 'apply-steering) (not join-node-id)) "steering-requires-join-node-id")
              ((and (eq? scope-mode 'detached) (eq? op 'commit-settlement))
               "detached-scope-cannot-commit-project-settlement")
              (else #f))))
        (if reason
          (vector +marlin-graph-engine-abi-version+ #f
                  (if (string? req-id) req-id "")
                  (if (string? task-id) task-id "")
                  (if (symbol? op) op 'execute-frontier)
                  (if (fixnum? epoch) epoch 0)
                  (if (symbol? scope-mode) scope-mode 'project)
                  (if (string? join-node-id) join-node-id #f)
                  (if (symbol? substrate) substrate 'pure-memory)
                  reason)
          (vector +marlin-graph-engine-abi-version+ #t
                  req-id task-id op epoch scope-mode join-node-id substrate #f))))))

;;; Reconcile an 8-slot execution receipt vector against actor state:
;;;   #(actor-task-id actor-epoch actor-status pending-steering-count
;;;     receipt-request-id receipt-task-id receipt-epoch receipt-status)
;;; Returns a 5-slot rooted ABI vector:
;;;   #(version accepted? next-epoch next-status reason)
(def (marlin-graph-engine-reconcile-receipt-vector input)
  (if (not (and (vector? input) (= (vector-length input) 8)))
    (vector +marlin-graph-engine-abi-version+ #f 0 'failed 'invalid-receipt-vector)
    (let ((actor-task-id (vector-ref input 0))
          (actor-epoch (vector-ref input 1))
          (actor-status (vector-ref input 2))
          (pending-steering (vector-ref input 3))
          (receipt-req-id (vector-ref input 4))
          (receipt-task-id (vector-ref input 5))
          (receipt-epoch (vector-ref input 6))
          (receipt-status (vector-ref input 7)))
      (cond
       ((not (and (non-empty-string? actor-task-id)
                  (non-empty-string? receipt-req-id)
                  (non-empty-string? receipt-task-id)))
        (vector +marlin-graph-engine-abi-version+ #f
                (if (fixnum? actor-epoch) actor-epoch 0)
                (if (symbol? actor-status) actor-status 'failed)
                'empty-identifier))
       ((not (string=? actor-task-id receipt-task-id))
        (vector +marlin-graph-engine-abi-version+ #f actor-epoch actor-status 'task-id-mismatch))
       ((memq actor-status +terminal-actor-statuses+)
        (vector +marlin-graph-engine-abi-version+ #f actor-epoch actor-status 'actor-already-terminal))
       ((not (and (fixnum? actor-epoch) (> actor-epoch 0)
                  (fixnum? receipt-epoch) (> receipt-epoch 0)))
        (vector +marlin-graph-engine-abi-version+ #f
                (if (fixnum? actor-epoch) actor-epoch 0)
                actor-status 'invalid-fencing-epoch))
       ((< receipt-epoch actor-epoch)
        (vector +marlin-graph-engine-abi-version+ #f actor-epoch actor-status 'stale-fencing-epoch))
       ((> receipt-epoch actor-epoch)
        (vector +marlin-graph-engine-abi-version+ #f actor-epoch actor-status 'future-fencing-epoch))
       ((not (and (fixnum? pending-steering) (>= pending-steering 0)))
        (vector +marlin-graph-engine-abi-version+ #f actor-epoch actor-status 'invalid-pending-steering))
       ((eq? receipt-status 'ok)
        (if (> pending-steering 0)
          (vector +marlin-graph-engine-abi-version+ #t (+ actor-epoch 1)
                  'waiting-steering 'awaiting-steering-convergence)
          (vector +marlin-graph-engine-abi-version+ #t (+ actor-epoch 1)
                  'running 'accepted)))
       ((eq? receipt-status 'settled)
        (if (> pending-steering 0)
          (vector +marlin-graph-engine-abi-version+ #f actor-epoch
                  actor-status 'cannot-settle-with-pending-steering)
          (vector +marlin-graph-engine-abi-version+ #t (+ actor-epoch 1)
                  'settled 'settled)))
       (else
        (vector +marlin-graph-engine-abi-version+ #t (+ actor-epoch 1)
                'failed 'execution-failed))))))

;;; Project a 3-slot Workbench tab request vector:
;;;   #(focused-task-id active-task-vectors peek-task-ids)
;;; where each active-task entry is #(task-id title status scope-mode fencing-epoch)
;;; Returns a 3-slot rooted ABI vector:
;;;   #(version focused-task-id #(tab-entry ...))
;;; with slot 0 always pinned to the Task Index and read-only peeks strictly
;;; disjoint from active task tabs.
(def (marlin-graph-engine-project-workbench-tabs-vector input)
  (let* ((focused (and (vector? input) (= (vector-length input) 3)
                       (let ((f (vector-ref input 0))) (and (non-empty-string? f) f))))
         (active-vec (if (and (vector? input) (= (vector-length input) 3)
                              (vector? (vector-ref input 1)))
                       (vector-ref input 1)
                       '#()))
         (peek-vec (if (and (vector? input) (= (vector-length input) 3)
                            (vector? (vector-ref input 2)))
                     (vector-ref input 2)
                     '#()))
         (active-seen (make-hash-table))
         (pinned-index (vector 'pinned-index "index" "Tasks" 'pinned #f 0))
         (active-tabs
          (let loop ((i 0) (acc '()))
            (if (>= i (vector-length active-vec))
              (reverse acc)
              (let ((row (vector-ref active-vec i)))
                (if (and (vector? row) (= (vector-length row) 5)
                         (non-empty-string? (vector-ref row 0))
                         (not (hash-key? active-seen (vector-ref row 0))))
                  (let* ((tid (vector-ref row 0))
                         (title (if (non-empty-string? (vector-ref row 1)) (vector-ref row 1) tid))
                         (status (if (symbol? (vector-ref row 2)) (vector-ref row 2) 'running))
                         (epoch (if (fixnum? (vector-ref row 4)) (vector-ref row 4) 1))
                         (is-focused? (and focused (string=? focused tid))))
                    (hash-put! active-seen tid #t)
                    (loop (+ i 1)
                          (cons (vector 'active-task tid title status is-focused? epoch) acc)))
                  (loop (+ i 1) acc))))))
         (peek-seen (make-hash-table))
         (peek-tabs
          (let loop ((i 0) (acc '()))
            (if (>= i (vector-length peek-vec))
              (reverse acc)
              (let ((tid (vector-ref peek-vec i)))
                (if (and (non-empty-string? tid)
                         (not (hash-key? active-seen tid))
                         (not (hash-key? peek-seen tid)))
                  (begin
                    (hash-put! peek-seen tid #t)
                    (loop (+ i 1)
                          (cons (vector 'read-only-peek tid tid 'peek #f 0) acc)))
                  (loop (+ i 1) acc)))))))
    (vector +marlin-graph-engine-abi-version+
            focused
            (list->vector (cons pinned-index (append active-tabs peek-tabs))))))

;;; Project a 10-slot governed-context request vector:
;;;   #(task-id context-cut kv-prefix-digest disclosure-depth has-active-defeater?
;;;     quarantined-count sandbox-admitted? cedar-handoff-valid? detour-mode auto-archive?)
;;; into a 13-slot rooted ABI vector:
;;;   #(version admitted? task-id context-cut kv-prefix-digest disclosure-depth
;;;     has-active-defeater? quarantined-count sandbox-admitted? cedar-handoff-valid?
;;;     detour-mode auto-archive? reason)
(def (marlin-graph-engine-project-governed-context-vector input)
  (if (not (and (vector? input) (= (vector-length input) 10)))
    (vector +marlin-graph-engine-abi-version+ #f "" 0 "" 'L0 #f 0 #f #f 'mainline #f
            "invalid-governed-context-vector")
    (let ((task-id (vector-ref input 0))
          (context-cut (vector-ref input 1))
          (kv-digest (vector-ref input 2))
          (depth (vector-ref input 3))
          (has-defeater? (vector-ref input 4))
          (quarantined (vector-ref input 5))
          (sandbox-ok? (vector-ref input 6))
          (cedar-ok? (vector-ref input 7))
          (detour-mode (vector-ref input 8))
          (auto-archive? (vector-ref input 9)))
      (let ((reason
             (cond
              ((not (non-empty-string? task-id)) "empty-task-id")
              ((not (and (fixnum? context-cut) (> context-cut 0))) "invalid-context-cut")
              ((not (non-empty-string? kv-digest)) "empty-kv-prefix-digest")
              ((not (memq depth +allowed-disclosure-depths+)) "unsupported-disclosure-depth")
              ((not (boolean? has-defeater?)) "invalid-defeater-flag")
              ((not (and (fixnum? quarantined) (>= quarantined 0))) "invalid-quarantined-count")
              ((not (boolean? sandbox-ok?)) "invalid-sandbox-flag")
              ((not (boolean? cedar-ok?)) "invalid-cedar-flag")
              ((not (memq detour-mode +allowed-detour-modes+)) "unsupported-detour-mode")
              ((not (boolean? auto-archive?)) "invalid-auto-archive-flag")
              ((and has-defeater? (< (disclosure-depth-rank depth) 3))
               "active-defeater-requires-l3-disclosure")
              ((not sandbox-ok?) "sandbox-lethal-trifecta-denied")
              ((not cedar-ok?) "invalid-cedar-policy-handoff")
              ((and (eq? detour-mode 'blocker-active) auto-archive?)
               "blocker-detour-must-disable-auto-archive")
              (else #f))))
        (if reason
          (vector +marlin-graph-engine-abi-version+ #f
                  (if (string? task-id) task-id "")
                  (if (fixnum? context-cut) context-cut 0)
                  (if (string? kv-digest) kv-digest "")
                  (if (symbol? depth) depth 'L0)
                  (and (boolean? has-defeater?) has-defeater?)
                  (if (fixnum? quarantined) quarantined 0)
                  (and (boolean? sandbox-ok?) sandbox-ok?)
                  (and (boolean? cedar-ok?) cedar-ok?)
                  (if (symbol? detour-mode) detour-mode 'mainline)
                  (and (boolean? auto-archive?) auto-archive?)
                  reason)
          (vector +marlin-graph-engine-abi-version+ #t
                  task-id context-cut kv-digest depth has-defeater?
                  quarantined sandbox-ok? cedar-ok? detour-mode auto-archive? #f))))))
