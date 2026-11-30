// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Durable MGV1 checkpoint serialization and integrity verification for governance state.

use std::collections::BTreeMap;

use crate::execution_breaker::{BreakerTripEpoch, BreakerTripReason};
use crate::{CedarPolicyId, DerivationId, GovernedSubjectName};

use super::codec::{
    ByteCursor, constant_time_eq_32, put_opt_str, put_str, put_str_iter, put_str_vec, put_u32,
    put_u64, sha256_bytes,
};
use super::types::{
    GOVERNANCE_DURABLE_CHECKPOINT_MAGIC, GOVERNANCE_DURABLE_CHECKPOINT_VERSION,
    GovernanceAdmissionError, GovernanceProofDigest, GovernanceProofEpoch,
    SynthesizedCedarPolicy,
};

/// Durable tamper-evident checkpoint snapshot of `GovernanceAdmissionGate`
/// + `ExecutionCircuitBreaker` persisted to Turso CAS/WAL across OS restarts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GovernanceDurableCheckpoint {
    pub schema_version: u32,
    pub last_admitted: bool,
    pub min_revocation_epoch: GovernanceProofEpoch,
    pub policy_revision: u64,
    pub breaker_tripped: bool,
    pub breaker_trip_epoch: BreakerTripEpoch,
    pub breaker_budget_used: u32,
    pub breaker_last_trip_reason: Option<BreakerTripReason>,
    pub assessment_digest: Option<GovernanceProofDigest>,
    pub taint_proof_digest: Option<GovernanceProofDigest>,
    pub fixpoint_proof_digest: Option<GovernanceProofDigest>,
    pub temporal_proof_digest: Option<GovernanceProofDigest>,
    pub invalidation_digest: Option<GovernanceProofDigest>,
    pub rejection_reasons: Vec<String>,
    pub fenced_actors: Vec<GovernedSubjectName>,
    pub blocked_tools: Vec<GovernedSubjectName>,
    pub retracted_conclusions: Vec<DerivationId>,
    pub cedar_policies: Vec<SynthesizedCedarPolicy>,
    pub resource_scopes: BTreeMap<GovernedSubjectName, String>,
}

impl GovernanceDurableCheckpoint {
    /// Serializes into canonical `MGV1` v2 length-prefixed binary bytes followed by a
    /// 32-byte FIPS 180-4 SHA-256 integrity digest over all preceding bytes.
    pub fn to_canonical_bytes(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(512);
        buf.extend_from_slice(GOVERNANCE_DURABLE_CHECKPOINT_MAGIC);
        put_u32(&mut buf, self.schema_version);
        buf.push(u8::from(self.last_admitted));
        put_u64(&mut buf, self.min_revocation_epoch.get());
        put_u64(&mut buf, self.policy_revision);
        buf.push(u8::from(self.breaker_tripped));
        put_u64(&mut buf, self.breaker_trip_epoch.get());
        put_u32(&mut buf, self.breaker_budget_used);
        put_opt_str(
            &mut buf,
            self.breaker_last_trip_reason
                .as_ref()
                .map(BreakerTripReason::as_str),
        );
        put_opt_str(
            &mut buf,
            self.assessment_digest
                .as_ref()
                .map(GovernanceProofDigest::as_str),
        );
        put_opt_str(
            &mut buf,
            self.taint_proof_digest
                .as_ref()
                .map(GovernanceProofDigest::as_str),
        );
        put_opt_str(
            &mut buf,
            self.fixpoint_proof_digest
                .as_ref()
                .map(GovernanceProofDigest::as_str),
        );
        put_opt_str(
            &mut buf,
            self.temporal_proof_digest
                .as_ref()
                .map(GovernanceProofDigest::as_str),
        );
        put_opt_str(
            &mut buf,
            self.invalidation_digest
                .as_ref()
                .map(GovernanceProofDigest::as_str),
        );
        put_str_vec(&mut buf, &self.rejection_reasons);
        put_str_iter(
            &mut buf,
            self.fenced_actors.len(),
            self.fenced_actors.iter().map(GovernedSubjectName::as_str),
        );
        put_str_iter(
            &mut buf,
            self.blocked_tools.len(),
            self.blocked_tools.iter().map(GovernedSubjectName::as_str),
        );
        put_str_iter(
            &mut buf,
            self.retracted_conclusions.len(),
            self.retracted_conclusions.iter().map(DerivationId::as_str),
        );
        put_u32(&mut buf, self.cedar_policies.len() as u32);
        for p in &self.cedar_policies {
            put_str(&mut buf, p.policy_id.as_str());
            put_str(&mut buf, &p.source);
        }
        if self.schema_version >= 2 {
            put_u32(&mut buf, self.resource_scopes.len() as u32);
            for (resource, scope) in &self.resource_scopes {
                put_str(&mut buf, resource.as_str());
                put_str(&mut buf, scope);
            }
        }
        let mac = sha256_bytes(&buf);
        buf.extend_from_slice(&mac);
        buf
    }

    /// Validates magic, schema version (`1` or `2`), exact SHA-256 integrity tag, exact EOF,
    /// and every domain newtype invariant.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, GovernanceAdmissionError> {
        if bytes.len() < 4 + 4 + 32 {
            return Err(GovernanceAdmissionError::CorruptDurableCheckpoint(
                "checkpoint truncated below minimum envelope size".to_owned(),
            ));
        }
        let (body, tag) = bytes.split_at(bytes.len() - 32);
        let expected_tag = sha256_bytes(body);
        if !constant_time_eq_32(tag, &expected_tag) {
            return Err(GovernanceAdmissionError::CorruptDurableCheckpoint(
                "SHA-256 integrity verification mismatch".to_owned(),
            ));
        }

        let mut cur = ByteCursor::new(body);
        let magic = cur.read_exact(4)?;
        if magic != GOVERNANCE_DURABLE_CHECKPOINT_MAGIC {
            return Err(GovernanceAdmissionError::CorruptDurableCheckpoint(
                "invalid checkpoint magic header".to_owned(),
            ));
        }
        let schema_version = cur.read_u32()?;
        if schema_version != 1 && schema_version != GOVERNANCE_DURABLE_CHECKPOINT_VERSION {
            return Err(GovernanceAdmissionError::CorruptDurableCheckpoint(format!(
                "unsupported durable checkpoint version {schema_version}"
            )));
        }
        let last_admitted = cur.read_bool()?;
        let min_revocation_epoch = GovernanceProofEpoch::new(cur.read_u64()?)
            .map_err(|e| GovernanceAdmissionError::CorruptDurableCheckpoint(e.to_string()))?;
        let policy_revision = cur.read_u64()?;
        let breaker_tripped = cur.read_bool()?;
        let breaker_trip_epoch = BreakerTripEpoch::new(cur.read_u64()?)
            .map_err(|e| GovernanceAdmissionError::CorruptDurableCheckpoint(e.to_string()))?;
        let breaker_budget_used = cur.read_u32()?;
        let breaker_last_trip_reason =
            match cur.read_opt_str()? {
                Some(s) => Some(BreakerTripReason::new(s).map_err(|e| {
                    GovernanceAdmissionError::CorruptDurableCheckpoint(e.to_string())
                })?),
                None => None,
            };
        let read_opt_digest = |c: &mut ByteCursor<'_>| -> Result<
            Option<GovernanceProofDigest>,
            GovernanceAdmissionError,
        > {
            match c.read_opt_str()? {
                Some(s) => Ok(Some(GovernanceProofDigest::new(s).map_err(|e| {
                    GovernanceAdmissionError::CorruptDurableCheckpoint(e.to_string())
                })?)),
                None => Ok(None),
            }
        };
        let assessment_digest = read_opt_digest(&mut cur)?;
        let taint_proof_digest = read_opt_digest(&mut cur)?;
        let fixpoint_proof_digest = read_opt_digest(&mut cur)?;
        let temporal_proof_digest = read_opt_digest(&mut cur)?;
        let invalidation_digest = read_opt_digest(&mut cur)?;
        let rejection_reasons = cur.read_str_vec(128)?;

        let raw_fenced = cur.read_str_vec(1024)?;
        let mut fenced_actors = Vec::with_capacity(raw_fenced.len());
        for s in raw_fenced {
            fenced_actors.push(
                GovernedSubjectName::new(s).map_err(|e| {
                    GovernanceAdmissionError::CorruptDurableCheckpoint(e.to_string())
                })?,
            );
        }
        let raw_blocked = cur.read_str_vec(1024)?;
        let mut blocked_tools = Vec::with_capacity(raw_blocked.len());
        for s in raw_blocked {
            blocked_tools.push(
                GovernedSubjectName::new(s).map_err(|e| {
                    GovernanceAdmissionError::CorruptDurableCheckpoint(e.to_string())
                })?,
            );
        }
        let raw_retracted = cur.read_str_vec(1024)?;
        let mut retracted_conclusions = Vec::with_capacity(raw_retracted.len());
        for s in raw_retracted {
            retracted_conclusions.push(
                DerivationId::new(s).map_err(|e| {
                    GovernanceAdmissionError::CorruptDurableCheckpoint(e.to_string())
                })?,
            );
        }
        let cedar_count = cur.read_u32()? as usize;
        if cedar_count > 1024 {
            return Err(GovernanceAdmissionError::CorruptDurableCheckpoint(format!(
                "excessive synthesized cedar policy count {cedar_count}"
            )));
        }
        let mut cedar_policies = Vec::with_capacity(cedar_count);
        for _ in 0..cedar_count {
            let pid = CedarPolicyId::new(cur.read_str()?)
                .map_err(|e| GovernanceAdmissionError::CorruptDurableCheckpoint(e.to_string()))?;
            let src = cur.read_str()?;
            cedar_policies.push(SynthesizedCedarPolicy {
                policy_id: pid,
                source: src,
            });
        }
        let mut resource_scopes = BTreeMap::new();
        if schema_version >= 2 {
            let scope_count = cur.read_u32()? as usize;
            if scope_count > 4096 {
                return Err(GovernanceAdmissionError::CorruptDurableCheckpoint(format!(
                    "excessive resource scope count {scope_count}"
                )));
            }
            for _ in 0..scope_count {
                let res = GovernedSubjectName::new(cur.read_str()?).map_err(|e| {
                    GovernanceAdmissionError::CorruptDurableCheckpoint(e.to_string())
                })?;
                let scope = cur.read_str()?;
                if scope.trim().is_empty() || scope.len() > 128 {
                    return Err(GovernanceAdmissionError::CorruptDurableCheckpoint(
                        "invalid persisted resource scope value".to_owned(),
                    ));
                }
                resource_scopes.insert(res, scope);
            }
        }
        if !cur.is_eof() {
            return Err(GovernanceAdmissionError::CorruptDurableCheckpoint(
                "unexpected trailing bytes in durable checkpoint".to_owned(),
            ));
        }
        Ok(Self {
            schema_version,
            last_admitted,
            min_revocation_epoch,
            policy_revision,
            breaker_tripped,
            breaker_trip_epoch,
            breaker_budget_used,
            breaker_last_trip_reason,
            assessment_digest,
            taint_proof_digest,
            fixpoint_proof_digest,
            temporal_proof_digest,
            invalidation_digest,
            rejection_reasons,
            fenced_actors,
            blocked_tools,
            retracted_conclusions,
            cedar_policies,
            resource_scopes,
        })
    }
}

