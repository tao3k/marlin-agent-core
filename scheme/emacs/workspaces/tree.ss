;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Pure recursive multi-window tree primitives and Doom persp-mode workspace
;;; lifecycle transitions (no popup routing or ABI projection).
(import (only-in :std/list/list delete-duplicates/hash filter)
        (only-in :clan/poo/object .get .o seal-object!)
        (only-in "./objects.ss" WindowLeaf. WindowSplit. Workspace. DefaultPopupRules))
(export clamp-ratio
        clamp-split-ratio
        valid-side
        valid-quit
        valid-ttl
        valid-direction
        append-unique
        make-window-leaf
        make-window-split
        leaf-node?
        split-node?
        tree-leaves
        tree-contains-id?
        tree-find-leaf
        tree-map-leaf
        tree-delete-leaf
        tree-axis-weight
        tree-balance
        tree-resize-enclosing
        tree-layout-mode
        make-workspace
        workspace-with-tree
        make-state
        find-first
        index-of-first
        str-prefix?
        find-workspace
        replace-workspace
        active-workspace
        marlin-ws-make-state
        marlin-ws-create
        marlin-ws-switch
        marlin-ws-kill
        marlin-ws-buffers
        marlin-ws-all-buffers
        marlin-ws-isolate-candidates)

(def (clamp-ratio size)
  (cond
    ((not (number? size)) 0.35)
    ((< size 0.15) 0.15)
    ((> size 0.70) 0.70)
    (else size)))

(def (clamp-split-ratio ratio)
  (cond
    ((not (number? ratio)) 0.50)
    ((< ratio 0.15) 0.15)
    ((> ratio 0.85) 0.85)
    (else ratio)))

(def (valid-side side)
  (if (memq side '(bottom right left top)) side 'bottom))

(def (valid-quit quit)
  (if (memq quit '(current other never)) quit 'current))

(def (valid-ttl ttl)
  (if (memq ttl '(ephemeral session persistent)) ttl 'ephemeral))

(def (valid-direction dir)
  (if (eq? dir 'horizontal) 'horizontal 'vertical))

(def (append-unique lst item)
  (if (member item lst)
      lst
      (append lst (list item))))

(def (make-window-leaf id buffer-name dedicated?)
  (seal-object!
    (.o (:: @ WindowLeaf.)
        (kind := 'leaf)
        (id := id)
        (buffer := buffer-name)
        (dedicated? := dedicated?))))

(def (make-window-split direction ratio first-node second-node)
  (seal-object!
    (.o (:: @ WindowSplit.)
        (kind := 'split)
        (direction := (valid-direction direction))
        (ratio := (clamp-split-ratio ratio))
        (first := first-node)
        (second := second-node))))

(def (leaf-node? node)
  (and node (eq? (.get node kind) 'leaf)))

(def (split-node? node)
  (and node (eq? (.get node kind) 'split)))

(def (tree-leaves node)
  (cond
    ((not node) '())
    ((leaf-node? node) (list node))
    ((split-node? node)
     (append (tree-leaves (.get node first))
             (tree-leaves (.get node second))))
    (else '())))

(def (tree-contains-id? node target-id)
  (cond
    ((not node) #f)
    ((leaf-node? node) (equal? (.get node id) target-id))
    ((split-node? node)
     (or (tree-contains-id? (.get node first) target-id)
         (tree-contains-id? (.get node second) target-id)))
    (else #f)))

(def (tree-find-leaf node target-id)
  (cond
    ((not node) #f)
    ((leaf-node? node) (if (equal? (.get node id) target-id) node #f))
    ((split-node? node)
     (or (tree-find-leaf (.get node first) target-id)
         (tree-find-leaf (.get node second) target-id)))
    (else #f)))

(def (tree-map-leaf node target-id fn)
  (cond
    ((not node) #f)
    ((leaf-node? node)
     (if (equal? (.get node id) target-id) (fn node) node))
    ((split-node? node)
     (make-window-split (.get node direction)
                        (.get node ratio)
                        (tree-map-leaf (.get node first) target-id fn)
                        (tree-map-leaf (.get node second) target-id fn)))
    (else node)))

(def (tree-delete-leaf node target-id)
  (cond
    ((not node) #f)
    ((leaf-node? node)
     (if (equal? (.get node id) target-id) #f node))
    ((split-node? node)
     (let* ((left (.get node first))
            (right (.get node second))
            (new-left (tree-delete-leaf left target-id))
            (new-right (tree-delete-leaf right target-id)))
       (cond
         ((and (not new-left) (not new-right)) #f)
         ((not new-left) new-right)
         ((not new-right) new-left)
         (else (make-window-split (.get node direction)
                                  (.get node ratio)
                                  new-left
                                  new-right)))))
    (else node)))

;;; Count consecutive pane spans along the same split axis (Ghostty / tmux /
;;; Emacs window-combination-resize proportional auto-balance weighting).
(def (tree-axis-weight node dir)
  (cond
    ((not node) 0)
    ((leaf-node? node) 1)
    ((and (split-node? node) (eq? (.get node direction) dir))
     (+ (tree-axis-weight (.get node first) dir)
        (tree-axis-weight (.get node second) dir)))
    (else 1)))

(def (tree-balance node)
  (cond
    ((not node) #f)
    ((leaf-node? node) node)
    ((split-node? node)
     (let* ((dir (.get node direction))
            (left (tree-balance (.get node first)))
            (right (tree-balance (.get node second)))
            (w1 (tree-axis-weight left dir))
            (w2 (tree-axis-weight right dir))
            (total (+ w1 w2))
            (ratio (if (> total 0) (/ (exact->inexact w1) (exact->inexact total)) 0.50)))
       (make-window-split dir ratio left right)))
    (else node)))

;;; Adjust the ratio of the innermost split containing target-id.
(def (tree-resize-enclosing node target-id delta)
  (cond
    ((not node) (values #f #f))
    ((leaf-node? node) (values node #f))
    ((split-node? node)
     (let* ((left (.get node first))
            (right (.get node second))
            (in-left? (tree-contains-id? left target-id))
            (in-right? (tree-contains-id? right target-id)))
       (cond
         ((and (not in-left?) (not in-right?)) (values node #f))
         (in-left?
          (let-values (((next-left handled?) (tree-resize-enclosing left target-id delta)))
            (if handled?
                (values (make-window-split (.get node direction) (.get node ratio) next-left right) #t)
                (values (make-window-split (.get node direction)
                                           (clamp-split-ratio (+ (.get node ratio) delta))
                                           left right)
                        #t))))
         (else
          (let-values (((next-right handled?) (tree-resize-enclosing right target-id delta)))
            (if handled?
                (values (make-window-split (.get node direction) (.get node ratio) left next-right) #t)
                (values (make-window-split (.get node direction)
                                           (clamp-split-ratio (- (.get node ratio) delta))
                                           left right)
                        #t)))))))
    (else (values node #f))))

(def (tree-layout-mode node)
  (if (split-node? node) (.get node direction) 'single))

(def (make-workspace id name project-root active-buffer buffers
                     popup-buffer popup-rule popup-visible? last-popup-buffer
                     layout-mode window-tree focused-window-id next-window-seq
                     winner-undo winner-redo)
  (let* ((tree (or window-tree (make-window-leaf "w1" active-buffer #f)))
         (leaves (tree-leaves tree))
         (focus-leaf (or (tree-find-leaf tree focused-window-id)
                         (and (pair? leaves) (car leaves))
                         (make-window-leaf "w1" active-buffer #f)))
         (focus-id (.get focus-leaf id))
         (focus-buf (.get focus-leaf buffer))
         (derived-mode (tree-layout-mode tree)))
    (seal-object!
      (.o (:: @ Workspace.)
          (id := id)
          (name := name)
          (project-root := project-root)
          (active-buffer := focus-buf)
          (buffers := buffers)
          (popup-buffer := popup-buffer)
          (popup-rule := popup-rule)
          (popup-visible? := popup-visible?)
          (last-popup-buffer := last-popup-buffer)
          (layout-mode := (if (eq? layout-mode 'single) derived-mode derived-mode))
          (window-tree := tree)
          (focused-window-id := focus-id)
          (next-window-seq := next-window-seq)
          (winner-undo := winner-undo)
          (winner-redo := winner-redo)))))

(def (workspace-with-tree ws next-tree next-focus-id next-seq next-bufs record-winner?)
  (let* ((max-history 24)
         (prev-snap (cons (.get ws window-tree) (.get ws focused-window-id)))
         (undo-stack (if record-winner?
                         (let ((pushed (cons prev-snap (.get ws winner-undo))))
                           (if (> (length pushed) max-history)
                               (let take-loop ((lst pushed) (n max-history) (acc '()))
                                 (if (or (<= n 0) (null? lst))
                                     (reverse acc)
                                     (take-loop (cdr lst) (- n 1) (cons (car lst) acc))))
                               pushed))
                         (.get ws winner-undo)))
         (redo-stack (if record-winner? '() (.get ws winner-redo))))
    (make-workspace
      (.get ws id) (.get ws name) (.get ws project-root)
      (.get ws active-buffer) next-bufs
      (.get ws popup-buffer) (.get ws popup-rule)
      (.get ws popup-visible?) (.get ws last-popup-buffer)
      (tree-layout-mode next-tree)
      next-tree next-focus-id next-seq undo-stack redo-stack)))

(def (make-state active-id workspaces popup-rules)
  (seal-object!
    (.o (active-id := active-id)
        (workspaces := workspaces)
        (popup-rules := popup-rules))))

(def (find-first pred lst)
  (let loop ((rest lst))
    (cond
      ((null? rest) #f)
      ((pred (car rest)) (car rest))
      (else (loop (cdr rest))))))

(def (index-of-first pred lst)
  (let loop ((rest lst) (idx 0))
    (cond
      ((null? rest) -1)
      ((pred (car rest)) idx)
      (else (loop (cdr rest) (+ idx 1))))))

(def (str-prefix? prefix text)
  (let ((plen (string-length prefix))
        (tlen (string-length text)))
    (and (<= plen tlen)
         (string=? prefix (substring text 0 plen)))))

(def (find-workspace workspaces id)
  (find-first (lambda (ws) (equal? (.get ws id) id)) workspaces))

(def (replace-workspace workspaces updated)
  (let ((target-id (.get updated id)))
    (map (lambda (ws)
           (if (equal? (.get ws id) target-id) updated ws))
         workspaces)))

(def (active-workspace state)
  (or (find-workspace (.get state workspaces) (.get state active-id))
      (car (.get state workspaces))))

;;; Construct the initial WorkspaceManager state with the primary "main"
;;; perspective and Doom-curated DefaultPopupRules.
(def (marlin-ws-make-state)
  (make-state
    "main"
    (list (make-workspace "main" "main" "" "*Dashboard*"
                          '("*Dashboard*" "*conversation*")
                          #f #f #f #f 'single
                          (make-window-leaf "w1" "*Dashboard*" #f)
                          "w1" 1 '() '()))
    DefaultPopupRules))

;;; Create and focus a fresh isolated perspective workspace (optionally bound
;;; to a project root, matching Doom :ui workspaces + projectile integration).
(def (marlin-ws-create state id name project-root)
  (let ((existing (find-workspace (.get state workspaces) id)))
    (if existing
        (make-state id (.get state workspaces) (.get state popup-rules))
        (let* ((initial-buf "*conversation*")
               (ws (make-workspace id name project-root initial-buf
                                   (list "*Dashboard*" initial-buf)
                                   #f #f #f #f 'single
                                   (make-window-leaf "w1" initial-buf #f)
                                   "w1" 1 '() '())))
          (make-state id
                      (append (.get state workspaces) (list ws))
                      (.get state popup-rules))))))

;;; Switch active workspace, preserving each workspace's exact buffer list,
;;; window tree, focused window, winner-mode history, and popup drawer state.
(def (marlin-ws-switch state id)
  (if (find-workspace (.get state workspaces) id)
      (make-state id (.get state workspaces) (.get state popup-rules))
      state))

;;; Kill a workspace unless it is the last remaining perspective.
(def (marlin-ws-kill state id)
  (let ((wss (.get state workspaces)))
    (if (or (<= (length wss) 1) (not (find-workspace wss id)))
        state
        (let* ((remaining (filter (lambda (ws) (not (equal? (.get ws id) id))) wss))
               (next-active (if (equal? (.get state active-id) id)
                                (.get (car remaining) id)
                                (.get state active-id))))
          (make-state next-active remaining (.get state popup-rules))))))

;;; Return ONLY the buffers isolated to the active workspace (persp-mode).
(def (marlin-ws-buffers state)
  (.get (active-workspace state) buffers))

;;; Return the deduplicated union of buffers across all workspaces.
(def (marlin-ws-all-buffers state)
  (delete-duplicates/hash
    (apply append (map (lambda (ws) (.get ws buffers))
                       (.get state workspaces)))))

;;; Filter a candidate buffer list to the active workspace's isolated buffers
;;; unless include-all? is explicitly #t (persp-mode switch-buffer filtering).
(def (marlin-ws-isolate-candidates state candidates include-all?)
  (if include-all?
      candidates
      (let ((allowed (marlin-ws-buffers state)))
        (filter (lambda (b) (and (member b allowed) #t)) candidates))))
