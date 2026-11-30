// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Cedar policy admission and governance receipt bridge between Scheme and Rust kernel.

use marlin_agent_kernel::{
    BreakerActor, BreakerActorId, CedarPolicyId, DerivationId, GovernanceAdmissionError,
    GovernanceProofDigest, GovernanceProofEnvelope, GovernanceProofEpoch, GovernedSubjectName,
    SynthesizedCedarPolicy, infer_actor_roles,
};

use super::fact_store::{CedarProbeResult, GovernanceFactStore};

use crate::{
    GovernancePolicyVectorProjection, GovernancePolicyVectorRequest,
};

/// Validates that an RFC 9470 / NIST 800-63 Authentication Context Class Reference (`acr`)
/// meets the high-assurance human MFA floor required for E-Stop circuit-breaker re-arm (SM30).
pub fn is_verified_mfa_acr(acr: &str) -> bool {
    let trimmed = acr.trim();
    if matches!(
        trimmed,
        "urn:ietf:params:oauth:acr:mfa"
            | "urn:ietf:params:oauth:acr:phr"
            | "urn:ietf:params:oauth:acr:phrh"
            | "urn:nist:800-63:aal:2"
            | "urn:nist:800-63:aal:3"
    ) {
        return true;
    }
    if let Some(suffix) = trimmed.strip_prefix("urn:marlin:acr:mfa:") {
        return !suffix.is_empty()
            && suffix.len() <= 64
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    }
    false
}

/// Parses RFC 9470 Step-Up attestation from an `ApprovalGateService` human decision note:
/// `stepup-verified:actor=<human-id>:acr=<acr-uri>`.
///
/// Missing step-up markers, duplicate keys, weak/unallowlisted ACR URNs, or non-human
/// identities (`agent*`/`bot*`/`llm*`/`worker*`/`scheme-sandbox*`/`system*`/`service*`)
/// are classified as `UnverifiedActor` / `Agent` so `ExecutionCircuitBreaker::rearm` fails closed.
pub fn parse_verified_step_up_actor(note: Option<&str>) -> Result<BreakerActor, String> {
    let raw = note.unwrap_or("").trim();
    let Some(rest) = raw.strip_prefix("stepup-verified:") else {
        let fallback_id = BreakerActorId::new("unverified-operator")
            .map_err(|e| format!("invalid fallback actor: {e}"))?;
        return Ok(BreakerActor::UnverifiedActor(fallback_id));
    };

    let mut actor: Option<String> = None;
    let mut acr: Option<String> = None;
    for segment in rest.split(':') {
        if let Some(v) = segment.strip_prefix("actor=") {
            if actor.is_some() {
                let fallback_id = BreakerActorId::new("duplicate-actor-param")
                    .map_err(|e| format!("invalid fallback actor: {e}"))?;
                return Ok(BreakerActor::UnverifiedActor(fallback_id));
            }
            actor = Some(v.trim().to_owned());
        } else if let Some(v) = segment.strip_prefix("acr=") {
            if acr.is_some() {
                let fallback_id = BreakerActorId::new("duplicate-acr-param")
                    .map_err(|e| format!("invalid fallback actor: {e}"))?;
                return Ok(BreakerActor::UnverifiedActor(fallback_id));
            }
            acr = Some(v.trim().to_owned());
        } else if let Some(acr_buf) = acr.as_mut() {
            // Preserve colons inside URN ACR values (e.g. `urn:ietf:params:oauth:acr:mfa`),
            // while still rejecting embedded `key=` smuggling.
            if segment.contains('=') {
                let fallback_id = BreakerActorId::new("smuggled-acr-param")
                    .map_err(|e| format!("invalid fallback actor: {e}"))?;
                return Ok(BreakerActor::UnverifiedActor(fallback_id));
            }
            acr_buf.push(':');
            acr_buf.push_str(segment);
        } else {
            let fallback_id = BreakerActorId::new("unexpected-stepup-segment")
                .map_err(|e| format!("invalid fallback actor: {e}"))?;
            return Ok(BreakerActor::UnverifiedActor(fallback_id));
        }
    }

    let actor = actor.unwrap_or_default();
    if actor.is_empty() {
        let fallback_id = BreakerActorId::new("missing-actor")
            .map_err(|e| format!("invalid missing actor id: {e}"))?;
        return Ok(BreakerActor::UnverifiedActor(fallback_id));
    }

    let actor_id = BreakerActorId::new(actor.clone()).map_err(|e| format!("invalid actor: {e}"))?;
    let lower = actor.to_ascii_lowercase();
    if !infer_actor_roles(&actor).is_empty()
        || lower.starts_with("system")
        || lower.starts_with("service")
    {
        return Ok(BreakerActor::Agent(actor_id));
    }
    let acr = acr.unwrap_or_default();
    if !is_verified_mfa_acr(&acr) {
        return Ok(BreakerActor::UnverifiedActor(actor_id));
    }
    Ok(BreakerActor::VerifiedHuman(actor_id))
}

/// Converts a zero-JSON 14-slot Gambit Scheme vector projection into a validated
/// kernel `GovernanceProofEnvelope`.
pub fn projection_to_kernel_envelope(
    proj: &GovernancePolicyVectorProjection,
) -> Result<GovernanceProofEnvelope, GovernanceAdmissionError> {
    let mut fenced_actors = Vec::with_capacity(proj.fenced_actors.len());
    for actor in &proj.fenced_actors {
        fenced_actors.push(GovernedSubjectName::new(actor.clone())?);
    }
    let mut blocked_tools = Vec::with_capacity(proj.blocked_tools.len());
    for tool in &proj.blocked_tools {
        blocked_tools.push(GovernedSubjectName::new(tool.clone())?);
    }
    let mut retracted_conclusions = Vec::with_capacity(proj.retracted_conclusions.len());
    for deriv in &proj.retracted_conclusions {
        retracted_conclusions.push(DerivationId::new(deriv.clone())?);
    }
    let mut cedar_policies = Vec::with_capacity(proj.cedar_policies.len());
    for (id, source) in &proj.cedar_policies {
        cedar_policies.push(SynthesizedCedarPolicy {
            policy_id: CedarPolicyId::new(id.clone())?,
            source: source.clone(),
        });
    }
    Ok(GovernanceProofEnvelope {
        schema_version: proj.schema_version,
        admitted: proj.admitted,
        revocation_epoch: GovernanceProofEpoch::new(proj.revocation_epoch)?,
        policy_revision: proj.policy_revision,
        assessment_digest: GovernanceProofDigest::new(proj.assessment_digest.clone())?,
        taint_proof_digest: GovernanceProofDigest::new(proj.taint_proof_digest.clone())?,
        fixpoint_proof_digest: GovernanceProofDigest::new(proj.fixpoint_proof_digest.clone())?,
        temporal_proof_digest: GovernanceProofDigest::new(proj.temporal_proof_digest.clone())?,
        invalidation_digest: GovernanceProofDigest::new(proj.invalidation_digest.clone())?,
        rejection_reasons: proj.rejection_reasons.clone(),
        fenced_actors,
        blocked_tools,
        retracted_conclusions,
        cedar_policies,
    })
}

/// Canonical multi-layer threat incident request fed to live Gerbil Scheme
/// (`POO × ASCENT Delegation/Taint/Breaker Fixpoint × Bi-Temporal TM Retraction × Cedar`).
pub fn default_incident_governance_request(
    revocation_epoch: u64,
    policy_revision: u64,
) -> GovernancePolicyVectorRequest {
    GovernancePolicyVectorRequest {
        delegation_edges: vec![
            ("alice".to_owned(), "agent-lead".to_owned()),
            ("agent-lead".to_owned(), "agent-sub".to_owned()),
        ],
        revoked_actors: vec!["alice".to_owned()],
        taint_edges: vec![
            ("chat-ext".to_owned(), "shared-ctx".to_owned()),
            ("shared-ctx".to_owned(), "os-shell".to_owned()),
        ],
        taint_sources: vec!["chat-ext".to_owned()],
        taint_sinks: vec!["os-shell".to_owned()],
        taint_sanitizers: Vec::new(),
        context_entries: vec![("secret-doc".to_owned(), "private".to_owned())],
        context_flows: vec![("secret-doc".to_owned(), "ext-webhook".to_owned())],
        target_scopes: vec![("ext-webhook".to_owned(), "external".to_owned())],
        declassified_entries: Vec::new(),
        tripped_breakers: vec!["exec-breaker-1".to_owned()],
        breaker_tools: vec![("exec-breaker-1".to_owned(), "os-shell".to_owned())],
        retracted_subjects: vec!["human-session-alice".to_owned()],
        revocation_epoch,
        policy_revision,
        derivation_specs: Vec::new(),
    }
}

/// Clean sanitized governance baseline request fed to live Gerbil Scheme.
pub fn default_clean_governance_request(
    revocation_epoch: u64,
    policy_revision: u64,
) -> GovernancePolicyVectorRequest {
    GovernancePolicyVectorRequest {
        delegation_edges: vec![("ops-admin".to_owned(), "ops-bob".to_owned())],
        revoked_actors: Vec::new(),
        taint_edges: vec![
            ("chat-ext".to_owned(), "human-gate".to_owned()),
            ("human-gate".to_owned(), "os-shell".to_owned()),
        ],
        taint_sources: vec!["chat-ext".to_owned()],
        taint_sinks: vec!["os-shell".to_owned()],
        taint_sanitizers: vec!["human-gate".to_owned()],
        context_entries: Vec::new(),
        context_flows: Vec::new(),
        target_scopes: Vec::new(),
        declassified_entries: Vec::new(),
        tripped_breakers: Vec::new(),
        breaker_tools: Vec::new(),
        retracted_subjects: Vec::new(),
        revocation_epoch,
        policy_revision,
        derivation_specs: Vec::new(),
    }
}

#[derive(Default)]
pub(super) struct HostGovernanceMeta {
    pub(super) active_rearm_gate_id: Option<String>,
    pub(super) rearm_gate_seq: u64,
    pub(super) policy_revision_seq: u64,
    pub(super) cedar_probe_seq: u64,
    pub(super) last_cedar_probe: Option<CedarProbeResult>,
    pub(super) last_event_note: String,
    pub(super) facts: GovernanceFactStore,
}
