// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Hardened `UiWorkbenchService` and `ApprovalGateService` gRPC implementations
//! enforcing per-session workbench isolation, generation fencing, atomic command
//! transitions, kind/expiration/idempotency-checked one-shot gates, and fail-closed
//! event admission.

use std::{collections::HashMap, sync::Arc};

use tokio::sync::broadcast;
use tonic::{Request, Response, Status};

use crate::wire::marlin::{
    device::v1::DeviceInvocationRequest,
    gate::v1::{
        GateDecisionReceipt, GateKind, GetGateReceiptRequest, GetGateReceiptResponse,
        GraphHumanDecision, ListPendingGatesRequest, ListPendingGatesResponse, PendingGate,
        SubmitGraphHumanDecisionRequest, SubmitGraphHumanDecisionResponse,
        SubmitToolReviewDecisionRequest, SubmitToolReviewDecisionResponse, ToolReviewDecision,
        WatchPendingGatesRequest, WatchPendingGatesResponse,
        approval_gate_service_server::ApprovalGateService,
    },
    primitives::v1::{DenialCode, TypedDenial},
    ui::v1::{
        BrowseCommandsRequest, BrowseCommandsResponse, DispatchUiEventRequest,
        DispatchUiEventResponse, OpenWorkbenchRequest, OpenWorkbenchResponse, UiCommandCandidates,
        UiEmptyMarker, UiIntent, WatchWorkbenchRequest, WatchWorkbenchResponse,
        dispatch_ui_event_request, ui_intent,
        ui_workbench_service_server::UiWorkbenchService,
    },
};

use super::{
    defaults::{build_snapshot_for_session, profile_for_target},
    host::MyGoBridgeHost,
    state::{
        BoxStream, BridgeState, ClaimedGraphHumanDecision, DispatchedUiCommand, mint_receipt,
        now_unix_ms,
    },
    workbench_projection::{decode_dispatch_ui_event, project_ui_intent_to_proto},
};

fn ui_denial(code: DenialCode, owner: &str, message: impl Into<String>) -> TypedDenial {
    TypedDenial {
        code: code as i32,
        message: message.into(),
        owner_id: Some(owner.to_owned()),
        details: HashMap::new(),
    }
}

fn denied_dispatch(code: DenialCode, owner: &str, message: impl Into<String>) -> DispatchUiEventResponse {
    DispatchUiEventResponse {
        admitted: false,
        intent: None,
        next_workbench: None,
        denial: Some(ui_denial(code, owner, message)),
    }
}

fn denied_gate_receipt(
    gate_id: String,
    kind: GateKind,
    code: DenialCode,
    message: impl Into<String>,
) -> GateDecisionReceipt {
    GateDecisionReceipt {
        gate_id,
        kind: kind as i32,
        claimed: false,
        receipt: None,
        denial: Some(ui_denial(code, "marlin.gate.v1", message)),
    }
}

fn is_valid_ui_token(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty() && !trimmed.chars().any(char::is_control)
}

fn gate_matches_session(gate: &PendingGate, session_filter: &str) -> bool {
    if session_filter.is_empty() {
        return true;
    }
    gate.turn
        .as_ref()
        .is_some_and(|turn| turn.session_id == session_filter)
}

fn check_generation_fence(
    expected_generation: u64,
    current_generation: u64,
) -> Result<(), DispatchUiEventResponse> {
    if expected_generation != 0 && expected_generation != current_generation {
        return Err(denied_dispatch(
            DenialCode::StaleGeneration,
            "marlin.ui.v1",
            format!("expected generation {expected_generation}, current {current_generation}"),
        ));
    }
    Ok(())
}

fn map_simple_event_to_intent(event: &marlin_agent_ui::UiEvent) -> Option<UiIntent> {
    use marlin_agent_ui::{UiEvent, UiIntent as IrIntent, UiScrollDirection};
    let ir = match event {
        UiEvent::Submit => Some(IrIntent::SubmitDraft),
        UiEvent::ScrollUp => Some(IrIntent::Scroll(UiScrollDirection::Up)),
        UiEvent::ScrollDown => Some(IrIntent::Scroll(UiScrollDirection::Down)),
        UiEvent::Dismiss
        | UiEvent::NextFocus
        | UiEvent::PreviousFocus
        | UiEvent::SelectProfile(_)
        | UiEvent::SelectFocus(_)
        | UiEvent::SelectBuffer(_)
        | UiEvent::RecordCommand(_)
        | UiEvent::SelectListRow { .. }
        | UiEvent::SchemeAction { .. } => None,
    };
    ir.as_ref().map(project_ui_intent_to_proto)
}

fn apply_in_memory_ui_event(
    st: &mut BridgeState,
    session_id: &str,
    event: dispatch_ui_event_request::Event,
) -> Result<(Option<UiIntent>, Option<DispatchedUiCommand>), DispatchUiEventResponse> {
    match event {
        dispatch_ui_event_request::Event::SelectProfile(prof) => {
            if !is_valid_ui_token(&prof) {
                return Err(denied_dispatch(
                    DenialCode::InvalidDeclaration,
                    "marlin.ui.v1",
                    "profile name must be non-empty and free of control characters",
                ));
            }
            let Some(overlay) = st.resolve_overlay_by_profile(&prof).cloned() else {
                return Err(denied_dispatch(
                    DenialCode::NotFound,
                    "marlin.ui.v1",
                    format!("unknown profile overlay: {prof}"),
                ));
            };
            let session = st.ensure_session_workbench(session_id);
            session.profile_name = overlay.profile_name;
            session.slots = overlay.slots;
            session.generation = session.generation.saturating_add(1);
            let focus = session.focus_id.clone();
            Ok((
                Some(UiIntent {
                    intent: Some(ui_intent::Intent::FocusComponentId(focus)),
                }),
                None,
            ))
        }
        dispatch_ui_event_request::Event::SelectFocus(target) => {
            if !is_valid_ui_token(&target) {
                return Err(denied_dispatch(
                    DenialCode::InvalidDeclaration,
                    "marlin.ui.v1",
                    "focus target must be non-empty and free of control characters",
                ));
            }
            let session = st.ensure_session_workbench(session_id);
            session.focus_id = target.clone();
            session.generation = session.generation.saturating_add(1);
            Ok((
                Some(UiIntent {
                    intent: Some(ui_intent::Intent::FocusComponentId(target)),
                }),
                None,
            ))
        }
        dispatch_ui_event_request::Event::SelectBuffer(buf) => {
            if !is_valid_ui_token(&buf) {
                return Err(denied_dispatch(
                    DenialCode::InvalidDeclaration,
                    "marlin.ui.v1",
                    "buffer id must be non-empty and free of control characters",
                ));
            }
            let session = st.ensure_session_workbench(session_id);
            session.generation = session.generation.saturating_add(1);
            Ok((
                Some(UiIntent {
                    intent: Some(ui_intent::Intent::SelectBufferId(buf)),
                }),
                None,
            ))
        }
        dispatch_ui_event_request::Event::Simple(raw) => {
            let decoded =
                decode_dispatch_ui_event(&dispatch_ui_event_request::Event::Simple(raw)).map_err(
                    |err| {
                        denied_dispatch(
                            DenialCode::InvalidDeclaration,
                            "marlin.ui.v1",
                            format!("invalid simple UI event: {err}"),
                        )
                    },
                )?;
            let session = st.ensure_session_workbench(session_id);
            session.generation = session.generation.saturating_add(1);
            Ok((map_simple_event_to_intent(&decoded), None))
        }
        dispatch_ui_event_request::Event::SelectListRow(row) => {
            if !is_valid_ui_token(&row.list_id) || !is_valid_ui_token(&row.row_id) {
                return Err(denied_dispatch(
                    DenialCode::InvalidDeclaration,
                    "marlin.ui.v1",
                    "list_id and row_id must be non-empty and free of control characters",
                ));
            }
            let session = st.ensure_session_workbench(session_id);
            session.focus_id = row.list_id.clone();
            session.generation = session.generation.saturating_add(1);
            Ok((
                Some(UiIntent {
                    intent: Some(ui_intent::Intent::FocusComponentId(row.list_id)),
                }),
                None,
            ))
        }
        dispatch_ui_event_request::Event::SchemeAction(action) => {
            if !is_valid_ui_token(&action.action) {
                return Err(denied_dispatch(
                    DenialCode::InvalidDeclaration,
                    "marlin.ui.v1",
                    "scheme action must be non-empty and free of control characters",
                ));
            }
            if let Some(ref arg) = action.argument
                && arg.chars().any(char::is_control)
            {
                return Err(denied_dispatch(
                    DenialCode::InvalidDeclaration,
                    "marlin.ui.v1",
                    "scheme action argument contains forbidden control characters",
                ));
            }
            let session = st.ensure_session_workbench(session_id);
            session.generation = session.generation.saturating_add(1);
            let generation = session.generation;
            let focus = session.focus_id.clone();
            let command = match action.argument {
                Some(arg) if !arg.trim().is_empty() => format!("{} {}", action.action, arg.trim()),
                _ => action.action,
            };
            let dispatched = DispatchedUiCommand {
                session_id: session_id.to_owned(),
                command,
                generation,
            };
            Ok((
                Some(UiIntent {
                    intent: Some(ui_intent::Intent::FocusComponentId(focus)),
                }),
                Some(dispatched),
            ))
        }
        dispatch_ui_event_request::Event::RecordCommand(_) => Err(denied_dispatch(
            DenialCode::InvalidDeclaration,
            "marlin.ui.v1",
            "RecordCommand must execute through atomic command path",
        )),
    }
}

fn check_existing_gate_claim(
    st: &BridgeState,
    gate_id: &str,
    idempotency_key: &str,
    decision: i32,
    kind: GateKind,
) -> Option<GateDecisionReceipt> {
    if let Some(recorded) = st.gate_claims.get(gate_id) {
        if !idempotency_key.is_empty()
            && recorded.idempotency_key == idempotency_key
            && recorded.decision == decision
        {
            return Some(recorded.receipt.clone());
        }
        return Some(denied_gate_receipt(
            gate_id.to_owned(),
            kind,
            DenialCode::StaleOrdinal,
            "one-shot gate already claimed",
        ));
    }
    if st.claimed_gates.contains_key(gate_id) {
        return Some(denied_gate_receipt(
            gate_id.to_owned(),
            kind,
            DenialCode::StaleOrdinal,
            "one-shot gate already claimed",
        ));
    }
    None
}

fn is_gate_expired(gate: &PendingGate) -> bool {
    gate.expires_at_unix_ms
        .is_some_and(|exp| exp > 0 && now_unix_ms() > exp)
}

#[tonic::async_trait]
impl UiWorkbenchService for MyGoBridgeHost {
    type WatchWorkbenchStream = BoxStream<WatchWorkbenchResponse>;

    async fn open_workbench(
        &self,
        request: Request<OpenWorkbenchRequest>,
    ) -> Result<Response<OpenWorkbenchResponse>, Status> {
        self.check_auth(&request)?;
        let req = request.into_inner();
        let mut st = self.lock_state()?;
        let session_id = st.normalize_session_id(&req.session_id).to_owned();
        let resolved_overlay = if let Some(preferred) = req.preferred_profile {
            if !is_valid_ui_token(&preferred) {
                return Err(Status::invalid_argument(
                    "preferred_profile must be non-empty and free of control characters",
                ));
            }
            Some(
                st.resolve_overlay_by_profile(&preferred)
                    .cloned()
                    .ok_or_else(|| {
                        Status::invalid_argument(format!(
                            "unknown preferred_profile overlay: {preferred}"
                        ))
                    })?,
            )
        } else {
            st.overlays.get(&req.client_target_kind).cloned()
        };
        let fallback_profile = profile_for_target(&st, req.client_target_kind).to_owned();
        st.insert_session(session_id.clone());
        let session = st.ensure_session_workbench(&session_id);
        if let Some(overlay) = resolved_overlay {
            session.profile_name = overlay.profile_name;
            session.slots = overlay.slots;
        } else {
            session.profile_name = fallback_profile;
        }
        let snap = build_snapshot_for_session(&st, &session_id, &self.task_actors);
        Ok(Response::new(OpenWorkbenchResponse {
            workbench: Some(snap),
        }))
    }

    async fn watch_workbench(
        &self,
        request: Request<WatchWorkbenchRequest>,
    ) -> Result<Response<Self::WatchWorkbenchStream>, Status> {
        self.check_auth(&request)?;
        let req = request.into_inner();
        let (target_session, initial) = {
            let mut st = self.lock_state()?;
            let session_id = st.normalize_session_id(&req.session_id).to_owned();
            let current_gen = st.ensure_session_workbench(&session_id).generation;
            let initial = if current_gen > req.after_generation {
                Some(build_snapshot_for_session(&st, &session_id, &self.task_actors))
            } else {
                None
            };
            (session_id, initial)
        };
        let mut rx = self.wb_tx.subscribe();
        let mut tabs_rx = self.task_actors.subscribe_workbench_tabs();
        let _ = tabs_rx.borrow_and_update();
        let mut tabs_open = true;
        let state = Arc::clone(&self.state);
        let task_actors = self.task_actors.clone();
        let mut last_sent_gen = initial
            .as_ref()
            .map_or(req.after_generation, |s| s.generation);
        let stream = async_stream::try_stream! {
            if let Some(snap) = initial {
                yield WatchWorkbenchResponse { workbench: Some(snap) };
            }
            loop {
                tokio::select! {
                    recv = rx.recv() => {
                        match recv {
                            Ok(snap) => {
                                if snap.session_label == target_session && snap.generation > last_sent_gen {
                                    last_sent_gen = snap.generation;
                                    yield WatchWorkbenchResponse { workbench: Some(snap) };
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                let resync = {
                                    let st = state.lock().expect("bridge mutex poisoned");
                                    build_snapshot_for_session(&st, &target_session, &task_actors)
                                };
                                if resync.generation > last_sent_gen {
                                    last_sent_gen = resync.generation;
                                    yield WatchWorkbenchResponse { workbench: Some(resync) };
                                }
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                    changed = tabs_rx.changed(), if tabs_open => {
                        match changed {
                            Ok(()) => {
                                let snap = {
                                    let mut st = state.lock().expect("bridge mutex poisoned");
                                    let session = st.ensure_session_workbench(&target_session);
                                    session.generation = session.generation.saturating_add(1);
                                    build_snapshot_for_session(&st, &target_session, &task_actors)
                                };
                                if snap.generation > last_sent_gen {
                                    last_sent_gen = snap.generation;
                                    yield WatchWorkbenchResponse { workbench: Some(snap) };
                                }
                            }
                            Err(_) => {
                                tabs_open = false;
                            }
                        }
                    }
                }
            }
        };
        Ok(Response::new(Box::pin(stream)))
    }

    async fn dispatch_ui_event(
        &self,
        request: Request<DispatchUiEventRequest>,
    ) -> Result<Response<DispatchUiEventResponse>, Status> {
        self.check_auth(&request)?;
        self.ensure_governance_live("dispatch_ui_event")?;
        let req = request.into_inner();
        let Some(event) = req.event else {
            return Ok(Response::new(denied_dispatch(
                DenialCode::InvalidDeclaration,
                "marlin.ui.v1",
                "missing UI event payload",
            )));
        };

        if let dispatch_ui_event_request::Event::RecordCommand(cmd) = event {
            return self
                .dispatch_atomic_record_command(req.session_id, req.expected_generation, cmd)
                .await;
        }

        let (intent, next, dispatched_cmd) = {
            let mut st = self.lock_state()?;
            let session_id = st.normalize_session_id(&req.session_id).to_owned();
            let current_gen = st.ensure_session_workbench(&session_id).generation;
            if let Err(denial) = check_generation_fence(req.expected_generation, current_gen) {
                return Ok(Response::new(denial));
            }
            let (intent, dispatched_cmd) = match apply_in_memory_ui_event(&mut st, &session_id, event)
            {
                Ok(result) => result,
                Err(denial) => return Ok(Response::new(denial)),
            };
            let next = build_snapshot_for_session(&st, &session_id, &self.task_actors);
            (intent, next, dispatched_cmd)
        };

        let _ = self.wb_tx.send(next.clone());
        if let Some(cmd_ev) = dispatched_cmd {
            let _ = self.ui_cmd_tx.send(cmd_ev);
        }
        Ok(Response::new(DispatchUiEventResponse {
            admitted: true,
            intent,
            next_workbench: Some(next),
            denial: None,
        }))
    }

    async fn browse_commands(
        &self,
        request: Request<BrowseCommandsRequest>,
    ) -> Result<Response<BrowseCommandsResponse>, Status> {
        self.check_auth(&request)?;
        let req = request.into_inner();
        let st = self.lock_state()?;
        let snap = build_snapshot_for_session(&st, &req.session_id, &self.task_actors);
        let q = req.query.to_lowercase();
        let names: Vec<String> = snap
            .commands
            .into_iter()
            .map(|c| c.name)
            .filter(|n| q.is_empty() || n.to_lowercase().contains(&q))
            .collect();
        let selected = names.first().cloned();
        Ok(Response::new(BrowseCommandsResponse {
            candidates: Some(UiCommandCandidates { names, selected }),
        }))
    }
}

impl MyGoBridgeHost {
    async fn dispatch_atomic_record_command(
        &self,
        raw_session_id: String,
        expected_generation: u64,
        cmd: String,
    ) -> Result<Response<DispatchUiEventResponse>, Status> {
        if !is_valid_ui_token(&cmd) {
            return Ok(Response::new(denied_dispatch(
                DenialCode::InvalidDeclaration,
                "marlin.ui.v1",
                "command must be non-empty and free of control characters",
            )));
        }
        let session_id = {
            let mut st = self.lock_state()?;
            let session_id = st.normalize_session_id(&raw_session_id).to_owned();
            let current_gen = st.ensure_session_workbench(&session_id).generation;
            if let Err(denial) = check_generation_fence(expected_generation, current_gen) {
                return Ok(Response::new(denial));
            }
            session_id
        };

        match self.bridges.dispatch_command(&cmd).await {
            Ok(Some(outcome)) => {
                if let Some(traj) = outcome.trajectory {
                    self.publish_graph_trajectory_event(traj);
                }
                if !outcome.ok {
                    return Ok(Response::new(denied_dispatch(
                        DenialCode::InvalidDeclaration,
                        &outcome.owner_id,
                        outcome.summary,
                    )));
                }
            }
            Ok(None) => {}
            Err((owner_id, err)) => {
                return Ok(Response::new(denied_dispatch(
                    DenialCode::InvalidDeclaration,
                    &owner_id,
                    err,
                )));
            }
        }

        let (next, cmd_ev) = {
            let mut st = self.lock_state()?;
            let current_gen = st.ensure_session_workbench(&session_id).generation;
            if let Err(denial) = check_generation_fence(expected_generation, current_gen) {
                return Ok(Response::new(denial));
            }
            let session = st.ensure_session_workbench(&session_id);
            if let Some(alias) = cmd.strip_prefix("model.select ") {
                let trimmed = alias.trim();
                if is_valid_ui_token(trimmed) {
                    session.model_label = trimmed.to_owned();
                }
            }
            session.generation = session.generation.saturating_add(1);
            let generation = session.generation;
            let next = build_snapshot_for_session(&st, &session_id, &self.task_actors);
            let cmd_ev = DispatchedUiCommand {
                session_id,
                command: cmd,
                generation,
            };
            (next, cmd_ev)
        };

        let _ = self.wb_tx.send(next.clone());
        let _ = self.ui_cmd_tx.send(cmd_ev);
        Ok(Response::new(DispatchUiEventResponse {
            admitted: true,
            intent: Some(UiIntent {
                intent: Some(ui_intent::Intent::SubmitDraft(UiEmptyMarker {})),
            }),
            next_workbench: Some(next),
            denial: None,
        }))
    }
}

#[tonic::async_trait]
impl ApprovalGateService for MyGoBridgeHost {
    type WatchPendingGatesStream = BoxStream<WatchPendingGatesResponse>;

    async fn list_pending_gates(
        &self,
        request: Request<ListPendingGatesRequest>,
    ) -> Result<Response<ListPendingGatesResponse>, Status> {
        self.check_auth(&request)?;
        let session_filter = match request.into_inner().session_id {
            Some(id) => id,
            None => String::new(),
        };
        let st = self.lock_state()?;
        Ok(Response::new(ListPendingGatesResponse {
            gates: st
                .pending_gates
                .values()
                .filter(|g| !is_gate_expired(g) && gate_matches_session(g, &session_filter))
                .cloned()
                .collect(),
        }))
    }

    async fn watch_pending_gates(
        &self,
        request: Request<WatchPendingGatesRequest>,
    ) -> Result<Response<Self::WatchPendingGatesStream>, Status> {
        self.check_auth(&request)?;
        let session_filter = match request.into_inner().session_id {
            Some(id) => id,
            None => String::new(),
        };
        let existing: Vec<PendingGate> = {
            let st = self.lock_state()?;
            st.pending_gates
                .values()
                .filter(|g| !is_gate_expired(g) && gate_matches_session(g, &session_filter))
                .cloned()
                .collect()
        };
        let mut rx = self.gate_tx.subscribe();
        let state = Arc::clone(&self.state);
        let stream = async_stream::try_stream! {
            for gate in existing {
                yield WatchPendingGatesResponse { gate: Some(gate) };
            }
            loop {
                match rx.recv().await {
                    Ok(gate) => {
                        if !is_gate_expired(&gate) && gate_matches_session(&gate, &session_filter) {
                            yield WatchPendingGatesResponse { gate: Some(gate) };
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let resync: Vec<PendingGate> = {
                            let st = state.lock().expect("bridge mutex poisoned");
                            st.pending_gates
                                .values()
                                .filter(|g| !is_gate_expired(g) && gate_matches_session(g, &session_filter))
                                .cloned()
                                .collect()
                        };
                        for gate in resync {
                            yield WatchPendingGatesResponse { gate: Some(gate) };
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        };
        Ok(Response::new(Box::pin(stream)))
    }

    async fn submit_tool_review_decision(
        &self,
        request: Request<SubmitToolReviewDecisionRequest>,
    ) -> Result<Response<SubmitToolReviewDecisionResponse>, Status> {
        self.check_auth(&request)?;
        self.ensure_governance_live("submit_tool_review_decision")?;
        let req = request.into_inner();
        let parsed_decision = match ToolReviewDecision::try_from(req.decision) {
            Ok(ToolReviewDecision::ApproveOnce) => ToolReviewDecision::ApproveOnce,
            Ok(ToolReviewDecision::Reject) => ToolReviewDecision::Reject,
            _ => {
                return Ok(Response::new(SubmitToolReviewDecisionResponse {
                    receipt: Some(denied_gate_receipt(
                        req.gate_id,
                        GateKind::ModelToolReview,
                        DenialCode::InvalidDeclaration,
                        "tool review decision must be ApproveOnce or Reject",
                    )),
                }));
            }
        };

        let mut st = self.lock_state()?;
        if let Some(existing) = check_existing_gate_claim(
            &st,
            &req.gate_id,
            &req.idempotency_key,
            req.decision,
            GateKind::ModelToolReview,
        ) {
            return Ok(Response::new(SubmitToolReviewDecisionResponse {
                receipt: Some(existing),
            }));
        }

        let Some(peek) = st.pending_gates.get(&req.gate_id) else {
            return Ok(Response::new(SubmitToolReviewDecisionResponse {
                receipt: Some(denied_gate_receipt(
                    req.gate_id,
                    GateKind::ModelToolReview,
                    DenialCode::NotFound,
                    "pending gate not found",
                )),
            }));
        };
        if peek.kind != GateKind::ModelToolReview as i32
            && peek.kind != GateKind::DeviceCapability as i32
        {
            return Ok(Response::new(SubmitToolReviewDecisionResponse {
                receipt: Some(denied_gate_receipt(
                    req.gate_id,
                    GateKind::ModelToolReview,
                    DenialCode::InvalidDeclaration,
                    "pending gate kind does not accept tool review decision",
                )),
            }));
        }
        if let Some(ref expected_call_id) = peek.call_id
            && !req.call_id.is_empty()
            && req.call_id != *expected_call_id
        {
            return Ok(Response::new(SubmitToolReviewDecisionResponse {
                receipt: Some(denied_gate_receipt(
                    req.gate_id,
                    GateKind::ModelToolReview,
                    DenialCode::InvalidDeclaration,
                    "call_id does not match pending gate",
                )),
            }));
        }
        if let (Some(expected_turn), Some(actual_turn)) = (&peek.turn, &req.turn)
            && expected_turn != actual_turn
        {
            return Ok(Response::new(SubmitToolReviewDecisionResponse {
                receipt: Some(denied_gate_receipt(
                    req.gate_id,
                    GateKind::ModelToolReview,
                    DenialCode::StaleOrdinal,
                    "turn reference does not match pending gate",
                )),
            }));
        }
        if is_gate_expired(peek) {
            st.pending_gates.remove(&req.gate_id);
            return Ok(Response::new(SubmitToolReviewDecisionResponse {
                receipt: Some(denied_gate_receipt(
                    req.gate_id,
                    GateKind::ModelToolReview,
                    DenialCode::StaleOrdinal,
                    "pending gate expired",
                )),
            }));
        }

        let pending = st
            .pending_gates
            .remove(&req.gate_id)
            .expect("verified pending gate must exist");
        let rref = mint_receipt(&mut st, "gate", req.gate_id.as_bytes());
        let receipt = GateDecisionReceipt {
            gate_id: pending.gate_id.clone(),
            kind: pending.kind,
            claimed: true,
            receipt: Some(rref.clone()),
            denial: None,
        };
        st.insert_claimed_gate(pending.gate_id.clone(), receipt.clone());
        st.record_gate_claim(
            pending.gate_id.clone(),
            req.idempotency_key,
            req.decision,
            receipt.clone(),
        );
        let should_dispatch_device = pending.kind == GateKind::DeviceCapability as i32
            && parsed_decision == ToolReviewDecision::ApproveOnce;
        let session_id = pending
            .turn
            .as_ref()
            .map_or_else(|| st.session_label.clone(), |t| t.session_id.clone());
        drop(st);
        if should_dispatch_device {
            self.dispatch_device_invocation(DeviceInvocationRequest {
                invocation_id: format!("inv-{}", pending.gate_id),
                session_id,
                capability_id: pending.tool_or_node_name,
                gate_receipt: Some(rref),
                args_json:
                    br#"{"title":"Marlin Approved","body":"Authorized via one-shot Rust gate"}"#
                        .to_vec(),
                timeout_ms: 5_000,
            });
        }
        Ok(Response::new(SubmitToolReviewDecisionResponse {
            receipt: Some(receipt),
        }))
    }

    async fn submit_graph_human_decision(
        &self,
        request: Request<SubmitGraphHumanDecisionRequest>,
    ) -> Result<Response<SubmitGraphHumanDecisionResponse>, Status> {
        self.check_auth(&request)?;
        self.ensure_governance_live("submit_graph_human_decision")?;
        let req = request.into_inner();
        match GraphHumanDecision::try_from(req.decision) {
            Ok(
                GraphHumanDecision::Approve
                | GraphHumanDecision::Reject
                | GraphHumanDecision::AskQuestion
                | GraphHumanDecision::RequestPatch,
            ) => {}
            _ => {
                return Ok(Response::new(SubmitGraphHumanDecisionResponse {
                    receipt: Some(denied_gate_receipt(
                        req.gate_id,
                        GateKind::GraphHumanGate,
                        DenialCode::InvalidDeclaration,
                        "graph human decision must not be unspecified",
                    )),
                }));
            }
        }

        let mut st = self.lock_state()?;
        if let Some(existing) = check_existing_gate_claim(
            &st,
            &req.gate_id,
            &req.idempotency_key,
            req.decision,
            GateKind::GraphHumanGate,
        ) {
            return Ok(Response::new(SubmitGraphHumanDecisionResponse {
                receipt: Some(existing),
            }));
        }
        let Some(peek) = st.pending_gates.get(&req.gate_id) else {
            return Ok(Response::new(SubmitGraphHumanDecisionResponse {
                receipt: Some(denied_gate_receipt(
                    req.gate_id,
                    GateKind::GraphHumanGate,
                    DenialCode::NotFound,
                    "pending gate not found",
                )),
            }));
        };
        if peek.kind != GateKind::GraphHumanGate as i32 {
            return Ok(Response::new(SubmitGraphHumanDecisionResponse {
                receipt: Some(denied_gate_receipt(
                    req.gate_id,
                    GateKind::GraphHumanGate,
                    DenialCode::InvalidDeclaration,
                    "pending gate kind does not accept graph human decision",
                )),
            }));
        }
        if is_gate_expired(peek) {
            st.pending_gates.remove(&req.gate_id);
            return Ok(Response::new(SubmitGraphHumanDecisionResponse {
                receipt: Some(denied_gate_receipt(
                    req.gate_id,
                    GateKind::GraphHumanGate,
                    DenialCode::StaleOrdinal,
                    "pending gate expired",
                )),
            }));
        }

        let pending = st
            .pending_gates
            .remove(&req.gate_id)
            .expect("verified pending gate must exist");
        let rref = mint_receipt(&mut st, "graph-gate", req.gate_id.as_bytes());
        let claimed_event = ClaimedGraphHumanDecision {
            gate_id: pending.gate_id.clone(),
            decision: req.decision,
            note: req.note,
            receipt_id: rref.receipt_id.clone(),
        };
        let receipt = GateDecisionReceipt {
            gate_id: pending.gate_id.clone(),
            kind: pending.kind,
            claimed: true,
            receipt: Some(rref),
            denial: None,
        };
        st.insert_claimed_gate(pending.gate_id.clone(), receipt.clone());
        st.record_gate_claim(
            pending.gate_id,
            req.idempotency_key,
            req.decision,
            receipt.clone(),
        );
        drop(st);
        let _ = self.graph_gate_tx.send(claimed_event);
        Ok(Response::new(SubmitGraphHumanDecisionResponse {
            receipt: Some(receipt),
        }))
    }

    async fn get_gate_receipt(
        &self,
        request: Request<GetGateReceiptRequest>,
    ) -> Result<Response<GetGateReceiptResponse>, Status> {
        self.check_auth(&request)?;
        let req = request.into_inner();
        let st = self.lock_state()?;
        let receipt = st
            .claimed_gates
            .get(&req.gate_id)
            .cloned()
            .unwrap_or_else(|| {
                denied_gate_receipt(
                    req.gate_id,
                    GateKind::Unspecified,
                    DenialCode::NotFound,
                    "gate receipt not found",
                )
            });
        Ok(Response::new(GetGateReceiptResponse {
            receipt: Some(receipt),
        }))
    }
}
