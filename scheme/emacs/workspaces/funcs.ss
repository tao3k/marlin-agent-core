;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Declarative Popup Window Rule manager (Doom `set-popup-rule!`), buffer
;;; routing, and unified facade for Marlin's Doom-inspired Workspaces.
;;;
;;; Module layout:
;;;   - `tree.ss`:       window-tree primitives & workspace perspective lifecycle
;;;   - `windows.ss`:    winum, splitting, resizing, dedicated windows, winner undo/redo
;;;   - `projection.ss`: modeline indicators & zero-JSON native ABI vector projections
;;;   - `funcs.ss`:      popup rules, buffer routing, and unified re-export facade
(import (only-in :std/list/list filter)
        (only-in :clan/poo/object .get .o seal-object!)
        (only-in "./objects.ss" PopupRule.)
        (only-in "./tree.ss"
                 clamp-ratio
                 valid-side
                 valid-quit
                 valid-ttl
                 append-unique
                 make-window-leaf
                 tree-leaves
                 tree-find-leaf
                 tree-map-leaf
                 tree-layout-mode
                 make-workspace
                 workspace-with-tree
                 make-state
                 find-first
                 str-prefix?
                 replace-workspace
                 active-workspace
                 marlin-ws-make-state
                 marlin-ws-create
                 marlin-ws-switch
                 marlin-ws-kill
                 marlin-ws-buffers
                 marlin-ws-all-buffers
                 marlin-ws-isolate-candidates)
        (only-in "./windows.ss"
                 marlin-ws-window-list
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
        (only-in "./projection.ss"
                 marlin-ws-modeline-window-indicator
                 marlin-ws-project-window-tree
                 marlin-ws-project-state
                 marlin-ws-project-popup-rules))
(export marlin-ws-make-state
        marlin-ws-make-popup-rule
        marlin-ws-add-popup-rule
        marlin-ws-match-popup-rule
        marlin-ws-create
        marlin-ws-switch
        marlin-ws-kill
        marlin-ws-open-buffer
        marlin-ws-dismiss-popup
        marlin-ws-toggle-popup
        marlin-ws-raise-popup
        marlin-ws-buffers
        marlin-ws-all-buffers
        marlin-ws-isolate-candidates
        marlin-ws-window-list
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
        marlin-ws-winner-redo
        marlin-ws-modeline-window-indicator
        marlin-ws-project-window-tree
        marlin-ws-project-state
        marlin-ws-project-popup-rules)

;;; Construct a validated PopupRule object (Doom set-popup-rule! value).
(def (marlin-ws-make-popup-rule matcher side size select? quit ttl modeline?)
  (seal-object!
    (.o (:: @ PopupRule.)
        (matcher := matcher)
        (side := (valid-side side))
        (size := (clamp-ratio size))
        (slot := 0)
        (select? := (and select? #t))
        (quit := (valid-quit quit))
        (ttl := (valid-ttl ttl))
        (modeline? := (and modeline? #t)))))

;;; Prepend/override a declarative popup rule (most recent rule wins, matching
;;; Doom Emacs set-popup-rule! precedence).
(def (marlin-ws-add-popup-rule state rule)
  (let* ((matcher (.get rule matcher))
         (filtered (filter (lambda (r) (not (equal? (.get r matcher) matcher)))
                           (.get state popup-rules))))
    (make-state (.get state active-id)
                (.get state workspaces)
                (cons rule filtered))))

(def (rule-matches-buffer? rule buffer-name)
  (let ((m (.get rule matcher)))
    (and (string? m)
         (> (string-length m) 0)
         (or (string=? m buffer-name)
             (and (str-prefix? m buffer-name)
                  (char=? (string-ref m (- (string-length m) 1)) #\*))
             (str-prefix? m buffer-name)))))

;;; Resolve the governing PopupRule for buffer-name, or #f when it belongs in
;;; the primary editing window.
(def (marlin-ws-match-popup-rule state buffer-name)
  (find-first (lambda (r) (rule-matches-buffer? r buffer-name))
              (.get state popup-rules)))

;;; Open a buffer inside the active workspace:
;;; - If governed by a PopupRule and not already promoted, mount it into the
;;;   workspace's isolated popup drawer WITHOUT disturbing windows or tabs.
;;; - If the focused window is strongly dedicated to another buffer (Emacs
;;;   `toggle-window-dedicated`), route to an undedicated sibling window or
;;;   open a vertical split rather than overwriting the dedicated window.
;;; - Otherwise display it in the focused window and record it in this
;;;   workspace's isolated buffer list.
(def (marlin-ws-open-buffer state buffer-name)
  (let* ((ws (active-workspace state))
         (rule (marlin-ws-match-popup-rule state buffer-name))
         (already-main? (and (member buffer-name (.get ws buffers)) #t)))
    (if (and rule (not already-main?))
        (let ((updated (make-workspace
                         (.get ws id) (.get ws name) (.get ws project-root)
                         (.get ws active-buffer) (.get ws buffers)
                         buffer-name rule #t buffer-name (.get ws layout-mode)
                         (.get ws window-tree) (.get ws focused-window-id)
                         (.get ws next-window-seq)
                         (.get ws winner-undo) (.get ws winner-redo))))
          (make-state (.get state active-id)
                      (replace-workspace (.get state workspaces) updated)
                      (.get state popup-rules)))
        (let* ((focus-id (.get ws focused-window-id))
               (focus-leaf (tree-find-leaf (.get ws window-tree) focus-id))
               (strongly-dedicated?
                 (and focus-leaf
                      (eq? (.get focus-leaf dedicated?) 'strong)
                      (not (equal? (.get focus-leaf buffer) buffer-name))))
               (next-bufs (append-unique (.get ws buffers) buffer-name)))
          (if strongly-dedicated?
              (let ((other-leaf (find-first (lambda (w) (not (eq? (.get w dedicated?) 'strong)))
                                            (tree-leaves (.get ws window-tree)))))
                (if other-leaf
                    (let* ((target-id (.get other-leaf id))
                           (next-tree (tree-map-leaf (.get ws window-tree) target-id
                                                     (lambda (leaf)
                                                       (make-window-leaf (.get leaf id) buffer-name (.get leaf dedicated?)))))
                           (updated (workspace-with-tree ws next-tree target-id (.get ws next-window-seq) next-bufs #f)))
                      (make-state (.get state active-id)
                                  (replace-workspace (.get state workspaces) updated)
                                  (.get state popup-rules)))
                    (marlin-ws-split-window state 'vertical buffer-name)))
              (let* ((next-tree (tree-map-leaf (.get ws window-tree) focus-id
                                               (lambda (leaf)
                                                 (make-window-leaf (.get leaf id) buffer-name (.get leaf dedicated?)))))
                     (updated (workspace-with-tree ws next-tree focus-id (.get ws next-window-seq) next-bufs #f)))
                (make-state (.get state active-id)
                            (replace-workspace (.get state workspaces) updated)
                            (.get state popup-rules))))))))

;;; Dismiss the active workspace's popup drawer cleanly (Doom ESC / +popup/close)
;;; without altering the main window tree or layout.
(def (marlin-ws-dismiss-popup state)
  (let ((ws (active-workspace state)))
    (if (not (.get ws popup-visible?))
        state
        (let* ((rule (.get ws popup-rule))
               (ephemeral? (and rule (eq? (.get rule ttl) 'ephemeral)))
               (remembered (if ephemeral? (.get ws last-popup-buffer) (.get ws popup-buffer)))
               (updated (make-workspace
                          (.get ws id) (.get ws name) (.get ws project-root)
                          (.get ws active-buffer) (.get ws buffers)
                          #f #f #f remembered (.get ws layout-mode)
                          (.get ws window-tree) (.get ws focused-window-id)
                          (.get ws next-window-seq)
                          (.get ws winner-undo) (.get ws winner-redo))))
          (make-state (.get state active-id)
                      (replace-workspace (.get state workspaces) updated)
                      (.get state popup-rules))))))

;;; Toggle the active workspace's popup drawer visibility (Doom C-x p / +popup/toggle).
(def (marlin-ws-toggle-popup state)
  (let ((ws (active-workspace state)))
    (cond
      ((.get ws popup-visible?) (marlin-ws-dismiss-popup state))
      ((.get ws last-popup-buffer)
       (marlin-ws-open-buffer state (.get ws last-popup-buffer)))
      (else state))))

;;; Promote the active popup buffer into the focused main window inside the
;;; active workspace (Doom +popup/raise).
(def (marlin-ws-raise-popup state)
  (let ((ws (active-workspace state)))
    (if (not (and (.get ws popup-visible?) (.get ws popup-buffer)))
        state
        (let* ((promoted (.get ws popup-buffer))
               (next-bufs (append-unique (.get ws buffers) promoted))
               (focus-id (.get ws focused-window-id))
               (next-tree (tree-map-leaf (.get ws window-tree) focus-id
                                         (lambda (leaf)
                                           (make-window-leaf (.get leaf id) promoted #f))))
               (updated (make-workspace
                          (.get ws id) (.get ws name) (.get ws project-root)
                          promoted next-bufs
                          #f #f #f #f (tree-layout-mode next-tree)
                          next-tree focus-id (.get ws next-window-seq)
                          (.get ws winner-undo) (.get ws winner-redo))))
          (make-state (.get state active-id)
                      (replace-workspace (.get state workspaces) updated)
                      (.get state popup-rules))))))
