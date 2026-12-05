;;; SPDX-FileCopyrightText: 2026 tao3k team and Contributors
;;;
;;; SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

;;; Typed publication contract for the Scheme-owned terminal workbench.
;;; Canonical definitions live in `ui-components/ui-contract.ss` to keep
;;; `ui-components -> scheme-package-hooks -> ui` strictly acyclic.
(import (only-in "../ui-components/ui-contract.ss" UiScopeContract ui-method-factories?))

(export UiScopeContract ui-method-factories?)
