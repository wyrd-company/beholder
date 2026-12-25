//! Go constants: `iota`, implicit repetition, and exact arithmetic.

use tree_sitter::Node;

use super::types::Scope;
use super::{EntityId, FileId, Found, World};
use crate::api::source::children;
use crate::api::text::Term;
use crate::api::EntityKind;

/// Where a constant is in its declaration.
pub(super) struct Place<'a> {
    /// The specification that states its expression, which can be an earlier one.
    pub specification: Node<'a>,
    /// Its index among the specification's names.
    pub index: usize,
    pub iota: usize,
}

/// The kind of an untyped constant, in the order an operation widens to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Int,
    Rune,
    Float,
    Text,
    Boolean,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Int => "untyped int",
            Self::Rune => "untyped rune",
            Self::Float => "untyped float",
            Self::Text => "untyped string",
            Self::Boolean => "untyped bool",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Exact {
    /// A reduced fraction with a positive denominator.
    Number(i128, i128),
    Text(String),
    Boolean(bool),
}

/// A constant's type and value.
#[derive(Debug, Clone)]
pub(super) struct Constant {
    kind: Kind,
    /// The type and its basic type, for a typed constant.
    ty: Option<(Term, &'static str)>,
    value: Exact,
}

impl Constant {
    pub fn type_term(&self) -> Term {
        match &self.ty {
            Some((term, _)) => term.clone(),
            None => Term::text(self.kind.as_str()),
        }
    }

    pub fn value(&self) -> Option<String> {
        Some(match &self.value {
            Exact::Number(top, 1) => top.to_string(),
            Exact::Number(top, bottom) => format!("{top}/{bottom}"),
            Exact::Text(text) => json(text),
            Exact::Boolean(value) => value.to_string(),
        })
    }
}

const MAX_DEPTH: usize = 200;

/// The longest string constant to state. Doubling a string a few times makes a huge one.
const MAX_TEXT: usize = 1 << 16;

/// A constant's type and value. `None` when either depends on what the analysis does
/// not hold or on arithmetic beyond this evaluator.
pub(super) fn constant(world: &World<'_>, id: EntityId, depth: usize) -> Option<Constant> {
    // Two constants can each use a third one twice, and so on.
    if let Some(known) = world.constants.borrow().get(&id) {
        return Some(known.clone());
    }
    let entity = &world.entities[id];
    let place = entity.constant.as_ref().filter(|_| depth < MAX_DEPTH)?;
    let values = place.specification.child_by_field_name("value")?;
    let evaluator = Evaluator {
        world,
        file: entity.file,
        iota: Some(place.iota),
        depth,
    };
    let value = evaluator.value(*children(values).get(place.index)?)?;
    let value = match place.specification.child_by_field_name("type") {
        Some(ty) => evaluator.convert(value, ty)?,
        None => value,
    };
    world.constants.borrow_mut().insert(id, value.clone());
    Some(value)
}

/// The value of an integer expression, such as an array length.
pub(super) fn integer(world: &World<'_>, file: FileId, node: Node<'_>) -> Option<i128> {
    let evaluator = Evaluator {
        world,
        file,
        iota: None,
        depth: 0,
    };
    match evaluator.value(node)?.value {
        Exact::Number(value, 1) => Some(value),
        _ => None,
    }
}

struct Evaluator<'w, 'a> {
    world: &'w World<'a>,
    file: FileId,
    iota: Option<usize>,
    depth: usize,
}

impl Evaluator<'_, '_> {
    fn text(&self, node: Node<'_>) -> &str {
        self.world.files[self.file].source.text_of(node)
    }

    fn value(&self, node: Node<'_>) -> Option<Constant> {
        let untyped = |kind, value| {
            Some(Constant {
                kind,
                ty: None,
                value,
            })
        };
        let text = self.text(node);
        match node.kind() {
            "int_literal" => untyped(Kind::Int, Exact::Number(int(text)?, 1)),
            "float_literal" => {
                let (top, bottom) = float(text)?;
                untyped(Kind::Float, Exact::Number(top, bottom))
            }
            "rune_literal" => {
                let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
                let inner = if inner == "\"" {
                    "\"".to_owned()
                } else {
                    unescape(inner)?
                };
                let mut chars = inner.chars();
                let value = chars.next()? as i128;
                chars
                    .next()
                    .is_none()
                    .then(|| untyped(Kind::Rune, Exact::Number(value, 1)))
                    .flatten()
            }
            "interpreted_string_literal" | "raw_string_literal" => {
                untyped(Kind::Text, Exact::Text(string(text)?))
            }
            "true" | "false" => untyped(Kind::Boolean, Exact::Boolean(text == "true")),
            "iota" => untyped(Kind::Int, Exact::Number(self.iota? as i128, 1)),
            "parenthesized_expression" => self.value(*children(node).first()?),
            "identifier" => match self.world.find_name(self.file, text) {
                Found::Entity(id) => self.item(id),
                _ => match text {
                    "iota" => untyped(Kind::Int, Exact::Number(self.iota? as i128, 1)),
                    "true" | "false" => untyped(Kind::Boolean, Exact::Boolean(text == "true")),
                    _ => None,
                },
            },
            "selector_expression" => {
                let package = self.text(node.child_by_field_name("operand")?);
                let name = self.text(node.child_by_field_name("field")?);
                match self.world.find_in(self.file, package, name) {
                    Found::Entity(id) => self.item(id),
                    _ => None,
                }
            }
            "unary_expression" => {
                let operand = self.value(node.child_by_field_name("operand")?)?;
                let operator = self.text(node.child_by_field_name("operator")?);
                let value = match (operator, &operand.value) {
                    ("+", _) => return Some(operand),
                    ("-", Exact::Number(a, b)) => Exact::Number(a.checked_neg()?, *b),
                    ("!", Exact::Boolean(value)) => Exact::Boolean(!value),
                    ("^", Exact::Number(a, 1)) => match &operand.ty {
                        None => Exact::Number(!a, 1),
                        Some((_, basic)) => {
                            let (signed, bits) = width(basic)?;
                            if signed {
                                Exact::Number(!a, 1)
                            } else {
                                Exact::Number(((1i128 << bits) - 1) ^ a, 1)
                            }
                        }
                    },
                    _ => return None,
                };
                self.checked(Constant { value, ..operand })
            }
            "binary_expression" => self.binary(node),
            // `T(x)` parses as a call.
            "call_expression" => {
                let arguments = children(node.child_by_field_name("arguments")?);
                let [argument] = arguments.as_slice() else {
                    return None;
                };
                let function = node.child_by_field_name("function")?;
                if self.text(function) == "len" {
                    return match self.value(*argument)?.value {
                        Exact::Text(text) => Some(Constant {
                            kind: Kind::Int,
                            ty: Some((Term::text("int"), "int")),
                            value: Exact::Number(text.len() as i128, 1),
                        }),
                        _ => None,
                    };
                }
                let value = self.value(*argument)?;
                self.convert_named(value, function)
            }
            "type_conversion_expression" => {
                let value = self.value(node.child_by_field_name("operand")?)?;
                self.convert(value, node.child_by_field_name("type")?)
            }
            _ => None,
        }
    }

    fn item(&self, id: EntityId) -> Option<Constant> {
        (self.world.entities[id].kind == EntityKind::Constant)
            .then(|| constant(self.world, id, self.depth + 1))
            .flatten()
    }

    fn convert(&self, value: Constant, ty: Node<'_>) -> Option<Constant> {
        let scope = Scope::new(self.world, self.file);
        let term = scope.ty(ty);
        let found = self.world.find(self.file, scope.source(), ty);
        self.converted(value, term, found)
    }

    /// A conversion whose type the grammar reads as an expression.
    fn convert_named(&self, value: Constant, function: Node<'_>) -> Option<Constant> {
        let found = match function.kind() {
            "identifier" => self.world.find_name(self.file, self.text(function)),
            "selector_expression" => self.world.find_in(
                self.file,
                self.text(function.child_by_field_name("operand")?),
                self.text(function.child_by_field_name("field")?),
            ),
            _ => return None,
        };
        let term = match &found {
            Found::Predeclared(name) => Term::text(*name),
            Found::Entity(id)
                if matches!(
                    self.world.entities[*id].kind,
                    EntityKind::Type | EntityKind::TypeAlias
                ) =>
            {
                Term::Name(crate::api::NameRef::Entity {
                    key: self.world.key(*id),
                    canonical: true,
                    value: None,
                })
            }
            _ => return None,
        };
        self.converted(value, term, found)
    }

    fn converted(&self, value: Constant, term: Term, found: Found) -> Option<Constant> {
        let basic = match found {
            Found::Predeclared(name) => name,
            Found::Entity(id) => match self.world.underlying(id, 0)? {
                Term::Text(name) => super::types::predeclared(&name)?,
                _ => return None,
            },
            _ => return None,
        };
        let kind = match basic {
            "string" => Kind::Text,
            "bool" => Kind::Boolean,
            "float32" | "float64" => Kind::Float,
            "complex64" | "complex128" => return None,
            _ => Kind::Int,
        };
        let value = match (value.value, basic) {
            // `string(65)` is `"A"`.
            (Exact::Number(code, 1), "string") => {
                Exact::Text(char::from_u32(u32::try_from(code).ok()?)?.to_string())
            }
            (Exact::Number(top, bottom), "float64") => rounded(top as f64 / bottom as f64)?,
            (Exact::Number(top, bottom), "float32") => {
                rounded(f64::from((top as f64 / bottom as f64) as f32))?
            }
            (value, _) => value,
        };
        self.checked(Constant {
            kind,
            ty: Some((term, basic)),
            value,
        })
    }

    /// A typed integer must be in its type's range.
    fn checked(&self, constant: Constant) -> Option<Constant> {
        let Some((_, basic)) = &constant.ty else {
            return Some(constant);
        };
        match (&constant.value, *basic) {
            (Exact::Text(_), "string") | (Exact::Boolean(_), "bool") => Some(constant),
            (Exact::Number(..), "float32" | "float64") => Some(constant),
            (Exact::Number(value, 1), basic) => {
                let (signed, bits) = width(basic)?;
                let range = if signed {
                    -(1i128 << (bits - 1))..1i128 << (bits - 1)
                } else {
                    0..1i128 << bits
                };
                range.contains(value).then_some(constant)
            }
            _ => None,
        }
    }

    fn binary(&self, node: Node<'_>) -> Option<Constant> {
        let left = self.value(node.child_by_field_name("left")?)?;
        let right = self.value(node.child_by_field_name("right")?)?;
        let operator = self.text(node.child_by_field_name("operator")?);
        let shift = matches!(operator, "<<" | ">>");
        let ty = if shift {
            left.ty.clone()
        } else {
            left.ty.clone().or(right.ty.clone())
        };
        let kind = if shift {
            left.kind
        } else {
            left.kind.max(right.kind)
        };
        let boolean = |value: bool| {
            Some(Constant {
                kind: Kind::Boolean,
                ty: None,
                value: Exact::Boolean(value),
            })
        };
        let value = match (left.value, right.value) {
            (Exact::Text(a), Exact::Text(b)) => match operator {
                "+" if a.len() + b.len() > MAX_TEXT => return None,
                "+" => Exact::Text(a + &b),
                "==" => return boolean(a == b),
                "!=" => return boolean(a != b),
                _ => return None,
            },
            (Exact::Boolean(a), Exact::Boolean(b)) => Exact::Boolean(match operator {
                "&&" => a && b,
                "||" => a || b,
                "==" => return boolean(a == b),
                "!=" => return boolean(a != b),
                _ => return None,
            }),
            (Exact::Number(a, b), Exact::Number(c, d)) => {
                let cross = || Some((a.checked_mul(d)?, c.checked_mul(b)?, b.checked_mul(d)?));
                let integers = b == 1 && d == 1;
                match operator {
                    "+" => {
                        let (x, y, z) = cross()?;
                        reduced(x.checked_add(y)?, z)?
                    }
                    "-" => {
                        let (x, y, z) = cross()?;
                        reduced(x.checked_sub(y)?, z)?
                    }
                    "*" => reduced(a.checked_mul(c)?, b.checked_mul(d)?)?,
                    "/" if kind <= Kind::Rune => Exact::Number(a.checked_div(c)?, 1),
                    "/" => reduced(a.checked_mul(d)?, b.checked_mul(c)?)?,
                    "%" if integers => Exact::Number(a.checked_rem(c)?, 1),
                    "&" if integers => Exact::Number(a & c, 1),
                    "|" if integers => Exact::Number(a | c, 1),
                    "^" if integers => Exact::Number(a ^ c, 1),
                    "&^" if integers => Exact::Number(a & !c, 1),
                    "<<" if integers => {
                        let by = 1i128.checked_shl(u32::try_from(c).ok()?)?;
                        Exact::Number(a.checked_mul(by).filter(|_| by > 0)?, 1)
                    }
                    ">>" if integers => {
                        Exact::Number(a >> u32::try_from(c).ok().filter(|c| *c < 127)?, 1)
                    }
                    _ => {
                        let (x, y, _) = cross()?;
                        return boolean(match operator {
                            "==" => x == y,
                            "!=" => x != y,
                            "<" => x < y,
                            "<=" => x <= y,
                            ">" => x > y,
                            ">=" => x >= y,
                            _ => return None,
                        });
                    }
                }
            }
            _ => return None,
        };
        let value = match (&ty, value) {
            (Some((_, "float64")), Exact::Number(a, b)) => rounded(a as f64 / b as f64)?,
            (Some((_, "float32")), Exact::Number(a, b)) => {
                rounded(f64::from((a as f64 / b as f64) as f32))?
            }
            (_, value) => value,
        };
        self.checked(Constant { kind, ty, value })
    }
}

fn width(basic: &str) -> Option<(bool, u32)> {
    let signed = basic.starts_with('i');
    let bits = match basic {
        "int" | "uint" | "uintptr" => 64,
        basic => basic
            .trim_start_matches("uint")
            .trim_start_matches("int")
            .parse()
            .ok()?,
    };
    Some((signed, bits))
}

fn reduced(top: i128, bottom: i128) -> Option<Exact> {
    if bottom == 0 {
        return None;
    }
    let (mut a, mut b) = (top.unsigned_abs(), bottom.unsigned_abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let divisor = i128::try_from(a.max(1)).ok()?;
    let sign = bottom.signum();
    Some(Exact::Number(
        sign.checked_mul(top / divisor)?,
        (bottom / divisor).checked_abs()?,
    ))
}

/// A float's exact value as a fraction.
fn rounded(value: f64) -> Option<Exact> {
    if !value.is_finite() {
        return None;
    }
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let fraction = (bits & ((1 << 52) - 1)) as i128;
    let (mantissa, exponent) = if exponent == 0 {
        (fraction, -1074)
    } else {
        (fraction | (1 << 52), exponent - 1075)
    };
    let mantissa = if value < 0.0 { -mantissa } else { mantissa };
    if exponent >= 0 {
        let by = 1i128.checked_shl(exponent as u32).filter(|b| *b > 0)?;
        return Some(Exact::Number(mantissa.checked_mul(by)?, 1));
    }
    // Drop common powers of two first, so that small denominators stay small.
    let shift = (-exponent as u32).min(mantissa.trailing_zeros());
    let by = 1i128
        .checked_shl(-exponent as u32 - shift)
        .filter(|b| *b > 0)?;
    if mantissa == 0 {
        return Some(Exact::Number(0, 1));
    }
    reduced(mantissa >> shift, by)
}

fn int(text: &str) -> Option<i128> {
    let text = text.replace('_', "").to_lowercase();
    let (digits, radix) = match text.get(..2) {
        Some("0x") => (&text[2..], 16),
        Some("0b") => (&text[2..], 2),
        Some("0o") => (&text[2..], 8),
        _ if text.len() > 1 && text.starts_with('0') => (&text[1..], 8),
        _ => (text.as_str(), 10),
    };
    i128::from_str_radix(digits, radix).ok()
}

/// A decimal float literal as an exact fraction.
fn float(text: &str) -> Option<(i128, i128)> {
    let text = text.replace('_', "").to_lowercase();
    if text.starts_with("0x") {
        return None;
    }
    let (digits, exponent) = match text.split_once('e') {
        Some((digits, exponent)) => (digits, exponent.parse::<i32>().ok()?),
        None => (text.as_str(), 0),
    };
    let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
    let part = part.trim_end_matches('0');
    let top: i128 = match format!("{whole}{part}").trim_start_matches('0') {
        "" => 0,
        digits => digits.parse().ok()?,
    };
    let exponent = exponent - i32::try_from(part.len()).ok()?;
    let power = 10i128.checked_pow(exponent.unsigned_abs())?;
    let value = if exponent >= 0 {
        reduced(top.checked_mul(power)?, 1)
    } else {
        reduced(top, power)
    };
    match value? {
        Exact::Number(top, bottom) => Some((top, bottom)),
        _ => None,
    }
}

pub(super) fn json(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// The value of a string literal, quotes and escapes removed.
pub(super) fn string(literal: &str) -> Option<String> {
    if let Some(raw) = literal.strip_prefix('`') {
        return Some(raw.strip_suffix('`')?.replace('\r', ""));
    }
    unescape(literal.strip_prefix('"')?.strip_suffix('"')?)
}

fn unescape(text: &str) -> Option<String> {
    let mut out: Vec<u8> = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.extend(c.to_string().bytes());
            continue;
        }
        let kind = chars.next()?;
        let mut number = |first: Option<char>, count: usize, radix: u32| {
            let digits: String = first
                .into_iter()
                .chain(chars.by_ref().take(count))
                .collect();
            u32::from_str_radix(&digits, radix).ok()
        };
        match kind {
            'a' => out.push(7),
            'b' => out.push(8),
            'f' => out.push(12),
            'n' => out.push(b'\n'),
            'r' => out.push(b'\r'),
            't' => out.push(b'\t'),
            'v' => out.push(11),
            'x' => out.push(u8::try_from(number(None, 2, 16)?).ok()?),
            'u' => {
                let c = char::from_u32(number(None, 4, 16)?)?;
                out.extend(c.to_string().bytes());
            }
            'U' => {
                let c = char::from_u32(number(None, 8, 16)?)?;
                out.extend(c.to_string().bytes());
            }
            '0'..='7' => out.push(u8::try_from(number(Some(kind), 2, 8)?).ok()?),
            quoted => out.extend(quoted.to_string().bytes()),
        }
    }
    String::from_utf8(out).ok()
}
