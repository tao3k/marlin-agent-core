// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Model gateway, output budgets, durable session replay, and session browsing.

pub(crate) mod context_budget;
pub(crate) mod edge_gateway;
pub(crate) mod journal_gateway;
pub(crate) mod model_catalog;
pub(crate) mod output_limit;
pub(crate) mod replay;
pub(crate) mod session_browser;

pub(crate) use context_budget::ContextBudget;
pub(crate) use edge_gateway::{RuntimeStreamGateway, SharedGateway};
pub(crate) use journal_gateway::{JournalGateway, JournalToolReview, JournalToolReviewOutcome};
pub(crate) use model_catalog::{
    DEFAULT_MODEL_ALIAS, MAX_MODEL_CHOICES, ModelCatalog, ModelRoute,
};
pub(crate) use output_limit::{MAX_COMPLETION_HEAP_BYTES, MAX_RESPONSE_BYTES, OutputLimit};
pub(crate) use replay::{ReplayOutcome, ReplayTurn, load_session};
pub(crate) use session_browser::{OpenedView, SessionBrowser, SessionPageRequestError};
