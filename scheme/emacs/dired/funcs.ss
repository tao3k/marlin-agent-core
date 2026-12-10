;;; -*- Gerbil -*-
;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Pure Scheme `*Dired*` workspace directory browser (`dired:view`, `dired:picker`)
;;; authored declaratively via `mygo-view.ss` with confined write actions
;;; (`dired.mkdir`, `dired.touch`, `dired.rename`, `dired.delete`) — zero Go buffer code!

(import (only-in :clan/poo/object .o)
        (only-in :std/list/list filter)
        "../../ui-elements/bridge-record.ss"
        "../../ui-elements/mygo-view.ss")
(export DiredBridgeModule
        dired-project-view
        dired-project-picker)

(def (dired-parent-dir dir)
  (let* ((trimmed (str-trim dir))
         (clean (if (or (string=? trimmed "") (string=? trimmed ".")) "" trimmed))
         (len (string-length clean)))
    (if (= len 0)
      "."
      (let loop ((i (- len 1)))
        (cond
          ((< i 0) ".")
          ((char=? (string-ref clean i) #\/)
           (if (= i 0) "." (substring clean 0 i)))
          (else (loop (- i 1))))))))

(def (dired-join-prefix dir)
  (let ((d (str-trim dir)))
    (if (or (string=? d "") (string=? d "."))
      ""
      (string-append d "/"))))

;; Parse `kind\trel_path\tsize_bytes` lines delivered by Rust's workspace-confined
;; directory listing payload for `dired:*` queries.
(def (parse-dired-entries payload)
  (let ((lines (string-split payload #\newline)))
    (let loop ((rem lines) (acc '()))
      (if (null? rem)
        (reverse acc)
        (let ((ln (str-trim (car rem))))
          (if (string=? ln "")
            (loop (cdr rem) acc)
            (let ((parts (string-split ln #\tab)))
              (if (>= (length parts) 2)
                (let ((kind (car parts))
                      (rel (cadr parts))
                      (sz (if (>= (length parts) 3) (caddr parts) "0")))
                  (loop (cdr rem) (cons (list kind rel sz) acc)))
                (loop (cdr rem) acc)))))))))

(def (dired-entry-card entry)
  (let* ((kind (car entry))
         (rel (cadr entry))
         (sz (caddr entry))
         (is-dir? (string=? kind "dir"))
         (badge-lbl (if is-dir? "DIR" "FILE"))
         (badge-tone (if is-dir? "info" "muted"))
         (act (if is-dir?
                (string-append "view:dired:view@" rel)
                (string-append "open:" rel ":1")))
         (ren-act (string-append "prompt:Rename " rel " to (rel path):|dired.rename " rel "\t"))
         (del-act (string-append "prompt:Confirm delete (type " rel "):|dired.delete "))
         (sub (if is-dir? "directory" (string-append sz " bytes"))))
    (mygo-card
      (list
        (mygo-row
          (list
            (mygo-badge badge-lbl badge-tone)
            (mygo-text rel "normal" is-dir? #t 13 sub #t act)
            (mygo-button (if is-dir? "Enter" "Open") act (if is-dir? "info" "accent") #f)
            (mygo-button "Rename" ren-act "muted" #f)
            (mygo-button "Del" del-act "danger" #f))
          8 0 #t)))))

(def (dired-project-view arg payload)
  (let* ((dir (let ((a (str-trim arg))) (if (string=? a "") "." a)))
         (parent (dired-parent-dir dir))
         (pfx (dired-join-prefix dir))
         (entries (parse-dired-entries payload))
         (dirs (filter (lambda (e) (string=? (car e) "dir")) entries))
         (files (filter (lambda (e) (not (string=? (car e) "dir"))) entries))
         (mkdir-act (string-append "prompt:Create Directory (under " dir "):|dired.mkdir " pfx))
         (touch-act (string-append "prompt:Create File (under " dir "):|dired.touch " pfx))
         (count-lbl (string-append (number->string (length dirs)) "d · " (number->string (length files)) "f"))
         (header
           (mygo-header
             (list
               (mygo-badge "DIRED" "info")
               (mygo-text dir "normal" #t #t 13 "" #f "")
               (mygo-badge count-lbl "muted")
               (mygo-spacer)
               (if (string=? dir ".")
                 (mygo-badge "ROOT" "muted")
                 (mygo-button ".. Up" (string-append "view:dired:view@" parent) "warning" #f))
               (mygo-button "Jump" (string-append "picker:Jump to Entry|dired:picker@" dir) "info" #f)
               (mygo-button "+ Dir" mkdir-act "info" #f)
               (mygo-button "+ File" touch-act "success" #f)
               (mygo-button "Tasks" "picker:Live TaskActors|org:tasks" "warning" #f)
               (mygo-button "Org Agenda" "view:org:view@*" "accent" #f)
               (mygo-button "Refresh" (string-append "view:dired:view@" dir) "muted" #f))))
         (sections
           (if (null? entries)
             (list (mygo-panel "Empty Directory" "normal"
                     (list (mygo-text "No visible files in this directory" "muted" #f #f 13 "" #f ""))))
             (filter (lambda (x) x)
                     (list
                       (if (null? dirs) #f
                         (mygo-panel (string-append "Directories (" (number->string (length dirs)) ")")
                                     "info"
                                     (map dired-entry-card dirs)))
                       (if (null? files) #f
                         (mygo-panel (string-append "Files (" (number->string (length files)) ")")
                                     "normal"
                                     (map dired-entry-card files))))))))
    (mygo-flatten-view
      (mygo-col (list header (mygo-scroll sections 14)) 0 0 #t))))

(def (dired-project-picker arg payload)
  (let ((entries (parse-dired-entries payload)))
    (let loop ((rem entries) (i 0) (acc '()))
      (if (null? rem)
        (reverse acc)
        (let* ((e (car rem))
               (kind (car e))
               (rel (cadr e))
               (sz (caddr e))
               (is-dir? (string=? kind "dir"))
               (act (if is-dir?
                      (string-append "view:dired:view@" rel)
                      (string-append "open:" rel ":1"))))
          (loop (cdr rem) (+ i 1)
                (cons (mygo-picker-item
                        (string-append "dired:pick:" (number->string i))
                        rel
                        (if is-dir? "Directory" (string-append sz " bytes"))
                        (if is-dir? "DIR" "FILE")
                        act
                        rel
                        1)
                      acc)))))))

(def (dired-handle-query verb arg payload)
  (cond
    ((string=? verb "picker") (dired-project-picker arg payload))
    ((or (string=? verb "view") (string=? verb ""))
     (dired-project-view arg payload))
    (else (error "unknown dired bridge query verb" verb))))

(def DiredBridgeModule
  (.o namespace: "dired"
      owner-id: "marlin.scheme.dired"
      description: "Pure Scheme *Dired* workspace directory browser & confined fs actions (declarative MyGo view)"
      handle-query: dired-handle-query
      handle-command: #f))
