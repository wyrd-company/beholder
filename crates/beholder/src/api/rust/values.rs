//! Constant values, for the constant expressions that need no compiler.

use std::fmt;

use tree_sitter::Node;

use super::model::{EntityId, ModuleId, World};
use super::resolve::{Namespace, Target};
use super::types::path_segments;
use crate::api::source::{children, Source};
use crate::api::EntityKind;

/// A constant's value.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Constant {
    Integer(i128),
    Float(f64),
    Boolean(bool),
    /// A string or a char, as a JSON string.
    Text(String),
}

impl fmt::Display for Constant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Integer(value) => value.fmt(f),
            Self::Float(value) => {
                // The shortest decimal that reads back as the same number.
                let text = format!("{value:?}");
                f.write_str(&text)
            }
            Self::Boolean(value) => value.fmt(f),
            Self::Text(value) => f.write_str(value),
        }
    }
}

const MAX_DEPTH: usize = 200;

/// The value of a constant item.
pub(super) fn constant(world: &World<'_>, id: EntityId) -> Option<String> {
    item(world, id, 0).map(|value| value.to_string())
}

fn item(world: &World<'_>, id: EntityId, depth: usize) -> Option<Constant> {
    let entity = &world.entities[id];
    if entity.kind != EntityKind::Constant || depth > MAX_DEPTH {
        return None;
    }
    // Two constants can each use a third one twice, and so on.
    if let Some(known) = world.constants.borrow().get(&id) {
        return Some(known.clone());
    }
    let source = entity.source?;
    let node = entity.node?;
    let ty = primitive(
        world,
        entity.module,
        source,
        node.child_by_field_name("type")?,
    );
    let value = Evaluator {
        world,
        module: entity.module,
        source,
        depth,
    }
    .value(node.child_by_field_name("value")?, ty.as_deref())?;
    // An overflow is a compile error in the source, or a rule not modelled here.
    let value = in_range(value, ty.as_deref()?, pointer_width(world, entity.module))?;
    world.constants.borrow_mut().insert(id, value.clone());
    Some(value)
}

/// The value of an expression.
pub(super) fn evaluate(
    world: &World<'_>,
    module: ModuleId,
    source: &Source<'_>,
    node: Node<'_>,
    ty: Option<&str>,
) -> Option<Constant> {
    Evaluator {
        world,
        module,
        source,
        depth: 0,
    }
    .value(node, ty)
}

/// The primitive type a constant has, with aliases followed: a primitive's name,
/// or `str` for a string slice. `None` for any other type, which has no value form.
pub(super) fn primitive(
    world: &World<'_>,
    module: ModuleId,
    source: &Source<'_>,
    node: Node<'_>,
) -> Option<String> {
    let node = match node.kind() {
        "reference_type" => {
            let inner = node.child_by_field_name("type")?;
            return (source.text_of(inner) == "str").then(|| "str".to_owned());
        }
        _ => node,
    };
    let path = path_segments(source, node)?;
    match world.resolve(module, &path, Namespace::Type)? {
        Target::Primitive(name) => Some(name),
        Target::Entity(id) if world.entities[id].language_kind == "type" => {
            let alias = &world.entities[id];
            let target = alias.node?.child_by_field_name("type")?;
            // `type A = A;` does not compile.
            (target.id() != node.id())
                .then(|| primitive(world, alias.module, alias.source?, target))
                .flatten()
        }
        _ => None,
    }
}

/// How many bits `usize` has. `None` when the context does not say.
fn pointer_width(world: &World<'_>, module: ModuleId) -> Option<u32> {
    let cfg = &world.crates[world.modules[module].crate_index].layout.cfg;
    [16, 32, 64]
        .into_iter()
        .find(|bits| cfg.contains(&format!("target_pointer_width=\"{bits}\"")))
}

fn in_range(value: Constant, ty: &str, pointer: Option<u32>) -> Option<Constant> {
    let Constant::Integer(number) = value else {
        return Some(value);
    };
    let (signed, bits) = match ty {
        "usize" => (false, pointer?),
        "isize" => (true, pointer?),
        ty => (
            ty.starts_with('i'),
            ty.trim_start_matches(['i', 'u']).parse::<u32>().ok()?,
        ),
    };
    let fits = if bits >= 128 {
        signed || number >= 0
    } else if signed {
        let limit = 1i128 << (bits - 1);
        (-limit..limit).contains(&number)
    } else {
        (0..1i128 << bits).contains(&number)
    };
    fits.then_some(value)
}

struct Evaluator<'w, 'a, 's> {
    world: &'w World<'a>,
    module: ModuleId,
    source: &'s Source<'s>,
    depth: usize,
}

impl Evaluator<'_, '_, '_> {
    fn pointer(&self) -> Option<u32> {
        pointer_width(self.world, self.module)
    }

    fn value(&self, node: Node<'_>, ty: Option<&str>) -> Option<Constant> {
        let text = self.source.text_of(node);
        match node.kind() {
            "integer_literal" => {
                let value = integer(text)?;
                // `const X: f64 = 1` does not compile, and `1f64` is a float.
                Some(if text.ends_with("f64") || text.ends_with("f32") {
                    Constant::Float(value as f64)
                } else {
                    Constant::Integer(value)
                })
            }
            "float_literal" => {
                let digits = text
                    .trim_end_matches("f64")
                    .trim_end_matches("f32")
                    .replace('_', "");
                if ty == Some("f32") || text.ends_with("f32") {
                    // The shortest text differs by width.
                    return digits
                        .parse::<f32>()
                        .ok()?
                        .to_string()
                        .parse()
                        .ok()
                        .map(Constant::Float);
                }
                digits.parse().ok().map(Constant::Float)
            }
            "boolean_literal" => Some(Constant::Boolean(text == "true")),
            "string_literal" | "raw_string_literal" => string(self.source, node),
            "char_literal" => {
                let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
                serde_json::to_string(&unescape(inner)?)
                    .ok()
                    .map(Constant::Text)
            }
            "parenthesized_expression" => self.value(*children(node).first()?, ty),
            "block" => match children(node).as_slice() {
                [only] => self.value(*only, ty),
                _ => None,
            },
            "negative_literal" | "unary_expression" => {
                let operand = self.value(*children(node).last()?, ty)?;
                match (text.chars().next()?, operand) {
                    ('-', Constant::Integer(value)) => {
                        Some(Constant::Integer(value.checked_neg()?))
                    }
                    ('-', Constant::Float(value)) => Some(Constant::Float(-value)),
                    ('!', Constant::Boolean(value)) => Some(Constant::Boolean(!value)),
                    ('!', Constant::Integer(value)) => {
                        let ty = ty?;
                        if ty.starts_with('i') {
                            Some(Constant::Integer(!value))
                        } else {
                            let bits = match ty {
                                "usize" => self.pointer()?,
                                ty => ty.strip_prefix('u')?.parse::<u32>().ok()?,
                            };
                            (bits < 127).then(|| Constant::Integer(((1i128 << bits) - 1) ^ value))
                        }
                    }
                    _ => None,
                }
            }
            "binary_expression" => self.binary(node, ty),
            "type_cast_expression" => {
                let target = primitive(
                    self.world,
                    self.module,
                    self.source,
                    node.child_by_field_name("type")?,
                )?;
                match self.value(node.child_by_field_name("value")?, None)? {
                    Constant::Integer(value) if target.starts_with('f') => {
                        Some(Constant::Float(value as f64))
                    }
                    // A cast that truncates is not modelled.
                    value @ Constant::Integer(_) => in_range(value, &target, self.pointer()),
                    _ => None,
                }
            }
            "identifier" | "scoped_identifier" => {
                let path = path_segments(self.source, node)?;
                if let Some(value) = limit(&path, self.pointer()) {
                    return Some(value);
                }
                match self.world.resolve(self.module, &path, Namespace::Value)? {
                    Target::Entity(id) => item(self.world, id, self.depth + 1),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn binary(&self, node: Node<'_>, ty: Option<&str>) -> Option<Constant> {
        let operator = self.source.text_of(node.child_by_field_name("operator")?);
        let compares = matches!(operator, "==" | "!=" | "<" | "<=" | ">" | ">=");
        let ty = if compares { None } else { ty };
        let left = self.value(node.child_by_field_name("left")?, ty)?;
        let right = self.value(node.child_by_field_name("right")?, ty)?;
        let ordered = |order: std::cmp::Ordering| {
            Some(Constant::Boolean(match operator {
                "==" => order.is_eq(),
                "!=" => order.is_ne(),
                "<" => order.is_lt(),
                "<=" => order.is_le(),
                ">" => order.is_gt(),
                ">=" => order.is_ge(),
                _ => return None,
            }))
        };
        match (left, right) {
            (Constant::Integer(a), Constant::Integer(b)) => {
                let result = match operator {
                    "+" => a.checked_add(b),
                    "-" => a.checked_sub(b),
                    "*" => a.checked_mul(b),
                    "/" => a.checked_div(b),
                    "%" => a.checked_rem(b),
                    "&" => Some(a & b),
                    "|" => Some(a | b),
                    "^" => Some(a ^ b),
                    // A shift that loses high bits is caught by the range check.
                    "<<" => a.checked_mul(1i128.checked_shl(u32::try_from(b).ok()?)?),
                    ">>" => a.checked_shr(u32::try_from(b).ok()?),
                    _ => return ordered(a.cmp(&b)),
                };
                let value = Constant::Integer(result?);
                match ty {
                    Some(ty) if ty != "str" => in_range(value, ty, self.pointer()),
                    _ => Some(value),
                }
            }
            (Constant::Float(a), Constant::Float(b)) if ty != Some("f32") => {
                Some(Constant::Float(match operator {
                    "+" => a + b,
                    "-" => a - b,
                    "*" => a * b,
                    "/" => a / b,
                    _ => return None,
                }))
            }
            (Constant::Boolean(a), Constant::Boolean(b)) => {
                Some(Constant::Boolean(match operator {
                    "&&" | "&" => a && b,
                    "||" | "|" => a || b,
                    "^" | "!=" => a != b,
                    "==" => a == b,
                    _ => return None,
                }))
            }
            _ => None,
        }
    }
}

/// `u32::MAX` and the other limits of a primitive.
fn limit(path: &[String], pointer: Option<u32>) -> Option<Constant> {
    let [.., ty, name] = path else { return None };
    let bits = match ty.as_str() {
        "usize" | "isize" => pointer?,
        ty => ty.strip_prefix(['i', 'u'])?.parse::<u32>().ok()?,
    };
    if bits > 64 {
        return None;
    }
    let signed = ty.starts_with('i');
    let value = match (name.as_str(), signed) {
        ("BITS", _) => i128::from(bits),
        ("MIN", true) => -(1i128 << (bits - 1)),
        ("MIN", false) => 0,
        ("MAX", true) => (1i128 << (bits - 1)) - 1,
        ("MAX", false) => (1i128 << bits) - 1,
        _ => return None,
    };
    Some(Constant::Integer(value))
}

fn integer(text: &str) -> Option<i128> {
    let text = text.replace('_', "");
    let (digits, radix) = match text.get(..2) {
        Some("0x") => (&text[2..], 16),
        Some("0o") => (&text[2..], 8),
        Some("0b") => (&text[2..], 2),
        _ => (text.as_str(), 10),
    };
    let suffixes = [
        "i128", "i16", "i32", "i64", "isize", "i8", "u128", "u16", "u32", "u64", "usize", "u8",
    ];
    let digits = suffixes
        .iter()
        .find_map(|suffix| digits.strip_suffix(suffix))
        .unwrap_or(digits);
    let digits = if radix == 10 {
        digits.trim_end_matches("f64").trim_end_matches("f32")
    } else {
        digits
    };
    i128::from_str_radix(digits, radix).ok()
}

fn string(source: &Source<'_>, node: Node<'_>) -> Option<Constant> {
    let text = source.text_of(node);
    let value = if node.kind() == "raw_string_literal" {
        let text = text.strip_prefix('r')?;
        let hashes = text.len() - text.trim_start_matches('#').len();
        text.get(hashes + 1..text.len().checked_sub(hashes + 1)?)?
            .to_owned()
    } else {
        // `b"..."` and `c"..."` are not strings.
        unescape(text.strip_prefix('"')?.strip_suffix('"')?)?
    };
    serde_json::to_string(&value).ok().map(Constant::Text)
}

fn unescape(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            '0' => out.push('\0'),
            'x' => {
                let hex: String = chars.by_ref().take(2).collect();
                out.push(char::from(u8::from_str_radix(&hex, 16).ok()?));
            }
            'u' => {
                let hex: String = chars
                    .by_ref()
                    .skip(1)
                    .take_while(|c| *c != '}')
                    .filter(|c| *c != '_')
                    .collect();
                out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
            }
            '\n' => while chars.next_if(|c| c.is_whitespace()).is_some() {},
            quoted => out.push(quoted),
        }
    }
    Some(out)
}
