// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Bridge state, domain identifiers, SHA-256 receipt minter, and bounded
//! retention structures for the MyGo gRPC services.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    pin::Pin,
    time::{SystemTime, UNIX_EPOCH},
};

use marlin_agent_runtime::plugin::PanelPluginHost;
use marlin_agent_ui::{
    UiMyGoPluginRuntime, UiMyGoProfileOverlay, UiMyGoSlotCardinality, UiMyGoTargetKind,
    UiWorkbench,
};
use sha2::{Digest, Sha256};
use tokio_stream::Stream;
use tonic::{Status, metadata::MetadataMap};

use crate::wire::marlin::{
    device::v1::{DeviceCapabilityDescriptor, DeviceInvocationRequest, DeviceInvocationResult},
    gate::v1::{GateDecisionReceipt, PendingGate},
    plugin::v1::PanelRuntimeKind,
    primitives::v1::{ReceiptRef, TargetKind},
    projection::v1::{GraphRecordView, GraphTrajectoryEvent},
    ui::v1::{SlotCardinality, SlotDeclaration, UiCommand, UiKeyBinding, UiTransient},
};

pub(super) type AuthorizeFn = dyn Fn(&MetadataMap) -> Result<(), Status> + Send + Sync;
pub(super) type BoxStream<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send + 'static>>;

/// Typed semantic identifier for a connected MyGo device node.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DeviceId(String);

impl DeviceId {
    /// Wrap a device identifier string in the domain newtype.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Borrow the underlying device identifier string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for DeviceId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<&str> for DeviceId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for DeviceId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// Typed semantic identifier for a host-dispatched `device.*` invocation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DeviceInvocationId(String);

impl DeviceInvocationId {
    /// Wrap an invocation identifier string in the domain newtype.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Borrow the underlying invocation identifier string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for DeviceInvocationId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<&str> for DeviceInvocationId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for DeviceInvocationId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// Typed layout kind projected from a `scheme/ui-mygo` Target Profile Overlay.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OverlayLayoutKind(String);

impl OverlayLayoutKind {
    /// Wrap a layout kind string in the domain newtype.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Borrow the underlying layout kind string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for OverlayLayoutKind {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<&str> for OverlayLayoutKind {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for OverlayLayoutKind {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// Typed Rust projection of one `scheme/ui-mygo` Target Profile Overlay.
/// Mirrors the native Scheme vector emitted by `project-profile-overlay`.
#[derive(Clone, Debug)]
pub struct SchemeOverlayProjection {
    pub target_kind: TargetKind,
    pub profile_name: String,
    pub layout_kind: OverlayLayoutKind,
    pub allowed_runtimes: Vec<PanelRuntimeKind>,
    pub device_protocols: Vec<String>,
    pub slots: Vec<SlotDeclaration>,
}

impl SchemeOverlayProjection {
    /// Enforce the exact Scheme `ui-mygo` and Quint formal security invariants:
    /// 1. `approval.gate` must exist, be locked (`allow_untrusted_plugin == false`),
    ///    and be owned by Tier-0 `host.gate`.
    /// 2. No slot may reference legacy `native.*` renderers.
    /// 3. iOS/Android overlays permit `Declarative` packs only (App Store policy).
    pub fn validate(&self) -> Result<(), String> {
        let mut saw_gate = false;
        for sl in &self.slots {
            if sl.fallback_renderer.starts_with("native.") {
                return Err(format!(
                    "slot {:?} uses disallowed legacy native.* renderer {:?}",
                    sl.slot_id, sl.fallback_renderer
                ));
            }
            if sl.slot_id == "approval.gate" {
                saw_gate = true;
                if sl.allow_untrusted_plugin || sl.fallback_renderer != "host.gate" {
                    return Err(
                        "approval.gate must disable untrusted plugins and bind host.gate"
                            .to_owned(),
                    );
                }
            }
        }
        if !saw_gate {
            return Err("profile overlay missing mandatory approval.gate slot".to_owned());
        }
        if matches!(
            self.target_kind,
            TargetKind::MobileIos | TargetKind::MobileAndroid
        ) && self
            .allowed_runtimes
            .iter()
            .any(|r| *r != PanelRuntimeKind::Declarative)
        {
            return Err(format!(
                "mobile target {:?} permits declarative runtimes only",
                self.target_kind
            ));
        }
        Ok(())
    }
}

/// Convert a validated `scheme/ui-mygo` overlay from `marlin-agent-ui` into `SchemeOverlayProjection`.
pub fn overlay_from_ui_mygo(
    overlay: &UiMyGoProfileOverlay,
) -> Result<SchemeOverlayProjection, String> {
    let target_kind = match overlay.target_kind {
        UiMyGoTargetKind::DesktopMacos => TargetKind::DesktopMacos,
        UiMyGoTargetKind::DesktopLinux => TargetKind::DesktopLinux,
        UiMyGoTargetKind::DesktopWindows => TargetKind::DesktopWindows,
        UiMyGoTargetKind::MobileIos => TargetKind::MobileIos,
        UiMyGoTargetKind::MobileAndroid => TargetKind::MobileAndroid,
        UiMyGoTargetKind::RemoteHeadless => TargetKind::RemoteHeadless,
    };
    let allowed_runtimes = overlay
        .allowed_runtimes
        .iter()
        .map(|runtime| match runtime {
            UiMyGoPluginRuntime::Declarative => PanelRuntimeKind::Declarative,
            UiMyGoPluginRuntime::WebviewUntrusted => PanelRuntimeKind::WebviewUntrusted,
            UiMyGoPluginRuntime::WasmUiIr => PanelRuntimeKind::WasmUiIr,
            UiMyGoPluginRuntime::MygoJsWasm => PanelRuntimeKind::MygoJsWasm,
        })
        .collect();
    let slots = overlay
        .slots
        .iter()
        .map(|slot| SlotDeclaration {
            slot_id: slot.slot_id.as_str().to_owned(),
            cardinality: match slot.cardinality {
                UiMyGoSlotCardinality::Single => SlotCardinality::Single as i32,
                UiMyGoSlotCardinality::List => SlotCardinality::List as i32,
                UiMyGoSlotCardinality::Keyed => SlotCardinality::Keyed as i32,
            },
            fallback_renderer: slot.fallback_renderer.as_str().to_owned(),
            allow_untrusted_plugin: slot.allow_untrusted_plugin,
        })
        .collect();
    let projected = SchemeOverlayProjection {
        target_kind,
        profile_name: overlay.target_kind.profile_name().to_owned(),
        layout_kind: OverlayLayoutKind::new(overlay.layout_kind.as_str()),
        allowed_runtimes,
        device_protocols: overlay
            .device_protocols
            .iter()
            .map(|protocol| protocol.as_str().to_owned())
            .collect(),
        slots,
    };
    projected.validate()?;
    Ok(projected)
}

/// Notification emitted after a one-shot `GraphHumanGate` is durably claimed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaimedGraphHumanDecision {
    pub gate_id: String,
    pub decision: i32,
    pub note: Option<String>,
    pub receipt_id: String,
}

/// Notification emitted when a UI client dispatches a declarative command via
/// `DispatchUiEventRequest::RecordCommand`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DispatchedUiCommand {
    pub session_id: String,
    pub command: String,
    pub generation: u64,
}

/// Routed device invocation carrying optional target `device_id` confinement.
#[derive(Clone, Debug)]
pub(super) struct RoutedDeviceInvocation {
    pub(super) target_device_id: Option<String>,
    pub(super) request: DeviceInvocationRequest,
}

/// Per-session isolated workbench state so concurrent clients cannot clobber each other.
#[derive(Clone, Debug)]
pub(super) struct SessionWorkbenchState {
    pub(super) generation: u64,
    pub(super) profile_name: String,
    pub(super) focus_id: String,
    pub(super) model_label: String,
    pub(super) slots: Vec<SlotDeclaration>,
}

/// Recorded idempotency claim for one gate decision.
#[derive(Clone, Debug)]
pub(super) struct RecordedGateClaim {
    pub(super) idempotency_key: String,
    pub(super) decision: i32,
    pub(super) receipt: GateDecisionReceipt,
}

/// Bounded retention limits refining `dev/quint/stability/MarlinMyGoBridgeStabilityOverlay.qnt` (SM3c).
pub(super) const MAX_BRIDGE_ARTIFACTS: usize = 64;
pub(super) const MAX_BRIDGE_ARTIFACT_BYTES: usize = 16 * 1024 * 1024;
pub(super) const MAX_BRIDGE_RECORDS: usize = 256;

pub(super) struct BridgeState {
    pub(super) generation: u64,
    pub(super) profile_name: String,
    pub(super) focus_id: String,
    pub(super) model_label: String,
    pub(super) session_label: String,
    pub(super) overlays: BTreeMap<i32, SchemeOverlayProjection>,
    pub(super) slots: Vec<SlotDeclaration>,
    pub(super) scheme_workbench: Option<UiWorkbench>,
    pub(super) session_workbenches: BTreeMap<String, SessionWorkbenchState>,
    pub(super) session_workbench_order: VecDeque<String>,
    pub(super) sessions: BTreeSet<String>,
    pub(super) session_order: VecDeque<String>,
    pub(super) pending_gates: BTreeMap<String, PendingGate>,
    pub(super) pending_gate_order: VecDeque<String>,
    pub(super) claimed_gates: BTreeMap<String, GateDecisionReceipt>,
    pub(super) claimed_gate_order: VecDeque<String>,
    pub(super) gate_claims: BTreeMap<String, RecordedGateClaim>,
    pub(super) gate_claim_order: VecDeque<String>,
    pub(super) panel_host: PanelPluginHost,
    pub(super) receipt_seq: u64,
    pub(super) registered_devices: BTreeMap<String, String>,
    pub(super) device_capabilities: BTreeMap<String, Vec<DeviceCapabilityDescriptor>>,
    pub(super) device_order: VecDeque<String>,
    pub(super) active_leases: BTreeMap<String, String>,
    pub(super) device_leases: BTreeMap<String, String>,
    pub(super) next_lease_seq: u64,
    pub(super) in_flight_invocations: BTreeMap<String, String>,
    pub(super) in_flight_invocation_order: VecDeque<String>,
    pub(super) device_results: BTreeMap<String, DeviceInvocationResult>,
    pub(super) device_result_order: VecDeque<String>,
    pub(super) capture_keys: BTreeSet<String>,
    pub(super) capture_key_order: VecDeque<String>,
    pub(super) artifacts: BTreeMap<String, Vec<u8>>,
    pub(super) artifact_order: VecDeque<String>,
    pub(super) graph_projection_records: Vec<GraphRecordView>,
    pub(super) graph_trajectory_history: Vec<GraphTrajectoryEvent>,
    pub(super) scheme_commands: Vec<UiCommand>,
    pub(super) scheme_keymap: Vec<UiKeyBinding>,
    pub(super) scheme_transients: Vec<UiTransient>,
}

fn insert_bounded_map<V>(
    map: &mut BTreeMap<String, V>,
    order: &mut VecDeque<String>,
    limit: usize,
    key: String,
    value: V,
) {
    if !map.contains_key(&key) {
        while map.len() >= limit {
            let Some(evict_id) = order.pop_front() else {
                break;
            };
            map.remove(&evict_id);
        }
        order.push_back(key.clone());
    }
    map.insert(key, value);
}

impl BridgeState {
    pub(super) fn normalize_session_id<'a>(&'a self, raw: &'a str) -> &'a str {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            self.session_label.as_str()
        } else {
            trimmed
        }
    }

    pub(super) fn ensure_session_workbench(
        &mut self,
        raw_session_id: &str,
    ) -> &mut SessionWorkbenchState {
        let key = self.normalize_session_id(raw_session_id).to_owned();
        if !self.session_workbenches.contains_key(&key) {
            let initial = SessionWorkbenchState {
                generation: self.generation,
                profile_name: self.profile_name.clone(),
                focus_id: self.focus_id.clone(),
                model_label: self.model_label.clone(),
                slots: self.slots.clone(),
            };
            insert_bounded_map(
                &mut self.session_workbenches,
                &mut self.session_workbench_order,
                MAX_BRIDGE_RECORDS,
                key.clone(),
                initial,
            );
        }
        self.session_workbenches
            .get_mut(&key)
            .expect("session workbench just ensured")
    }

    pub(super) fn resolve_overlay_by_profile(
        &self,
        profile_name: &str,
    ) -> Option<&SchemeOverlayProjection> {
        self.overlays
            .values()
            .find(|overlay| overlay.profile_name == profile_name)
    }

    pub(super) fn insert_session(&mut self, session_id: String) {
        if self.sessions.contains(&session_id) {
            return;
        }
        while self.sessions.len() >= MAX_BRIDGE_RECORDS {
            let Some(evict_id) = self.session_order.pop_front() else {
                break;
            };
            self.sessions.remove(&evict_id);
        }
        self.session_order.push_back(session_id.clone());
        self.sessions.insert(session_id);
    }

    pub(super) fn insert_pending_gate(&mut self, gate: PendingGate) {
        insert_bounded_map(
            &mut self.pending_gates,
            &mut self.pending_gate_order,
            MAX_BRIDGE_RECORDS,
            gate.gate_id.clone(),
            gate,
        );
    }

    pub(super) fn insert_artifact(&mut self, id: String, bytes: Vec<u8>) {
        insert_bounded_map(
            &mut self.artifacts,
            &mut self.artifact_order,
            MAX_BRIDGE_ARTIFACTS,
            id,
            bytes,
        );
    }

    pub(super) fn insert_claimed_gate(&mut self, gate_id: String, receipt: GateDecisionReceipt) {
        insert_bounded_map(
            &mut self.claimed_gates,
            &mut self.claimed_gate_order,
            MAX_BRIDGE_RECORDS,
            gate_id,
            receipt,
        );
    }

    pub(super) fn record_gate_claim(
        &mut self,
        gate_id: String,
        idempotency_key: String,
        decision: i32,
        receipt: GateDecisionReceipt,
    ) {
        insert_bounded_map(
            &mut self.gate_claims,
            &mut self.gate_claim_order,
            MAX_BRIDGE_RECORDS,
            gate_id,
            RecordedGateClaim {
                idempotency_key,
                decision,
                receipt,
            },
        );
    }

    pub(super) fn record_in_flight_invocation(&mut self, invocation_id: String, device_id: String) {
        insert_bounded_map(
            &mut self.in_flight_invocations,
            &mut self.in_flight_invocation_order,
            MAX_BRIDGE_RECORDS,
            invocation_id,
            device_id,
        );
    }

    pub(super) fn device_advertises_capability(&self, device_id: &str, capability_id: &str) -> bool {
        self.device_capabilities
            .get(device_id)
            .is_some_and(|caps| caps.iter().any(|cap| cap.capability_id == capability_id))
    }

    pub(super) fn find_device_for_capability(&self, capability_id: &str) -> Option<String> {
        self.device_capabilities
            .iter()
            .find(|(_, caps)| caps.iter().any(|cap| cap.capability_id == capability_id))
            .map(|(device_id, _)| device_id.clone())
    }

    pub(super) fn insert_device_result(
        &mut self,
        invocation_id: String,
        result: DeviceInvocationResult,
    ) {
        self.in_flight_invocations.remove(&invocation_id);
        insert_bounded_map(
            &mut self.device_results,
            &mut self.device_result_order,
            MAX_BRIDGE_RECORDS,
            invocation_id,
            result,
        );
    }

    pub(super) fn insert_capture_key(&mut self, key: String) -> bool {
        if self.capture_keys.contains(&key) {
            return false;
        }
        while self.capture_keys.len() >= MAX_BRIDGE_RECORDS {
            let Some(evict_key) = self.capture_key_order.pop_front() else {
                break;
            };
            self.capture_keys.remove(&evict_key);
        }
        self.capture_key_order.push_back(key.clone());
        self.capture_keys.insert(key)
    }

    pub(super) fn register_device(
        &mut self,
        device_id: String,
        overlay: String,
        capabilities: Vec<DeviceCapabilityDescriptor>,
    ) -> String {
        if !self.registered_devices.contains_key(&device_id) {
            while self.registered_devices.len() >= MAX_BRIDGE_RECORDS {
                let Some(evict_id) = self.device_order.pop_front() else {
                    break;
                };
                self.registered_devices.remove(&evict_id);
                self.device_capabilities.remove(&evict_id);
                if let Some(old_lease) = self.device_leases.remove(&evict_id) {
                    self.active_leases.remove(&old_lease);
                }
            }
            self.device_order.push_back(device_id.clone());
        }
        if let Some(prev_lease) = self.device_leases.remove(&device_id) {
            self.active_leases.remove(&prev_lease);
        }
        self.next_lease_seq = self.next_lease_seq.saturating_add(1);
        let lease_id = format!("lease-{device_id}-{}", self.next_lease_seq);
        self.active_leases
            .insert(lease_id.clone(), device_id.clone());
        self.device_leases
            .insert(device_id.clone(), lease_id.clone());
        self.registered_devices.insert(device_id.clone(), overlay);
        self.device_capabilities.insert(device_id, capabilities);
        lease_id
    }

    /// Update capabilities strictly for a registered `lease_id` bound in `active_leases` (SM28).
    /// Returns `Some(device_id)` on valid lease, or `None` on forged or revoked leases.
    pub(super) fn update_device_capabilities(
        &mut self,
        lease_id: &str,
        capabilities: Vec<DeviceCapabilityDescriptor>,
    ) -> Option<String> {
        let device_id = self.active_leases.get(lease_id).cloned()?;
        if !self.registered_devices.contains_key(&device_id) {
            self.active_leases.remove(lease_id);
            return None;
        }
        self.device_capabilities
            .insert(device_id.clone(), capabilities);
        Some(device_id)
    }
}

pub(super) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Cryptographic SHA-256 digest over raw artifact bytes.
pub(super) fn sha256_bytes(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

/// Cryptographic domain-separated SHA-256 receipt minter.
pub(super) fn mint_receipt(st: &mut BridgeState, domain: &str, material: &[u8]) -> ReceiptRef {
    st.receipt_seq = st.receipt_seq.saturating_add(1);
    let mut hasher = Sha256::new();
    hasher.update((domain.len() as u64).to_be_bytes());
    hasher.update(domain.as_bytes());
    hasher.update(st.receipt_seq.to_be_bytes());
    hasher.update((material.len() as u64).to_be_bytes());
    hasher.update(material);
    let digest = hasher.finalize().to_vec();
    ReceiptRef {
        receipt_id: format!("rcpt-{domain}-{}", st.receipt_seq),
        owner_domain: domain.to_owned(),
        digest_sha256: digest,
        committed_at_unix_ms: now_unix_ms(),
    }
}
