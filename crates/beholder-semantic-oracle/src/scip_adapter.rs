// ---
// relationships:
//   implements: semantic-oracle-model
//   references: semantic-oracle-signatures
// ---
//! SCIP adapter: maps a SCIP protobuf index into format-neutral semantic-oracle
//! observations.
//!
//! Declares only the capabilities SCIP actually carries (documents,
//! definitions, references, and implementation/override relations). Visibility,
//! public API membership, extensions, and all five signature capabilities are
//! deliberately omitted because SCIP's `signature_documentation` is display
//! text, so expected units in those categories report as `unsupported` rather
//! than `missing`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{bail, Context, Result};
use protobuf::Message;
use scip::types::{
    occurrence::{Typed_enclosing_range, Typed_range},
    symbol_information::Kind as ScipKind,
    Document, Index, Occurrence, PositionEncoding, SymbolRole,
};
use serde_json::Value;

use crate::eval::{
    AdapterCapabilities, EntityKeyObs, Observation, ObservationForm, ObservationSet, Site,
};
use crate::locator::{Position, SourceText};
use crate::project::{sha256_hex, ProjectFiles};

/// Capabilities honestly declared by the SCIP adapter.
///
/// Signature capabilities are empty because `signature_documentation` is
/// display text, so every signature comparison unit is `unsupported`.
pub fn scip_capabilities() -> AdapterCapabilities {
    let mut forms = BTreeSet::new();
    forms.insert(ObservationForm::Document);
    forms.insert(ObservationForm::Definition);
    forms.insert(ObservationForm::Reference);
    forms.insert(ObservationForm::Relation);

    let mut relation_kinds = BTreeSet::new();
    relation_kinds.insert("implements".to_owned());
    relation_kinds.insert("overrides".to_owned());

    AdapterCapabilities {
        forms,
        reference_roles: BTreeSet::new(),
        relation_kinds,
        visibility_boundaries: BTreeSet::new(),
        extensions: BTreeSet::new(),
        signature: BTreeSet::new(),
    }
}

/// Reads a `.scip` binary index from disk and converts it into normalized
/// observations bound to `context`.
pub fn read_scip_file(
    path: &Path,
    dataset: &Value,
    context: &str,
    files: Option<&dyn ProjectFiles>,
) -> Result<ObservationSet> {
    let bytes =
        std::fs::read(path).with_context(|| format!("read SCIP index at {}", path.display()))?;
    let index = Index::parse_from_bytes(&bytes)
        .with_context(|| format!("parse SCIP protobuf at {}", path.display()))?;
    adapt_index(&index, dataset, context, files)
}

/// Converts an in-memory SCIP [`Index`] into normalized observations bound to
/// `context`.
pub fn adapt_index(
    index: &Index,
    dataset: &Value,
    context: &str,
    files: Option<&dyn ProjectFiles>,
) -> Result<ObservationSet> {
    let language = dataset
        .pointer("/project/language")
        .and_then(Value::as_str)
        .unwrap_or("unknown");

    let project_packages = collect_project_packages(dataset, language);
    let unit_names = collect_unit_names(dataset);

    let adapter_name = index
        .metadata
        .as_ref()
        .and_then(|m| m.tool_info.as_ref())
        .filter(|t| !t.name.is_empty())
        .map(|t| {
            if t.version.is_empty() {
                format!("scip:{}", t.name)
            } else {
                format!("scip:{}@{}", t.name, t.version)
            }
        })
        .unwrap_or_else(|| "scip".to_owned());

    let mut symbol_kinds: BTreeMap<String, Option<String>> = BTreeMap::new();
    for info in &index.external_symbols {
        symbol_kinds.insert(
            info.symbol.clone(),
            map_scip_kind(info.kind.enum_value_or_default()),
        );
    }
    for doc in &index.documents {
        for info in &doc.symbols {
            symbol_kinds.insert(
                info.symbol.clone(),
                map_scip_kind(info.kind.enum_value_or_default()),
            );
        }
    }

    let mut observations = Vec::new();

    for doc in &index.documents {
        let rel_path = normalize_rel_path(&doc.relative_path);
        let encoding = doc.position_encoding.enum_value_or_default();

        let embedded_sha = (!doc.text.is_empty()).then(|| sha256_hex(doc.text.as_bytes()));
        observations.push(Observation::Document {
            path: rel_path.clone(),
            sha256: embedded_sha,
        });

        let source_text = load_document_text(doc, &rel_path, files);

        // Pass 1: collect definition spans in this document so reference
        // occurrences can derive their enclosing `from` entity when available.
        let mut enclosing_defs: Vec<(Site, EntityKeyObs)> = Vec::new();
        for occ in &doc.occurrences {
            if occ.symbol.is_empty() || occ.symbol.starts_with("local ") {
                continue;
            }
            if occ.symbol_roles & (SymbolRole::Definition as i32) != 0 {
                let kind = symbol_kinds.get(&occ.symbol).cloned().flatten();
                let entity = map_scip_symbol_with_units(
                    &occ.symbol,
                    language,
                    &project_packages,
                    &unit_names,
                    kind,
                );
                let has_explicit_enclosing =
                    occ.typed_enclosing_range.is_some() || !occ.enclosing_range.is_empty();
                if let Some(span_range) = extract_enclosing_range(occ) {
                    match convert_range(&rel_path, &span_range, encoding, source_text.as_ref()) {
                        Some(site) => enclosing_defs.push((site, entity)),
                        None if has_explicit_enclosing => {
                            return Err(range_conversion_error(
                                &rel_path,
                                &occ.symbol,
                                &span_range,
                                encoding,
                                source_text.is_some(),
                            ));
                        }
                        None => {}
                    }
                }
            }
        }

        // Pass 2: emit definition and reference observations.
        for occ in &doc.occurrences {
            if occ.symbol.is_empty() {
                continue;
            }
            let Some(occ_range) = extract_occurrence_range(occ) else {
                bail!(
                    "SCIP document `{rel_path}` contains occurrence for symbol `{}` with missing range",
                    occ.symbol
                );
            };
            let Some(site) = convert_range(&rel_path, &occ_range, encoding, source_text.as_ref())
            else {
                return Err(range_conversion_error(
                    &rel_path,
                    &occ.symbol,
                    &occ_range,
                    encoding,
                    source_text.is_some(),
                ));
            };
            let is_local = occ.symbol.starts_with("local ");
            let is_def = occ.symbol_roles & (SymbolRole::Definition as i32) != 0;
            let kind = symbol_kinds.get(&occ.symbol).cloned().flatten();
            let is_param_symbol = !is_local && is_parameter_or_type_param_symbol(&occ.symbol);
            let entity = if is_local {
                EntityKeyObs::Project {
                    unit: BTreeMap::new(),
                    path: occ.symbol.clone(),
                    kind: None,
                }
            } else {
                map_scip_symbol_with_units(
                    &occ.symbol,
                    language,
                    &project_packages,
                    &unit_names,
                    kind,
                )
            };

            if is_def {
                // Per the Rust profile, a crate root entity (`path: <crate>`,
                // emitted by rust-analyzer as `crate/` spanning the root file)
                // has no definition site (`definitions: []`), so omit `at`.
                let at = if is_rust_crate_root_symbol(&occ.symbol, language) {
                    None
                } else {
                    Some(site)
                };
                observations.push(Observation::Definition {
                    at,
                    entity,
                    out_of_profile: is_local,
                });
            } else {
                let role = map_occurrence_role(occ.symbol_roles);
                let from = find_enclosing(&enclosing_defs, &site);
                observations.push(Observation::Reference {
                    at: site,
                    target: entity,
                    role,
                    from,
                    out_of_profile: is_local || is_param_symbol,
                });
            }
        }

        // Pass 3: emit relationships from SymbolInformation.
        for info in &doc.symbols {
            if info.symbol.is_empty() || info.symbol.starts_with("local ") {
                continue;
            }
            let from_kind = symbol_kinds.get(&info.symbol).cloned().flatten();
            let from = map_scip_symbol_with_units(
                &info.symbol,
                language,
                &project_packages,
                &unit_names,
                from_kind.clone(),
            );
            for rel in &info.relationships {
                if rel.symbol.is_empty() || rel.symbol.starts_with("local ") {
                    continue;
                }
                if rel.is_implementation {
                    let to_kind = symbol_kinds.get(&rel.symbol).cloned().flatten();
                    let to = map_scip_symbol_with_units(
                        &rel.symbol,
                        language,
                        &project_packages,
                        &unit_names,
                        to_kind.clone(),
                    );
                    let relation_kind = classify_implementation_relation(
                        &info.symbol,
                        from_kind.as_deref(),
                        &rel.symbol,
                        to_kind.as_deref(),
                    );
                    observations.push(Observation::Relation {
                        kind: relation_kind.to_owned(),
                        from: from.clone(),
                        to,
                        name: None,
                    });
                }
            }
        }
    }

    Ok(ObservationSet {
        adapter: adapter_name,
        context: context.to_owned(),
        capabilities: scip_capabilities(),
        observations,
    })
}

fn extract_occurrence_range(occ: &Occurrence) -> Option<Vec<i32>> {
    if let Some(typed) = &occ.typed_range {
        match typed {
            Typed_range::SingleLineRange(r) => {
                return Some(vec![r.line, r.start_character, r.end_character]);
            }
            Typed_range::MultiLineRange(r) => {
                return Some(vec![
                    r.start_line,
                    r.start_character,
                    r.end_line,
                    r.end_character,
                ]);
            }
            _ => {}
        }
    }
    (!occ.range.is_empty()).then(|| occ.range.clone())
}

fn extract_enclosing_range(occ: &Occurrence) -> Option<Vec<i32>> {
    if let Some(typed) = &occ.typed_enclosing_range {
        match typed {
            Typed_enclosing_range::SingleLineEnclosingRange(r) => {
                return Some(vec![r.line, r.start_character, r.end_character]);
            }
            Typed_enclosing_range::MultiLineEnclosingRange(r) => {
                return Some(vec![
                    r.start_line,
                    r.start_character,
                    r.end_line,
                    r.end_character,
                ]);
            }
            _ => {}
        }
    }
    if !occ.enclosing_range.is_empty() {
        return Some(occ.enclosing_range.clone());
    }
    extract_occurrence_range(occ)
}

fn classify_implementation_relation(
    from_symbol: &str,
    from_kind: Option<&str>,
    to_symbol: &str,
    to_kind: Option<&str>,
) -> &'static str {
    let is_member_kind =
        |k: Option<&str>| matches!(k, Some("callable" | "property" | "field" | "type-alias"));
    let is_member_desc = |sym: &str| {
        parse_scip_symbol(sym)
            .and_then(|p| p.descriptors.last().map(|d| d.kind))
            .is_some_and(|k| matches!(k, ScipDescriptorKind::Method | ScipDescriptorKind::Term))
    };
    if is_member_kind(from_kind)
        || is_member_kind(to_kind)
        || (from_kind.is_none()
            && to_kind.is_none()
            && (is_member_desc(from_symbol) || is_member_desc(to_symbol)))
    {
        "overrides"
    } else {
        "implements"
    }
}

/// Converts a SCIP range (`[line, start, end]` or `[start_line, start, end_line, end]`,
/// 0-based lines) into a model [`Site`] (1-based lines, 1-based Unicode scalar columns)
/// according to `encoding`.
pub fn convert_range(
    path: &str,
    range: &[i32],
    encoding: PositionEncoding,
    source: Option<&SourceText>,
) -> Option<Site> {
    let (start_line_0, start_col_0, end_line_0, end_col_0) = match range {
        [line, start, end] => (*line, *start, *line, *end),
        [s_line, s_col, e_line, e_col] => (*s_line, *s_col, *e_line, *e_col),
        _ => return None,
    };
    let start_line = usize::try_from(start_line_0).ok()?.checked_add(1)?;
    let end_line = usize::try_from(end_line_0).ok()?.checked_add(1)?;
    let start_raw = usize::try_from(start_col_0).ok()?;
    let end_raw = usize::try_from(end_col_0).ok()?;

    let (start_col, end_col, text) = if let Some(src) = source {
        let s_line_text = src.line(start_line)?;
        let e_line_text = src.line(end_line)?;
        let sc = decode_column(&s_line_text, start_raw, encoding)?;
        let ec = decode_column(&e_line_text, end_raw, encoding)?;
        let start = Position::new(start_line, sc);
        let end = Position::new(end_line, ec);
        let slice = src.slice(start, end).ok()?;
        (sc, ec, Some(slice))
    } else {
        match encoding {
            PositionEncoding::UTF32CodeUnitOffsetFromLineStart => {
                (start_raw + 1, end_raw + 1, None)
            }
            PositionEncoding::UTF8CodeUnitOffsetFromLineStart
            | PositionEncoding::UTF16CodeUnitOffsetFromLineStart
            | PositionEncoding::UnspecifiedPositionEncoding => return None,
        }
    };

    Some(Site {
        path: path.to_owned(),
        start_line,
        start_col,
        end_line,
        end_col,
        text,
    })
}

fn range_conversion_error(
    rel_path: &str,
    symbol: &str,
    range: &[i32],
    encoding: PositionEncoding,
    has_source: bool,
) -> anyhow::Error {
    if !has_source && encoding != PositionEncoding::UTF32CodeUnitOffsetFromLineStart {
        anyhow::anyhow!(
            "SCIP document `{rel_path}` uses position encoding {encoding:?}, which requires source text to convert range {range:?} for `{symbol}` into Unicode scalar columns"
        )
    } else {
        anyhow::anyhow!(
            "SCIP document `{rel_path}` has invalid or out-of-bounds range {range:?} for `{symbol}` under encoding {encoding:?}"
        )
    }
}

/// Converts a 0-based column in `encoding` on `line` into a 1-based Unicode
/// scalar column.
pub fn decode_column(line: &str, raw_offset: usize, encoding: PositionEncoding) -> Option<usize> {
    match encoding {
        PositionEncoding::UTF32CodeUnitOffsetFromLineStart => {
            let count = line.chars().count();
            (raw_offset <= count).then_some(raw_offset + 1)
        }
        PositionEncoding::UTF16CodeUnitOffsetFromLineStart => {
            let mut utf16 = 0usize;
            for (scalar_idx, ch) in line.chars().enumerate() {
                if utf16 == raw_offset {
                    return Some(scalar_idx + 1);
                }
                utf16 += ch.len_utf16();
                if utf16 > raw_offset {
                    return None;
                }
            }
            (utf16 == raw_offset).then(|| line.chars().count() + 1)
        }
        PositionEncoding::UTF8CodeUnitOffsetFromLineStart
        | PositionEncoding::UnspecifiedPositionEncoding => {
            let mut utf8 = 0usize;
            for (scalar_idx, ch) in line.chars().enumerate() {
                if utf8 == raw_offset {
                    return Some(scalar_idx + 1);
                }
                utf8 += ch.len_utf8();
                if utf8 > raw_offset {
                    return None;
                }
            }
            (utf8 == raw_offset).then(|| line.chars().count() + 1)
        }
    }
}

/// Parses a global SCIP symbol string into a normalized [`EntityKeyObs`].
pub fn map_scip_symbol(
    symbol: &str,
    language: &str,
    project_packages: &BTreeSet<String>,
    kind: Option<String>,
) -> EntityKeyObs {
    map_scip_symbol_with_units(symbol, language, project_packages, &BTreeSet::new(), kind)
}

fn map_scip_symbol_with_units(
    symbol: &str,
    language: &str,
    project_packages: &BTreeSet<String>,
    unit_names: &BTreeSet<String>,
    kind: Option<String>,
) -> EntityKeyObs {
    let Some(parsed) = parse_scip_symbol(symbol) else {
        return EntityKeyObs::Project {
            unit: BTreeMap::new(),
            path: symbol.to_owned(),
            kind,
        };
    };

    let inferred_kind = kind.or_else(|| infer_kind_from_descriptors(&parsed.descriptors));
    let (canonical_path, unit_hint) = format_descriptors_and_unit(
        &parsed.package_name,
        &parsed.descriptors,
        language,
        unit_names,
    );
    let package_unspecified = parsed.package_name.is_empty() || parsed.package_name == ".";
    let is_project = project_packages.contains(&parsed.package_name)
        || (language == "rust"
            && project_packages.contains(&parsed.package_name.replace('-', "_")))
        || (package_unspecified && unit_hint.as_deref().is_some_and(|u| unit_names.contains(u)));

    if is_project {
        let mut unit = BTreeMap::new();
        match language {
            "rust" => {
                if !parsed.package_name.is_empty() && parsed.package_name != "." {
                    unit.insert("package".to_owned(), parsed.package_name.clone());
                    if !parsed.package_version.is_empty() && parsed.package_version != "." {
                        unit.insert("package-version".to_owned(), parsed.package_version.clone());
                    }
                }
            }
            _ => {
                if let Some(u) = unit_hint {
                    unit.insert("name".to_owned(), u);
                } else if !parsed.package_name.is_empty() && parsed.package_name != "." {
                    unit.insert("name".to_owned(), parsed.package_name.clone());
                }
            }
        }
        EntityKeyObs::Project {
            unit,
            path: canonical_path,
            kind: inferred_kind,
        }
    } else {
        let version = (!parsed.package_version.is_empty() && parsed.package_version != ".")
            .then_some(parsed.package_version);
        EntityKeyObs::External {
            distribution: parsed.package_name,
            version,
            path: canonical_path,
            kind: inferred_kind,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScipDescriptorKind {
    Namespace,
    Type,
    Term,
    Method,
    TypeParameter,
    Parameter,
    Meta,
    Macro,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ScipDescriptor {
    name: String,
    kind: ScipDescriptorKind,
}

struct ParsedScipSymbol {
    package_name: String,
    package_version: String,
    descriptors: Vec<ScipDescriptor>,
}

fn is_parameter_or_type_param_symbol(symbol: &str) -> bool {
    parse_scip_symbol(symbol)
        .and_then(|p| p.descriptors.last().map(|d| d.kind))
        .is_some_and(|k| {
            matches!(
                k,
                ScipDescriptorKind::Parameter | ScipDescriptorKind::TypeParameter
            )
        })
}

fn infer_kind_from_descriptors(descriptors: &[ScipDescriptor]) -> Option<String> {
    match descriptors.last()?.kind {
        ScipDescriptorKind::Parameter => Some("parameter".to_owned()),
        ScipDescriptorKind::TypeParameter => Some("type-parameter".to_owned()),
        ScipDescriptorKind::Macro => Some("macro".to_owned()),
        _ => None,
    }
}

fn parse_scip_symbol(symbol: &str) -> Option<ParsedScipSymbol> {
    let mut parts = symbol.splitn(5, ' ');
    let _scheme = parts.next()?;
    let _manager = parts.next()?;
    let package_name = unescape_scip_part(parts.next()?);
    let package_version = unescape_scip_part(parts.next()?);
    let desc_str = parts.next()?;
    let descriptors = split_scip_descriptors(desc_str);
    Some(ParsedScipSymbol {
        package_name,
        package_version,
        descriptors,
    })
}

fn unescape_scip_part(s: &str) -> String {
    s.replace("  ", " ")
}

fn read_backtick_ident(chars: &[char], i: &mut usize, out: &mut String) {
    *i += 1; // opening backtick
    while *i < chars.len() {
        if chars[*i] == '`' {
            if chars.get(*i + 1) == Some(&'`') {
                out.push('`');
                *i += 2;
            } else {
                *i += 1;
                break;
            }
        } else {
            out.push(chars[*i]);
            *i += 1;
        }
    }
}

fn split_scip_descriptors(desc: &str) -> Vec<ScipDescriptor> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = desc.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '`' {
            read_backtick_ident(&chars, &mut i, &mut cur);
            continue;
        }
        match ch {
            '/' | '#' | '.' | ':' | '!' => {
                if !cur.is_empty() {
                    let kind = match ch {
                        '/' => ScipDescriptorKind::Namespace,
                        '#' => ScipDescriptorKind::Type,
                        '.' => ScipDescriptorKind::Term,
                        ':' => ScipDescriptorKind::Meta,
                        '!' => ScipDescriptorKind::Macro,
                        _ => unreachable!(),
                    };
                    out.push(ScipDescriptor {
                        name: std::mem::take(&mut cur),
                        kind,
                    });
                }
                i += 1;
            }
            '(' => {
                if !cur.is_empty() {
                    // Method descriptor: `<name>(<disambiguator>).`
                    out.push(ScipDescriptor {
                        name: std::mem::take(&mut cur),
                        kind: ScipDescriptorKind::Method,
                    });
                    i += 1;
                    while i < chars.len() && chars[i] != ')' {
                        i += 1;
                    }
                    if i < chars.len() {
                        i += 1; // ')'
                    }
                    if chars.get(i) == Some(&'.') {
                        i += 1;
                    }
                } else {
                    // Parameter descriptor: `(<param>)`
                    i += 1;
                    let mut param = String::new();
                    while i < chars.len() && chars[i] != ')' {
                        if chars[i] == '`' {
                            read_backtick_ident(&chars, &mut i, &mut param);
                        } else {
                            param.push(chars[i]);
                            i += 1;
                        }
                    }
                    if i < chars.len() {
                        i += 1; // ')'
                    }
                    if !param.is_empty() {
                        out.push(ScipDescriptor {
                            name: param,
                            kind: ScipDescriptorKind::Parameter,
                        });
                    }
                }
            }
            '[' => {
                if !cur.is_empty() {
                    out.push(ScipDescriptor {
                        name: std::mem::take(&mut cur),
                        kind: ScipDescriptorKind::Term,
                    });
                }
                i += 1;
                let mut tparam = String::new();
                while i < chars.len() && chars[i] != ']' {
                    if chars[i] == '`' {
                        read_backtick_ident(&chars, &mut i, &mut tparam);
                    } else {
                        tparam.push(chars[i]);
                        i += 1;
                    }
                }
                if i < chars.len() {
                    i += 1; // ']'
                }
                if !tparam.is_empty() {
                    out.push(ScipDescriptor {
                        name: tparam,
                        kind: ScipDescriptorKind::TypeParameter,
                    });
                }
            }
            _ => {
                cur.push(ch);
                i += 1;
            }
        }
    }
    if !cur.is_empty() {
        out.push(ScipDescriptor {
            name: cur,
            kind: ScipDescriptorKind::Term,
        });
    }
    out
}

fn format_descriptor_segment(desc: &ScipDescriptor, language: &str) -> String {
    match (language, desc.kind) {
        ("csharp", ScipDescriptorKind::Parameter | ScipDescriptorKind::TypeParameter) => {
            desc.name.clone()
        }
        ("go", ScipDescriptorKind::TypeParameter) => format!("[{}]", desc.name),
        (_, ScipDescriptorKind::Parameter) => format!("({})", desc.name),
        (_, ScipDescriptorKind::TypeParameter) => format!("<{}>", desc.name),
        _ => desc.name.clone(),
    }
}

fn is_rust_crate_root_symbol(symbol: &str, language: &str) -> bool {
    if language != "rust" {
        return false;
    }
    let Some(parsed) = parse_scip_symbol(symbol) else {
        return false;
    };
    parsed.descriptors.is_empty()
        || matches!(
            parsed.descriptors.as_slice(),
            [ScipDescriptor {
                name,
                kind: ScipDescriptorKind::Namespace,
            }] if name == "crate"
        )
}

fn format_descriptors_and_unit(
    package_name: &str,
    descriptors: &[ScipDescriptor],
    language: &str,
    unit_names: &BTreeSet<String>,
) -> (String, Option<String>) {
    match language {
        "rust" => {
            let crate_name = package_name.replace('-', "_");
            // rust-analyzer emits the crate root as a `crate/` namespace descriptor
            // (`rust-analyzer cargo <pkg> <ver> crate/`). Strip a leading `crate/`
            // namespace marker so the crate root maps to `<crate_name>` (matching
            // the Rust profile) and items under `crate/` map to `<crate_name>::<item>`.
            let trimmed = match descriptors.first() {
                Some(ScipDescriptor {
                    name,
                    kind: ScipDescriptorKind::Namespace,
                }) if name == "crate" => &descriptors[1..],
                _ => descriptors,
            };
            let segments: Vec<String> = trimmed
                .iter()
                .map(|d| format_descriptor_segment(d, language))
                .collect();
            let path = if segments.is_empty() {
                crate_name
            } else if segments.first().map(String::as_str) == Some(crate_name.as_str()) {
                segments.join("::")
            } else if !crate_name.is_empty() && crate_name != "." {
                format!("{crate_name}::{}", segments.join("::"))
            } else {
                segments.join("::")
            };
            (path, None)
        }
        "typescript" => {
            // In SCIP TypeScript, the leading Namespace descriptor(s) name the module path
            // (e.g. `src/shapes.ts` or `src` + `shapes.ts`).
            let mut ns_parts = Vec::new();
            let mut rest_start = 0;
            while rest_start < descriptors.len()
                && descriptors[rest_start].kind == ScipDescriptorKind::Namespace
            {
                let seg = &descriptors[rest_start].name;
                ns_parts.push(seg.as_str());
                rest_start += 1;
                if seg.ends_with(".ts")
                    || seg.ends_with(".tsx")
                    || seg.ends_with(".js")
                    || seg.ends_with(".mjs")
                    || seg.ends_with(".cjs")
                    || seg.ends_with(".mts")
                    || seg.ends_with(".cts")
                {
                    break;
                }
            }
            if !ns_parts.is_empty() {
                let module_path = ns_parts.join("/");
                let rest = &descriptors[rest_start..];
                let path = if rest.is_empty() {
                    format!("\"{module_path}\"")
                } else {
                    let tail: Vec<String> = rest
                        .iter()
                        .map(|d| format_descriptor_segment(d, language))
                        .collect();
                    format!("\"{module_path}\"#{}", tail.join("."))
                };
                (path, Some(module_path))
            } else {
                let tail: Vec<String> = descriptors
                    .iter()
                    .map(|d| format_descriptor_segment(d, language))
                    .collect();
                (tail.join("."), None)
            }
        }
        "python" => {
            let segments: Vec<String> = descriptors
                .iter()
                .map(|d| format_descriptor_segment(d, language))
                .collect();
            let full = segments.join(".");
            // Longest dot-joined prefix matching a declared Python unit (e.g. `atlas.shapes`).
            let mut best_unit = None;
            for len in (1..=segments.len()).rev() {
                let candidate = segments[..len].join(".");
                if unit_names.contains(&candidate) {
                    best_unit = Some(candidate);
                    break;
                }
            }
            if best_unit.is_none() {
                let ns: Vec<&str> = descriptors
                    .iter()
                    .take_while(|d| d.kind == ScipDescriptorKind::Namespace)
                    .map(|d| d.name.as_str())
                    .collect();
                if !ns.is_empty() {
                    best_unit = Some(ns.join("."));
                }
            }
            (full, best_unit)
        }
        "go" => {
            let ns: Vec<&str> = descriptors
                .iter()
                .take_while(|d| d.kind == ScipDescriptorKind::Namespace)
                .map(|d| d.name.as_str())
                .collect();
            let rest = &descriptors[ns.len()..];
            let pkg_path = if !ns.is_empty() {
                let joined = ns.join("/");
                if !package_name.is_empty()
                    && package_name != "."
                    && !joined.starts_with(package_name)
                {
                    format!("{package_name}/{joined}")
                } else {
                    joined
                }
            } else {
                package_name.to_owned()
            };
            let path = if rest.is_empty() {
                pkg_path.clone()
            } else {
                let tail: Vec<String> = rest
                    .iter()
                    .map(|d| format_descriptor_segment(d, language))
                    .collect();
                format!("{pkg_path}.{}", tail.join("."))
            };
            let unit_hint = (!pkg_path.is_empty() && pkg_path != ".").then_some(pkg_path);
            (path, unit_hint)
        }
        "dart" => {
            let ns: Vec<&str> = descriptors
                .iter()
                .take_while(|d| d.kind == ScipDescriptorKind::Namespace)
                .map(|d| d.name.as_str())
                .collect();
            let rest = &descriptors[ns.len()..];
            let lib_path = ns.join("/");
            let unit_hint = (!lib_path.is_empty()).then_some(lib_path.clone());
            let path = if !lib_path.is_empty() && !rest.is_empty() {
                let tail: Vec<String> = rest
                    .iter()
                    .map(|d| format_descriptor_segment(d, language))
                    .collect();
                format!("{lib_path}::{}", tail.join("."))
            } else if !lib_path.is_empty() {
                lib_path
            } else {
                descriptors
                    .iter()
                    .map(|d| format_descriptor_segment(d, language))
                    .collect::<Vec<_>>()
                    .join(".")
            };
            (path, unit_hint)
        }
        _ => {
            // C# and default dot-separated namespaces/types/members
            let segments: Vec<String> = descriptors
                .iter()
                .map(|d| format_descriptor_segment(d, language))
                .collect();
            let unit_hint =
                (!package_name.is_empty() && package_name != ".").then(|| package_name.to_owned());
            (segments.join("."), unit_hint)
        }
    }
}

fn collect_project_packages(dataset: &Value, language: &str) -> BTreeSet<String> {
    let mut packages = BTreeSet::new();
    if let Some(dists) = dataset.get("distributions").and_then(Value::as_array) {
        for d in dists {
            if let Some(name) = d.get("name").and_then(Value::as_str) {
                packages.insert(name.to_owned());
            }
        }
    }
    if let Some(units) = dataset.get("units").and_then(Value::as_array) {
        for u in units {
            if let Some(pkg) = u.get("package").and_then(Value::as_str) {
                packages.insert(pkg.to_owned());
            }
            if matches!(language, "csharp" | "go") {
                if let Some(name) = u.get("name").and_then(Value::as_str) {
                    packages.insert(name.to_owned());
                }
            }
        }
    }
    // Fall back to `/project/name` only when no distributions or unit package
    // names are declared in the dataset.
    if packages.is_empty() {
        if let Some(name) = dataset.pointer("/project/name").and_then(Value::as_str) {
            packages.insert(name.to_owned());
        }
    }
    packages
}

fn collect_unit_names(dataset: &Value) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    if let Some(units) = dataset.get("units").and_then(Value::as_array) {
        for u in units {
            if let Some(name) = u.get("name").and_then(Value::as_str) {
                names.insert(name.to_owned());
            }
        }
    }
    names
}

fn load_document_text(
    doc: &Document,
    rel_path: &str,
    files: Option<&dyn ProjectFiles>,
) -> Option<SourceText> {
    if !doc.text.is_empty() {
        return Some(SourceText::new(&doc.text));
    }
    let bytes = files?.read(rel_path).ok()??;
    SourceText::decode(&bytes).ok()
}

fn normalize_rel_path(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_owned()
}

fn map_occurrence_role(roles: i32) -> Option<String> {
    let read = roles & (SymbolRole::ReadAccess as i32) != 0;
    let write = roles & (SymbolRole::WriteAccess as i32) != 0;
    if roles & (SymbolRole::Import as i32) != 0 {
        Some("import".to_owned())
    } else if read && write {
        Some("read-write".to_owned())
    } else if write {
        Some("write".to_owned())
    } else if read {
        Some("read".to_owned())
    } else {
        None
    }
}

fn map_scip_kind(kind: ScipKind) -> Option<String> {
    match kind {
        ScipKind::UnspecifiedKind => None,
        ScipKind::Class
        | ScipKind::Struct
        | ScipKind::Interface
        | ScipKind::Trait
        | ScipKind::Enum
        | ScipKind::Union
        | ScipKind::Type
        | ScipKind::TypeClass
        | ScipKind::Protocol
        | ScipKind::Mixin => Some("type".to_owned()),
        ScipKind::Function
        | ScipKind::Method
        | ScipKind::Constructor
        | ScipKind::StaticMethod
        | ScipKind::AbstractMethod
        | ScipKind::TraitMethod
        | ScipKind::ProtocolMethod
        | ScipKind::Getter
        | ScipKind::Setter => Some("callable".to_owned()),
        ScipKind::Field | ScipKind::StaticField => Some("field".to_owned()),
        ScipKind::Property | ScipKind::StaticProperty | ScipKind::Event => {
            Some("property".to_owned())
        }
        ScipKind::Constant => Some("constant".to_owned()),
        ScipKind::Variable | ScipKind::StaticVariable => Some("variable".to_owned()),
        ScipKind::EnumMember => Some("enum-member".to_owned()),
        ScipKind::Module | ScipKind::Package | ScipKind::PackageObject | ScipKind::Library => {
            Some("module".to_owned())
        }
        ScipKind::Namespace => Some("namespace".to_owned()),
        ScipKind::TypeAlias | ScipKind::AssociatedType => Some("type-alias".to_owned()),
        ScipKind::Parameter | ScipKind::SelfParameter | ScipKind::ThisParameter => {
            Some("parameter".to_owned())
        }
        ScipKind::TypeParameter => Some("type-parameter".to_owned()),
        ScipKind::Macro => Some("macro".to_owned()),
        _ => None,
    }
}

fn find_enclosing(defs: &[(Site, EntityKeyObs)], site: &Site) -> Option<EntityKeyObs> {
    let pos = (site.start_line, site.start_col);
    let end = (site.end_line, site.end_col);
    defs.iter()
        .filter(|(def_site, _)| {
            let ds = (def_site.start_line, def_site.start_col);
            let de = (def_site.end_line, def_site.end_col);
            ds <= pos && end <= de && !(ds == pos && de == end)
        })
        .min_by_key(|(def_site, _)| {
            (
                def_site.end_line.saturating_sub(def_site.start_line),
                def_site.end_col.saturating_sub(def_site.start_col),
            )
        })
        .map(|(_, entity)| entity.clone())
}
