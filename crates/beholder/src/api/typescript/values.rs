//! The values of TypeScript enum members, and string literals.

use std::fmt;

use tree_sitter::Node;

use super::{EntityId, Meaning, ScopeId, Target, World};
use crate::api::source::children;
use crate::api::EntityKind;

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Constant {
    Number(f64),
    Text(String),
}

impl fmt::Display for Constant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // `1` and not `1.0`, as JavaScript writes it.
            Self::Number(value) => value.fmt(f),
            Self::Text(value) => f.write_str(&json(value)),
        }
    }
}

const MAX_DEPTH: usize = 32;

/// The longest string value to state. Doubling a string a few times makes a huge one.
const MAX_TEXT: usize = 1 << 16;

/// An enum member's value: its initializer's, or one more than the member before it.
pub(super) fn enum_member(world: &World<'_>, id: EntityId, depth: usize) -> Option<Constant> {
    // Two members can each use a third one twice, and so on.
    if let Some(known) = world.values.borrow().get(&id) {
        return Some(known.clone());
    }
    if depth > MAX_DEPTH {
        return None;
    }
    let value = own_value(world, id, depth)?;
    world.values.borrow_mut().insert(id, value.clone());
    Some(value)
}

fn own_value(world: &World<'_>, id: EntityId, depth: usize) -> Option<Constant> {
    let entity = &world.entities[id];
    let &(block, node) = entity.nodes.first()?;
    if let Some(value) = node.child_by_field_name("value") {
        return evaluate(world, entity.scope, id, value, depth);
    }
    // Members of one declaration are in order, and each declaration starts at 0.
    let siblings: Vec<EntityId> = world.entities[entity.owner?]
        .children
        .iter()
        .copied()
        .filter(|&s| world.entities[s].nodes.first().map(|(b, _)| *b) == Some(block))
        .collect();
    let at = siblings.iter().position(|&s| s == id)?;
    let states_value = |s: &EntityId| {
        world.entities[*s]
            .nodes
            .first()
            .is_some_and(|(_, node)| node.child_by_field_name("value").is_some())
    };
    let Some(last) = siblings[..at].iter().rposition(states_value) else {
        return Some(Constant::Number(at as f64));
    };
    match enum_member(world, siblings[last], depth + 1)? {
        Constant::Number(value) => Some(Constant::Number(value + (at - last) as f64)),
        Constant::Text(_) => None,
    }
}

fn evaluate(
    world: &World<'_>,
    scope: ScopeId,
    member: EntityId,
    node: Node<'_>,
    depth: usize,
) -> Option<Constant> {
    let source = world.scopes[scope].source;
    let text = source.text_of(node);
    let value = |node| evaluate(world, scope, member, node, depth);
    match node.kind() {
        "number" => number(text).map(Constant::Number),
        "string" => string(text).map(Constant::Text),
        "template_string" if !text.contains("${") => string(text).map(Constant::Text),
        "parenthesized_expression" => value(*children(node).first()?),
        "unary_expression" => {
            let Constant::Number(operand) = value(node.child_by_field_name("argument")?)? else {
                return None;
            };
            Some(Constant::Number(
                match source.text_of(node.child_by_field_name("operator")?) {
                    "-" => -operand,
                    "+" => operand,
                    "~" => f64::from(!(int32(operand)?)),
                    _ => return None,
                },
            ))
        }
        "binary_expression" => {
            let left = value(node.child_by_field_name("left")?)?;
            let right = value(node.child_by_field_name("right")?)?;
            let operator = source.text_of(node.child_by_field_name("operator")?);
            let (left, right) = match (left, right) {
                (Constant::Number(left), Constant::Number(right)) => (left, right),
                (left, right) if operator == "+" => {
                    let plain = |c: Constant| match c {
                        Constant::Text(text) => text,
                        number => number.to_string(),
                    };
                    let (left, right) = (plain(left), plain(right));
                    return (left.len() + right.len() < MAX_TEXT)
                        .then(|| Constant::Text(left + &right));
                }
                _ => return None,
            };
            // JavaScript reads the count of a shift modulo 32, as these do.
            let count = |count: f64| int32(count).map(i32::cast_unsigned);
            Some(Constant::Number(match operator {
                "+" => left + right,
                "-" => left - right,
                "*" => left * right,
                "/" => left / right,
                "%" => left % right,
                "|" => f64::from(int32(left)? | int32(right)?),
                "&" => f64::from(int32(left)? & int32(right)?),
                "^" => f64::from(int32(left)? ^ int32(right)?),
                "<<" => f64::from(int32(left)?.wrapping_shl(count(right)?)),
                ">>" => f64::from(int32(left)?.wrapping_shr(count(right)?)),
                _ => return None,
            }))
        }
        "identifier" | "member_expression" => {
            // A sibling is in scope by its own name.
            let sibling = world.entities[world.entities[member].owner?]
                .children
                .iter()
                .copied()
                .find(|&s| world.entities[s].name == text);
            let target = sibling.or_else(|| {
                let path: Vec<String> = text.split('.').map(super::trimmed).collect();
                world
                    .path(scope, &path, Some(Meaning::Value), 0)
                    .into_iter()
                    .find_map(|target| match target {
                        Target::Entity(id) if world.entities[id].kind == EntityKind::EnumMember => {
                            Some(id)
                        }
                        _ => None,
                    })
            })?;
            enum_member(world, target, depth + 1)
        }
        _ => None,
    }
}

/// A number as JavaScript's bitwise operators read it, when it is a 32-bit integer.
fn int32(value: f64) -> Option<i32> {
    (value.fract() == 0.0 && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&value))
        .then_some(value as i32)
}

fn number(text: &str) -> Option<f64> {
    let text = text.replace('_', "").to_lowercase();
    let radix = match text.get(..2) {
        Some("0x") => 16,
        Some("0o") => 8,
        Some("0b") => 2,
        _ => return text.parse().ok(),
    };
    u32::from_str_radix(&text[2..], radix).ok().map(f64::from)
}

pub(super) fn json(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// The value of a string literal. `None` for anything else.
pub(super) fn string(literal: &str) -> Option<String> {
    let quote = literal
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\'' | '`'))?;
    let inner = literal.get(1..)?.strip_suffix(quote)?;
    let mut out = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'v' => out.push('\u{b}'),
            '0' => out.push('\0'),
            '\n' => {}
            'x' => {
                let hex: String = chars.by_ref().take(2).collect();
                out.push(char::from(u8::from_str_radix(&hex, 16).ok()?));
            }
            'u' => {
                let hex: String = if chars.next_if_eq(&'{').is_some() {
                    chars.by_ref().take_while(|c| *c != '}').collect()
                } else {
                    chars.by_ref().take(4).collect()
                };
                out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
            }
            quoted => out.push(quoted),
        }
    }
    Some(out)
}
