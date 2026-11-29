;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Buffer identity and window selection are UI state. Native content stays
;;; with its owner; bounded static content is declared beside its Buffer.
(import (only-in :clan/poo/object .def .get .o seal-object!)
        (only-in :std/list/list find)
        (only-in "../emacs/meow/key-bindings.ss" UiMeowScope))
(export marlin-ui-make-frame marlin-ui-select-buffer marlin-ui-project-frame
        marlin-ui-buffer-command-entries marlin-ui-buffer-alias-command-entries
        marlin-ui-buffer-static-entries marlin-ui-buffer-identities marlin-ui-buffer-catalog
        marlin-ui-buffer-command-name)

(.def UiBuffer.)
(.def UiWindow.)
(.def UiFrame.)
(.def UiMiniBuffer.)
(.def UiBufferCatalog.
  entries: `((conversation "Conversation buffer" #f #f)
             (messages "*Messages* UI diagnostics" #f #f)
             (help "Keyboard shortcuts"
                   ("*Help*"
                    ,(append (list "Enter  Send message")
                            ((.get UiMeowScope help) (.get UiMeowScope bindings))
                            (list "PageUp / PageDown  Scroll current buffer"
                                  "Esc / Ctrl-C  Cancel · Ctrl-Q  Quit")))
                   "help")
             (processes "*Processes* managed Runtime processes"
                        ("*Processes*" ()) #f)
             (models "*Models* configured model routes" ("*Models*" ()) #f)
             (sessions "*Sessions* recorded conversations" ("*Sessions*" ()) #f)))
(def marlin-ui-buffer-catalog (seal-object! UiBufferCatalog.))

(def (marlin-ui-buffer-identities (catalog marlin-ui-buffer-catalog))
  (map car (.get catalog entries)))

(def (marlin-ui-buffer-static-entries (catalog marlin-ui-buffer-catalog))
  (filter (lambda (entry) (caddr entry))
          (.get catalog entries)))

(def (marlin-ui-buffer-alias-command-entries (catalog marlin-ui-buffer-catalog))
  (map (lambda (entry)
         (list (cadddr entry) (cadr entry) 'none 'select-buffer
               (symbol->string (car entry))))
       (filter (lambda (entry) (cadddr entry))
               (.get catalog entries))))

(def (marlin-ui-buffer-command-name identity-value)
  (string-append "buffer-" (symbol->string identity-value)))

(def (marlin-ui-buffer-command-entries (catalog marlin-ui-buffer-catalog))
  (map (lambda (entry)
         (list (marlin-ui-buffer-command-name (car entry)) (cadr entry)
               'none 'select-buffer (symbol->string (car entry))))
       (.get catalog entries)))

(def (marlin-ui-make-frame (catalog marlin-ui-buffer-catalog))
  (let* ((buffer-values (map (lambda (entry)
                               (seal-object! (.o (:: @ UiBuffer.) identity: (car entry))))
                             (.get catalog entries)))
         (window (seal-object! (.o (:: @ UiWindow.) identity: 'main
                                    buffer: (car buffer-values))))
         (mini (seal-object! (.o (:: @ UiMiniBuffer.) identity: 'minibuffer))))
    (seal-object! (.o (:: @ UiFrame.) identity: 'main
                      windows: (list window) selected-window: 'main
                      minibuffer: mini buffers: buffer-values))))

(def (marlin-ui-select-buffer frame identity-value)
  (unless (symbol? identity-value) (error "invalid UI buffer identity"))
  (let* ((buffer-values (.get frame buffers))
         (target-buffer (find (lambda (item) (eq? (.get item identity) identity-value)) buffer-values))
         (window-values (.get frame windows))
         (selected (.get frame selected-window)))
    (unless target-buffer (error "unknown UI buffer"))
    (seal-object! (.o (:: @ UiFrame.) identity: (.get frame identity)
                      selected-window: selected minibuffer: (.get frame minibuffer)
                      buffers: buffer-values
                      windows: (map (lambda (window)
                                      (if (eq? (.get window identity) selected)
                                        (seal-object! (.o (:: @ UiWindow.)
                                                          identity: selected buffer: target-buffer))
                                        window))
                                    window-values)))))

(def (marlin-ui-project-frame frame)
  (vector (.get frame identity)
          (list->vector (map (lambda (window)
                               (vector (.get window identity)
                                       (.get (.get window buffer) identity)))
                             (.get frame windows)))
          (.get frame selected-window)
          (.get (.get frame minibuffer) identity)
          (list->vector (map (lambda (buffer) (.get buffer identity))
                             (.get frame buffers)))))
