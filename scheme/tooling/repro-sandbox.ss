;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Declarative POO extension for Aitia repro-sandbox execution limits owned by
;;; Marlin (the runtime host that attaches to the sandbox).
;;;
;;; Boundary:
;;;   - Deterministic Engineering (DE) owns formal libraries & Org contracts ONLY.
;;;   - Marlin owns sandbox attachment and composes execution budgets via POO `.mix`
;;;     (extending `ReproSandboxConfig.`) or JSON (`MARLIN_REPRO_SANDBOX_CONFIG`),
;;;     forwarding them into Aitia's thin Rust framework (`reproSandbox`).

(import (only-in :clan/poo/object .def .get .mix .o seal-object!)
        (only-in :clan/poo/number Integer)
        (only-in :clan/poo/type Record element?)
        (only-in :std/encoding/json json->string))

(export ReproSandboxConfigContract
        ReproSandboxConfig.
        DefaultReproSandboxConfig
        CompilerSUTReproSandboxConfig
        extend-repro-sandbox-config
        repro-sandbox-config->hash
        repro-sandbox-config->json)

(def ReproSandboxConfigContract
  (Record max-repro-test-bytes: [Integer]
          max-patch-source-bytes: [Integer]
          max-patch-files: [Integer]
          default-timeout-secs: [Integer]
          max-timeout-secs: [Integer]
          max-output-bytes: [Integer]))

;;; Extensible POO prototype for repro-sandbox limits. Callers override only
;;; the slots they need via `(.mix (.o max-timeout-secs: 420) ReproSandboxConfig.)`
;;; or `(extend-repro-sandbox-config base ...)`.
(.def ReproSandboxConfig.
  max-repro-test-bytes: 131072
  max-patch-source-bytes: 524288
  max-patch-files: 8
  default-timeout-secs: 60
  max-timeout-secs: 300
  max-output-bytes: 8192)

(def DefaultReproSandboxConfig
  (seal-object! (.mix (.o) ReproSandboxConfig.)))

;;; Built-in POO profile for heavy compiler/runtime SUT differential audits
;;; (e.g., Gerbil Scheme compiler overlays & multi-file patch verification).
(def CompilerSUTReproSandboxConfig
  (seal-object!
    (.mix (.o max-repro-test-bytes: 262144
              max-patch-source-bytes: 1048576
              max-patch-files: 16
              default-timeout-secs: 120
              max-timeout-secs: 600
              max-output-bytes: 32768)
          ReproSandboxConfig.)))

(def (extend-repro-sandbox-config base-config
                                  max-repro-test-bytes: (max-test #f)
                                  max-patch-source-bytes: (max-patch #f)
                                  max-patch-files: (max-files #f)
                                  default-timeout-secs: (def-to #f)
                                  max-timeout-secs: (max-to #f)
                                  max-output-bytes: (max-out #f))
  (let* ((override
          (.o bind-these: #f
              max-repro-test-bytes: (or max-test (.get base-config max-repro-test-bytes))
              max-patch-source-bytes: (or max-patch (.get base-config max-patch-source-bytes))
              max-patch-files: (or max-files (.get base-config max-patch-files))
              default-timeout-secs: (or def-to (.get base-config default-timeout-secs))
              max-timeout-secs: (or max-to (.get base-config max-timeout-secs))
              max-output-bytes: (or max-out (.get base-config max-output-bytes))))
         (sealed (seal-object! (.mix override base-config))))
    (unless (element? ReproSandboxConfigContract sealed)
      (error "Invalid ReproSandboxConfig" sealed))
    sealed))

(def (repro-sandbox-config->hash cfg)
  (unless (element? ReproSandboxConfigContract cfg)
    (error "Invalid ReproSandboxConfig" cfg))
  (hash (maxReproTestBytes (.get cfg max-repro-test-bytes))
        (maxPatchSourceBytes (.get cfg max-patch-source-bytes))
        (maxPatchFiles (.get cfg max-patch-files))
        (defaultTimeoutSecs (.get cfg default-timeout-secs))
        (maxTimeoutSecs (.get cfg max-timeout-secs))
        (maxOutputBytes (.get cfg max-output-bytes))))

(def (repro-sandbox-config->json cfg)
  (json->string (repro-sandbox-config->hash cfg)))
