// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Rooted C-ABI decoder for `scheme/ui-mygo` profile overlays.

use gerbil_scheme::{IdentifierBuffer, RootedSchemeObject, SchemeScalar};

use crate::{
    model::{
        UiComponentId, UiMyGoLayoutKind, UiMyGoPluginRuntime, UiMyGoProfileOverlay,
        UiMyGoSlotCardinality, UiMyGoSlotDeclaration, UiMyGoTargetKind, UiProjectionError,
    },
    projection::{identifier, vector},
};

const MAX_OVERLAY_ENTRIES: usize = 64;

fn decode_slot(
    object: RootedSchemeObject<'_>,
    names: &mut IdentifierBuffer,
) -> Result<UiMyGoSlotDeclaration, UiProjectionError> {
    let fields = vector(object, 4, 4)?;
    let slot_id = identifier(fields.element(0)?, names)?;
    let card_raw = identifier(fields.element(1)?, names)?;
    let cardinality = UiMyGoSlotCardinality::from_scheme_symbol(card_raw.as_str())?;
    let fallback_renderer = identifier(fields.element(2)?, names)?;
    if fallback_renderer.as_str().starts_with("native.") {
        return Err(UiProjectionError::Invalid(
            "MyGo slot cannot reference legacy native.* renderer",
        ));
    }
    let allow_untrusted_plugin = match fields.element(3)?.as_ref().scalar()? {
        SchemeScalar::Boolean(value) => value,
        _ => return Err(UiProjectionError::Invalid("invalid MyGo slot trust flag")),
    };
    if UiMyGoProfileOverlay::is_restricted_slot(&slot_id) && allow_untrusted_plugin {
        return Err(UiProjectionError::Invalid(
            "restricted MyGo slot cannot allow untrusted plugins",
        ));
    }
    if slot_id.as_str() == "approval.gate" && fallback_renderer.as_str() != "host.gate" {
        return Err(UiProjectionError::Invalid(
            "approval.gate slot must bind host.gate fallback renderer",
        ));
    }
    Ok(UiMyGoSlotDeclaration {
        slot_id,
        cardinality,
        fallback_renderer,
        allow_untrusted_plugin,
    })
}

fn decode_runtimes(
    object: RootedSchemeObject<'_>,
    target_kind: UiMyGoTargetKind,
    names: &mut IdentifierBuffer,
) -> Result<Vec<UiMyGoPluginRuntime>, UiProjectionError> {
    let runtimes_vec = vector(object, 0, MAX_OVERLAY_ENTRIES)?;
    let mut allowed_runtimes = Vec::with_capacity(runtimes_vec.len());
    for idx in 0..runtimes_vec.len() {
        let raw = identifier(runtimes_vec.element(idx)?, names)?;
        let runtime = UiMyGoPluginRuntime::from_scheme_symbol(raw.as_str())?;
        if matches!(
            target_kind,
            UiMyGoTargetKind::MobileIos | UiMyGoTargetKind::MobileAndroid
        ) && runtime != UiMyGoPluginRuntime::Declarative
        {
            return Err(UiProjectionError::Invalid(
                "mobile MyGo overlay permits declarative plugin runtimes only",
            ));
        }
        allowed_runtimes.push(runtime);
    }
    Ok(allowed_runtimes)
}

fn decode_protocols(
    object: RootedSchemeObject<'_>,
    names: &mut IdentifierBuffer,
) -> Result<Vec<UiComponentId>, UiProjectionError> {
    let protocols_vec = vector(object, 0, MAX_OVERLAY_ENTRIES)?;
    let mut device_protocols = Vec::with_capacity(protocols_vec.len());
    for idx in 0..protocols_vec.len() {
        let proto = identifier(protocols_vec.element(idx)?, names)?;
        device_protocols.push(UiComponentId::new(proto.as_str())?);
    }
    Ok(device_protocols)
}

fn decode_slots(
    object: RootedSchemeObject<'_>,
    names: &mut IdentifierBuffer,
) -> Result<Vec<UiMyGoSlotDeclaration>, UiProjectionError> {
    let slots_vec = vector(object, 1, MAX_OVERLAY_ENTRIES)?;
    let mut slots = Vec::with_capacity(slots_vec.len());
    let mut has_approval_gate = false;
    for idx in 0..slots_vec.len() {
        let slot = decode_slot(slots_vec.element(idx)?, names)?;
        if slot.slot_id.as_str() == "approval.gate" {
            has_approval_gate = true;
        }
        slots.push(slot);
    }
    if !has_approval_gate {
        return Err(UiProjectionError::Invalid(
            "MyGo profile overlay missing mandatory approval.gate slot",
        ));
    }
    Ok(slots)
}

/// Decode a rooted Scheme vector produced by `marlin-mygo-project-overlay`.
pub fn decode_mygo_profile_overlay(
    object: RootedSchemeObject<'_>,
) -> Result<UiMyGoProfileOverlay, UiProjectionError> {
    let mut names = IdentifierBuffer::default();
    let fields = vector(object, 6, 6)?;
    let tag = identifier(fields.element(0)?, &mut names)?;
    if tag.as_str() != "mygo-profile-overlay" {
        return Err(UiProjectionError::Invalid("unexpected MyGo overlay tag"));
    }
    let target_kind = UiMyGoTargetKind::from_scheme_symbol(
        identifier(fields.element(1)?, &mut names)?.as_str(),
    )?;
    let layout_kind = UiMyGoLayoutKind::from_scheme_symbol(
        identifier(fields.element(2)?, &mut names)?.as_str(),
    )?;
    let allowed_runtimes = decode_runtimes(fields.element(3)?, target_kind, &mut names)?;
    let device_protocols = decode_protocols(fields.element(4)?, &mut names)?;
    let slots = decode_slots(fields.element(5)?, &mut names)?;
    Ok(UiMyGoProfileOverlay {
        target_kind,
        layout_kind,
        allowed_runtimes,
        device_protocols,
        slots,
    })
}
