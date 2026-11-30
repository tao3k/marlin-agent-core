;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Pure multi-window manipulation operations for Marlin workspaces:
;;; winum numbering, splitting, deleting, swapping, resizing, balancing,
;;; dedicated-window toggling, and per-workspace winner-mode undo/redo.
(import (only-in :clan/poo/object .get)
        (only-in "./tree.ss"
                 append-unique
                 make-window-leaf
                 make-window-split
                 tree-leaves
                 tree-find-leaf
                 tree-map-leaf
                 tree-delete-leaf
                 tree-balance
                 tree-resize-enclosing
                 tree-layout-mode
                 make-workspace
                 workspace-with-tree
                 make-state
                 index-of-first
                 replace-workspace
                 active-workspace
                 marlin-ws-kill))
(export marlin-ws-window-list
        marlin-ws-window-count
        marlin-ws-focused-window
        marlin-ws-window-number
        marlin-ws-focused-window-number
        marlin-ws-split-window
        marlin-ws-select-window-number
        marlin-ws-other-window
        marlin-ws-delete-window
        marlin-ws-delete-other-windows
        marlin-ws-swap-windows
        marlin-ws-resize-window
        marlin-ws-balance-windows
        marlin-ws-toggle-dedicated
        marlin-ws-winner-undo
        marlin-ws-winner-redo)

;;; Return deterministic reading-order (left-to-right, top-to-bottom) list of
;;; live WindowLeaf objects in the active workspace (winum ordering).
(def (marlin-ws-window-list state)
  (tree-leaves (.get (active-workspace state) window-tree)))

;;; Return total live window count in the active workspace.
(def (marlin-ws-window-count state)
  (length (marlin-ws-window-list state)))

;;; Return the focused WindowLeaf in the active workspace.
(def (marlin-ws-focused-window state)
  (let ((ws (active-workspace state)))
    (or (tree-find-leaf (.get ws window-tree) (.get ws focused-window-id))
        (car (marlin-ws-window-list state)))))

;;; Return the 1-based winum number for window-id in the active workspace (0 if absent).
(def (marlin-ws-window-number state window-id)
  (let ((idx (index-of-first (lambda (w) (equal? (.get w id) window-id))
                             (marlin-ws-window-list state))))
    (if (< idx 0) 0 (+ idx 1))))

;;; Return the 1-based winum number of the focused window.
(def (marlin-ws-focused-window-number state)
  (marlin-ws-window-number state (.get (active-workspace state) focused-window-id)))

;;; Split the focused window vertically (left | right) or horizontally (top / bottom),
;;; defaulting the new pane to the focused window's current buffer (Emacs /
;;; Ghostty / tmux behavior) and auto-balancing split proportions across the axis.
(def (marlin-ws-split-window state direction secondary-buffer)
  (let* ((ws (active-workspace state))
         (focus-id (.get ws focused-window-id))
         (focus-leaf (marlin-ws-focused-window state))
         (buf (if (and (string? secondary-buffer) (> (string-length secondary-buffer) 0))
                  secondary-buffer
                  (.get focus-leaf buffer)))
         (next-seq (+ (.get ws next-window-seq) 1))
         (new-id (string-append "w" (number->string next-seq)))
         (new-leaf (make-window-leaf new-id buf #f))
         (raw-tree (tree-map-leaf (.get ws window-tree) focus-id
                                  (lambda (leaf)
                                    (make-window-split direction 0.50 leaf new-leaf))))
         (next-tree (tree-balance raw-tree))
         (next-bufs (append-unique (.get ws buffers) buf))
         (updated (workspace-with-tree ws next-tree new-id next-seq next-bufs #t)))
    (make-state (.get state active-id)
                (replace-workspace (.get state workspaces) updated)
                (.get state popup-rules))))

;;; Select window by 1-based winum index (Doom SPC w 1..9 / winum-select-window-N).
(def (marlin-ws-select-window-number state num)
  (let ((leaves (marlin-ws-window-list state)))
    (if (or (< num 1) (> num (length leaves)))
        state
        (let* ((ws (active-workspace state))
               (target (list-ref leaves (- num 1)))
               (updated (workspace-with-tree ws (.get ws window-tree) (.get target id)
                                             (.get ws next-window-seq) (.get ws buffers) #f)))
          (make-state (.get state active-id)
                      (replace-workspace (.get state workspaces) updated)
                      (.get state popup-rules))))))

;;; Cycle focus forward (+1, SPC w w) or backward (-1, SPC w W) in winum order.
(def (marlin-ws-other-window state delta)
  (let* ((leaves (marlin-ws-window-list state))
         (n (length leaves)))
    (if (<= n 1)
        state
        (let* ((cur (- (marlin-ws-focused-window-number state) 1))
               (raw (modulo (+ cur delta) n))
               (next-idx (if (< raw 0) (+ raw n) raw)))
          (marlin-ws-select-window-number state (+ next-idx 1))))))

;;; Doom +workspace/close-window-or-workspace (SPC w d):
;;; - When > 1 windows exist in the active workspace, close the focused window
;;;   and record the previous layout in winner-undo.
;;; - When only 1 window remains in a non-main workspace and other workspaces
;;;   exist, kill the workspace (matching Doom Emacs persp-mode).
(def (marlin-ws-delete-window state)
  (let* ((ws (active-workspace state))
         (leaves (marlin-ws-window-list state)))
    (if (<= (length leaves) 1)
        (if (and (> (length (.get state workspaces)) 1)
                 (not (equal? (.get ws id) "main")))
            (marlin-ws-kill state (.get ws id))
            state)
        (let* ((focus-id (.get ws focused-window-id))
               (cur-idx (index-of-first (lambda (w) (equal? (.get w id) focus-id)) leaves))
               (next-tree (tree-balance (tree-delete-leaf (.get ws window-tree) focus-id)))
               (next-leaves (tree-leaves next-tree))
               (next-idx (min cur-idx (- (length next-leaves) 1)))
               (next-focus (.get (list-ref next-leaves (max 0 next-idx)) id))
               (updated (workspace-with-tree ws next-tree next-focus (.get ws next-window-seq) (.get ws buffers) #t)))
          (make-state (.get state active-id)
                      (replace-workspace (.get state workspaces) updated)
                      (.get state popup-rules))))))

;;; Collapse all splits to a single window keeping the focused buffer (Doom SPC w o / C-x 1).
(def (marlin-ws-delete-other-windows state)
  (let* ((ws (active-workspace state))
         (leaves (marlin-ws-window-list state)))
    (if (<= (length leaves) 1)
        state
        (let* ((focus-leaf (marlin-ws-focused-window state))
               (single-leaf (make-window-leaf (.get focus-leaf id)
                                              (.get focus-leaf buffer)
                                              (.get focus-leaf dedicated?)))
               (updated (workspace-with-tree ws single-leaf (.get single-leaf id)
                                             (.get ws next-window-seq) (.get ws buffers) #t)))
          (make-state (.get state active-id)
                      (replace-workspace (.get state workspaces) updated)
                      (.get state popup-rules))))))

;;; Swap the focused window's buffer with the next window in winum order (Doom SPC w x).
(def (marlin-ws-swap-windows state)
  (let* ((ws (active-workspace state))
         (leaves (marlin-ws-window-list state))
         (n (length leaves)))
    (if (<= n 1)
        state
        (let* ((cur-idx (- (marlin-ws-focused-window-number state) 1))
               (next-idx (modulo (+ cur-idx 1) n))
               (a (list-ref leaves cur-idx))
               (b (list-ref leaves next-idx))
               (a-id (.get a id))
               (b-id (.get b id))
               (a-buf (.get a buffer))
               (b-buf (.get b buffer))
               (t1 (tree-map-leaf (.get ws window-tree) a-id
                                  (lambda (leaf) (make-window-leaf a-id b-buf (.get leaf dedicated?)))))
               (t2 (tree-map-leaf t1 b-id
                                  (lambda (leaf) (make-window-leaf b-id a-buf (.get leaf dedicated?)))))
               (updated (workspace-with-tree ws t2 a-id (.get ws next-window-seq) (.get ws buffers) #t)))
          (make-state (.get state active-id)
                      (replace-workspace (.get state workspaces) updated)
                      (.get state popup-rules))))))

;;; Resize the split enclosing the focused window by delta (clamped to [0.20, 0.80]).
(def (marlin-ws-resize-window state delta)
  (let ((ws (active-workspace state)))
    (if (<= (marlin-ws-window-count state) 1)
        state
        (let-values (((next-tree handled?)
                      (tree-resize-enclosing (.get ws window-tree) (.get ws focused-window-id) delta)))
          (if (not handled?)
              state
              (let ((updated (workspace-with-tree ws next-tree (.get ws focused-window-id)
                                                  (.get ws next-window-seq) (.get ws buffers) #f)))
                (make-state (.get state active-id)
                            (replace-workspace (.get state workspaces) updated)
                            (.get state popup-rules))))))))

;;; Reset all split ratios in the active workspace to 0.50 (Doom SPC w e / C-x +).
(def (marlin-ws-balance-windows state)
  (let ((ws (active-workspace state)))
    (if (<= (marlin-ws-window-count state) 1)
        state
        (let* ((balanced (tree-balance (.get ws window-tree)))
               (updated (workspace-with-tree ws balanced (.get ws focused-window-id)
                                             (.get ws next-window-seq) (.get ws buffers) #t)))
          (make-state (.get state active-id)
                      (replace-workspace (.get state workspaces) updated)
                      (.get state popup-rules))))))

;;; Toggle strong window dedication on the focused window (Emacs 30 toggle-window-dedicated).
(def (marlin-ws-toggle-dedicated state)
  (let* ((ws (active-workspace state))
         (focus-id (.get ws focused-window-id))
         (next-tree (tree-map-leaf (.get ws window-tree) focus-id
                                   (lambda (leaf)
                                     (make-window-leaf (.get leaf id)
                                                       (.get leaf buffer)
                                                       (if (.get leaf dedicated?) #f 'strong)))))
         (updated (workspace-with-tree ws next-tree focus-id (.get ws next-window-seq) (.get ws buffers) #f)))
    (make-state (.get state active-id)
                (replace-workspace (.get state workspaces) updated)
                (.get state popup-rules))))

;;; Per-workspace winner-mode undo (Doom SPC w u / +workspaces-save-winner-data-h).
(def (marlin-ws-winner-undo state)
  (let* ((ws (active-workspace state))
         (undo (.get ws winner-undo)))
    (if (null? undo)
        state
        (let* ((prev (car undo))
               (cur-snap (cons (.get ws window-tree) (.get ws focused-window-id)))
               (next-tree (car prev))
               (next-focus (cdr prev))
               (updated (make-workspace
                          (.get ws id) (.get ws name) (.get ws project-root)
                          (.get ws active-buffer) (.get ws buffers)
                          (.get ws popup-buffer) (.get ws popup-rule)
                          (.get ws popup-visible?) (.get ws last-popup-buffer)
                          (tree-layout-mode next-tree)
                          next-tree next-focus (.get ws next-window-seq)
                          (cdr undo) (cons cur-snap (.get ws winner-redo)))))
          (make-state (.get state active-id)
                      (replace-workspace (.get state workspaces) updated)
                      (.get state popup-rules))))))

;;; Per-workspace winner-mode redo (Doom SPC w U).
(def (marlin-ws-winner-redo state)
  (let* ((ws (active-workspace state))
         (redo (.get ws winner-redo)))
    (if (null? redo)
        state
        (let* ((nxt (car redo))
               (cur-snap (cons (.get ws window-tree) (.get ws focused-window-id)))
               (next-tree (car nxt))
               (next-focus (cdr nxt))
               (updated (make-workspace
                          (.get ws id) (.get ws name) (.get ws project-root)
                          (.get ws active-buffer) (.get ws buffers)
                          (.get ws popup-buffer) (.get ws popup-rule)
                          (.get ws popup-visible?) (.get ws last-popup-buffer)
                          (tree-layout-mode next-tree)
                          next-tree next-focus (.get ws next-window-seq)
                          (cons cur-snap (.get ws winner-undo)) (cdr redo))))
          (make-state (.get state active-id)
                      (replace-workspace (.get state workspaces) updated)
                      (.get state popup-rules))))))
