// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Exhaustive `marlin_agent_ui::UiElement` tree projection to `marlin.ui.v1.UiElement`.

use marlin_agent_ui::{
    UiBackground as IrBackground, UiBarSegment as IrBarSegment, UiBarSide as IrBarSide,
    UiElement as IrElement, UiListSource as IrListSource, UiSize as IrSize,
    UiSlotSource as IrSlotSource, UiStatusTone as IrStatusTone,
    UiTemplateValue as IrTemplateValue, UiTone as IrTone,
};

use crate::wire::marlin::ui::v1::{
    UiBackground, UiBackgroundKind, UiBarNode, UiBarSegment, UiBarSide, UiBinarySize,
    UiBoundedSize, UiChoiceCase, UiChoiceNode, UiElement, UiElementSequence, UiInputAdornment,
    UiInputNode, UiListNode, UiListRowValue, UiListSourceKind, UiPanelNode, UiPromptNode,
    UiRegionNode, UiScrollTarget, UiSize, UiSizeChoice, UiSizeChoiceCase, UiSizedBinding,
    UiSizedNode, UiSlotNode, UiSlotSource, UiSpan, UiTemplateNode, UiTemplateSpan, UiTextNode,
    UiTone, ui_element, ui_size, ui_template_span,
};

pub(super) fn map_tone(tone: IrTone) -> i32 {
    match tone {
        IrTone::Normal => UiTone::Normal as i32,
        IrTone::Canvas => UiTone::Canvas as i32,
        IrTone::Accent => UiTone::Accent as i32,
        IrTone::Info => UiTone::Info as i32,
        IrTone::Success => UiTone::Success as i32,
        IrTone::Warning => UiTone::Warning as i32,
        IrTone::Muted => UiTone::Muted as i32,
    }
}

pub(super) fn map_status_tone(tone: IrStatusTone) -> i32 {
    match tone {
        IrStatusTone::Accent => UiTone::Accent as i32,
        IrStatusTone::Info => UiTone::Info as i32,
        IrStatusTone::Success => UiTone::Success as i32,
        IrStatusTone::Warning => UiTone::Warning as i32,
        IrStatusTone::Muted => UiTone::Muted as i32,
    }
}

fn map_background(background: IrBackground) -> UiBackground {
    match background {
        IrBackground::None => UiBackground {
            kind: UiBackgroundKind::None as i32,
            tone: UiTone::Unspecified as i32,
        },
        IrBackground::Canvas => UiBackground {
            kind: UiBackgroundKind::Canvas as i32,
            tone: UiTone::Unspecified as i32,
        },
        IrBackground::Bar => UiBackground {
            kind: UiBackgroundKind::Bar as i32,
            tone: UiTone::Unspecified as i32,
        },
        IrBackground::Tone(tone) => UiBackground {
            kind: UiBackgroundKind::Tone as i32,
            tone: map_tone(tone),
        },
    }
}

fn map_size(size: &IrSize) -> UiSize {
    let expr = match size {
        IrSize::Cells(cells) => ui_size::Expr::Cells(u32::from(*cells)),
        IrSize::Flex(weight) => ui_size::Expr::Flex(u32::from(*weight)),
        IrSize::Binding(id) => ui_size::Expr::BindingId(id.as_str().to_owned()),
        IrSize::Bounded { value, limit } => ui_size::Expr::Bounded(UiBoundedSize {
            value_id: value.as_str().to_owned(),
            limit_id: limit.as_str().to_owned(),
        }),
        IrSize::Min(left, right) => ui_size::Expr::MinSize(Box::new(UiBinarySize {
            left: Some(Box::new(map_size(left))),
            right: Some(Box::new(map_size(right))),
        })),
        IrSize::Max(left, right) => ui_size::Expr::MaxSize(Box::new(UiBinarySize {
            left: Some(Box::new(map_size(left))),
            right: Some(Box::new(map_size(right))),
        })),
        IrSize::Add(left, right) => ui_size::Expr::AddSize(Box::new(UiBinarySize {
            left: Some(Box::new(map_size(left))),
            right: Some(Box::new(map_size(right))),
        })),
        IrSize::Subtract(left, right) => ui_size::Expr::SubtractSize(Box::new(UiBinarySize {
            left: Some(Box::new(map_size(left))),
            right: Some(Box::new(map_size(right))),
        })),
        IrSize::Choice { cases, fallback } => ui_size::Expr::Choice(Box::new(UiSizeChoice {
            cases: cases
                .iter()
                .map(|(fact, item)| UiSizeChoiceCase {
                    fact_id: fact.as_str().to_owned(),
                    size: Some(map_size(item)),
                })
                .collect(),
            fallback: Some(Box::new(map_size(fallback))),
        })),
    };
    UiSize { expr: Some(expr) }
}

fn map_slot_node(source: &IrSlotSource) -> UiSlotNode {
    match source {
        IrSlotSource::SelectedBuffer => UiSlotNode {
            source: UiSlotSource::SelectedBuffer as i32,
            slot_id: None,
        },
        IrSlotSource::FocusedExtension => UiSlotNode {
            source: UiSlotSource::FocusedExtension as i32,
            slot_id: None,
        },
        IrSlotSource::RuntimePolicy => UiSlotNode {
            source: UiSlotSource::RuntimePolicy as i32,
            slot_id: None,
        },
        IrSlotSource::TransientHint => UiSlotNode {
            source: UiSlotSource::TransientHint as i32,
            slot_id: None,
        },
        IrSlotSource::Named(id) => UiSlotNode {
            source: UiSlotSource::NamedPluginSlot as i32,
            slot_id: Some(id.as_str().to_owned()),
        },
    }
}

fn map_template_value(value: &IrTemplateValue) -> ui_template_span::Value {
    match value {
        IrTemplateValue::Literal(text) => ui_template_span::Value::Literal(text.clone()),
        IrTemplateValue::Binding(id) => ui_template_span::Value::BindingId(id.as_str().to_owned()),
        IrTemplateValue::Column { id, width } => ui_template_span::Value::Column(UiSizedBinding {
            id: id.as_str().to_owned(),
            width: Some(map_size(width)),
        }),
        IrTemplateValue::Tail { id, width } => ui_template_span::Value::Tail(UiSizedBinding {
            id: id.as_str().to_owned(),
            width: Some(map_size(width)),
        }),
    }
}

fn map_bar_segment(segment: &IrBarSegment) -> UiBarSegment {
    UiBarSegment {
        side: match segment.side {
            IrBarSide::Left => UiBarSide::Left as i32,
            IrBarSide::Right => UiBarSide::Right as i32,
        },
        priority: u32::from(segment.priority),
        min_width: u32::from(segment.min_width),
        condition_id: segment
            .condition
            .as_ref()
            .map(|id| id.as_str().to_owned()),
        child: Some(project_ui_element_to_proto(&segment.child)),
        command_name: segment.command.as_ref().map(|id| id.as_str().to_owned()),
    }
}

fn map_list_source(source: &IrListSource) -> (i32, Vec<UiListRowValue>) {
    match source {
        IrListSource::Conversation => (UiListSourceKind::Conversation as i32, Vec::new()),
        IrListSource::Messages => (UiListSourceKind::Messages as i32, Vec::new()),
        IrListSource::Workspace => (UiListSourceKind::Workspace as i32, Vec::new()),
        IrListSource::Review => (UiListSourceKind::Review as i32, Vec::new()),
        IrListSource::Candidates => (UiListSourceKind::Candidates as i32, Vec::new()),
        IrListSource::Extensions => (UiListSourceKind::Extensions as i32, Vec::new()),
        IrListSource::Rows(rows) => (
            UiListSourceKind::InlineRows as i32,
            rows.iter()
                .map(|row| UiListRowValue {
                    id: row.id.as_ref().map(|id| id.as_str().to_owned()),
                    fields: row
                        .fields
                        .iter()
                        .map(|(k, v)| (k.as_str().to_owned(), v.clone()))
                        .collect(),
                })
                .collect(),
        ),
    }
}

/// Project any canonical `marlin_agent_ui::UiElement` tree losslessly to `marlin.ui.v1.UiElement`.
pub fn project_ui_element_to_proto(element: &IrElement) -> UiElement {
    let node = match element {
        IrElement::Text(spans) => ui_element::Node::Text(UiTextNode {
            spans: spans
                .iter()
                .map(|span| UiSpan {
                    text: span.text.clone(),
                    tone: map_tone(span.tone),
                })
                .collect(),
        }),
        IrElement::Slot(source) => ui_element::Node::Slot(map_slot_node(source)),
        IrElement::Panel {
            border_tone,
            field_template,
            title,
            child,
        } => ui_element::Node::Panel(Box::new(UiPanelNode {
            border_tone: border_tone.map(map_tone),
            field_template: Some(Box::new(project_ui_element_to_proto(field_template))),
            title: title
                .as_ref()
                .map(|t| Box::new(project_ui_element_to_proto(t))),
            child: Some(Box::new(project_ui_element_to_proto(child))),
        })),
        IrElement::Template { background, spans } => ui_element::Node::Template(UiTemplateNode {
            background: Some(map_background(*background)),
            spans: spans
                .iter()
                .map(|span| UiTemplateSpan {
                    value: Some(map_template_value(&span.value)),
                    tone: map_tone(span.tone),
                    bold: span.bold,
                })
                .collect(),
        }),
        IrElement::Prompt { field, template } => ui_element::Node::Prompt(Box::new(UiPromptNode {
            field_id: field.as_str().to_owned(),
            template: Some(Box::new(project_ui_element_to_proto(template))),
        })),
        IrElement::Bar {
            background,
            right_divisor,
            segments,
        } => ui_element::Node::Bar(UiBarNode {
            background: Some(map_background(*background)),
            right_divisor: u32::from(*right_divisor),
            segments: segments.iter().map(map_bar_segment).collect(),
        }),
        IrElement::List {
            id,
            source,
            offset,
            child,
        } => {
            let (source_kind, inline_rows) = map_list_source(source);
            ui_element::Node::List(Box::new(UiListNode {
                id: id.as_str().to_owned(),
                source_kind,
                inline_rows,
                offset: Some(map_size(offset)),
                child: Some(Box::new(project_ui_element_to_proto(child))),
            }))
        }
        IrElement::Input {
            bordered,
            background,
            prefix,
            title,
            active,
            trailing,
        } => ui_element::Node::Input(Box::new(UiInputNode {
            bordered: *bordered,
            background: Some(map_background(*background)),
            prefix: prefix
                .as_ref()
                .map(|p| Box::new(project_ui_element_to_proto(p))),
            title_id: title.as_ref().map(|t| t.as_str().to_owned()),
            active_id: active.as_str().to_owned(),
            trailing: trailing.as_ref().map(|adorn| {
                Box::new(UiInputAdornment {
                    cells: u32::from(adorn.cells),
                    view: Some(Box::new(project_ui_element_to_proto(&adorn.view))),
                })
            }),
        })),
        IrElement::Rows(children) => ui_element::Node::Rows(UiElementSequence {
            children: children.iter().map(project_ui_element_to_proto).collect(),
        }),
        IrElement::Columns(children) => ui_element::Node::Columns(UiElementSequence {
            children: children.iter().map(project_ui_element_to_proto).collect(),
        }),
        IrElement::Choice { cases, fallback } => {
            ui_element::Node::Choice(Box::new(UiChoiceNode {
                cases: cases
                    .iter()
                    .map(|(fact, view)| UiChoiceCase {
                        fact_id: fact.as_str().to_owned(),
                        view: Some(project_ui_element_to_proto(view)),
                    })
                    .collect(),
                fallback: Some(Box::new(project_ui_element_to_proto(fallback))),
            }))
        }
        IrElement::Sized { size, child } => ui_element::Node::Sized(Box::new(UiSizedNode {
            size: Some(map_size(size)),
            child: Some(Box::new(project_ui_element_to_proto(child))),
        })),
        IrElement::Region {
            id,
            scroll_target,
            child,
        } => ui_element::Node::Region(Box::new(UiRegionNode {
            id: id.as_str().to_owned(),
            scroll_target: scroll_target.as_ref().map(|target| UiScrollTarget {
                id: target.as_str().to_owned(),
                step: u32::from(target.step()),
            }),
            child: Some(Box::new(project_ui_element_to_proto(child))),
        })),
    };
    UiElement { node: Some(node) }
}
