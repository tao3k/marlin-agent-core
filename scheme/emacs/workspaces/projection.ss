;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Modeline window-number indicators and zero-JSON native Scheme vector
;;; projections for Marlin workspaces, window trees, and popup rules.
(import (only-in :clan/poo/object .get)
        (only-in "./tree.ss" active-workspace leaf-node? split-node?)
        (only-in "./windows.ss" marlin-ws-window-count marlin-ws-window-number))
(export marlin-ws-modeline-window-indicator
        marlin-ws-project-window-tree
        marlin-ws-project-state
        marlin-ws-project-popup-rules)

;;; Mirror doom-modeline--unicode-number verbatim:
;;; returns "" when <= 1 live window (never clutters single-window modeline
;;; with "W1"), or "➊".."➓" / "1".."10" when multiple windows are open.
(def (doom-unicode-number num)
  (case num
    ((1) "➊")
    ((2) "➋")
    ((3) "➌")
    ((4) "➍")
    ((5) "➎")
    ((6) "➏")
    ((7) "➐")
    ((8) "➑")
    ((9) "➒")
    ((10) "➓")
    (else (number->string num))))

(def (marlin-ws-modeline-window-indicator state window-id unicode?)
  (if (<= (marlin-ws-window-count state) 1)
      ""
      (let ((num (marlin-ws-window-number state window-id)))
        (if (<= num 0)
            ""
            (if unicode?
                (doom-unicode-number num)
                (number->string num))))))

(def (project-node node state)
  (cond
    ((leaf-node? node)
     (vector 'leaf
             (.get node id)
             (marlin-ws-window-number state (.get node id))
             (.get node buffer)
             (.get node dedicated?)))
    ((split-node? node)
     (vector 'split
             (.get node direction)
             (.get node ratio)
             (project-node (.get node first) state)
             (project-node (.get node second) state)))
    (else #f)))

;;; Project the active workspace's multi-window tree into a typed Scheme vector
;;; for native Rust/UI ABI consumption (zero text/JSON serialization inside Scheme).
(def (marlin-ws-project-window-tree state)
  (let ((ws (active-workspace state)))
    (vector 'window-tree
            (.get ws focused-window-id)
            (marlin-ws-window-count state)
            (project-node (.get ws window-tree) state))))

;;; Project workspace + popup state into a typed Scheme vector ready for
;;; native ABI projection (zero text/JSON serialization inside Scheme).
(def (marlin-ws-project-state state)
  (let* ((ws (active-workspace state))
         (rule (.get ws popup-rule))
         (popup-vec (if (and (.get ws popup-visible?) (.get ws popup-buffer) rule)
                        (vector 'popup
                                (.get ws popup-buffer)
                                (.get rule side)
                                (.get rule size)
                                (.get rule quit))
                        #f))
         (ws-vecs (list->vector
                    (map (lambda (w)
                           (vector 'workspace
                                   (.get w id)
                                   (.get w name)
                                   (.get w project-root)
                                   (.get w active-buffer)
                                   (list->vector (.get w buffers))))
                         (.get state workspaces)))))
    (vector 'marlin-workspace-state
            (.get state active-id)
            ws-vecs
            popup-vec
            (length (.get state popup-rules)))))

;;; Project all registered declarative PopupRules into a typed Scheme vector
;;; of #(popup-rule matcher side size select? quit ttl modeline?) tuples for
;;; native Rust ABI admission (zero text/JSON serialization inside Scheme).
(def (marlin-ws-project-popup-rules state)
  (list->vector
    (map (lambda (r)
           (vector 'popup-rule
                   (.get r matcher)
                   (.get r side)
                   (.get r size)
                   (.get r select?)
                   (.get r quit)
                   (.get r ttl)
                   (.get r modeline?)))
         (.get state popup-rules))))
