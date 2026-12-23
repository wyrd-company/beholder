// ---
// relationships:
//   implements: semantic-oracle-model
//   references: semantic-oracle-signatures
// ---
//! SCIP adapter: maps a SCIP protobuf index into format-neutral semantic-oracle
//! observations.
//!
//! Declares only the capabilities SCIP actually carries (documents,
//! definitions, references, and implementation relations). Visibility, public
//! API membership, extensions, and all five signature capabilities are
//! deliberately omitted because SCIP's `signature_documentation` is display text,
//! so expected units in those categories report as `unsupported` rather than
//! `missing`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result};
use protobuf::Message;
use scip::types::{
    symbol_information::Kind as ScipKind, Document, Index, PositionEncoding, SymbolRole,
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

    // Collect project package names declared by the dataset's distributions/units
    // so SCIP symbols naming them map to Project entity keys rather than External.
    let project_packages = collect_project_packages(dataset);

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

    // Build global map of symbol string -> SymbolInformation.kind.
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

        // Emit document observation (carrying SHA-256 when SCIP embeds document text
        // so stale indexes are caught explicitly).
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
                let entity = map_scip_symbol(&occ.symbol, language, &project_packages, kind);
                let span_range = if !occ.enclosing_range.is_empty() {
                    &occ.enclosing_range
                } else {
                    &occ.range
                };
                if let Some(site) =
                    convert_range(&rel_path, span_range, encoding, source_text.as_ref())
                {
                    enclosing_defs.push((site, entity));
                }
            }
        }

        // Pass 2: emit definition and reference observations.
        for occ in &doc.occurrences {
            if occ.symbol.is_empty() {
                continue;
            }
            let Some(site) = convert_range(&rel_path, &occ.range, encoding, source_text.as_ref())
            else {
                continue;
            };
            let is_local = occ.symbol.starts_with("local ");
            let is_def = occ.symbol_roles & (SymbolRole::Definition as i32) != 0;
            let kind = symbol_kinds.get(&occ.symbol).cloned().flatten();
            let entity = if is_local {
                EntityKeyObs::Project {
                    unit: BTreeMap::new(),
                    path: occ.symbol.clone(),
                    kind: None,
                }
            } else {
                map_scip_symbol(&occ.symbol, language, &project_packages, kind)
            };

            if is_def {
                observations.push(Observation::Definition {
                    at: Some(site),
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
                    out_of_profile: is_local,
                });
            }
        }

        // Pass 3: emit relationships from SymbolInformation.
        for info in &doc.symbols {
            if info.symbol.is_empty() || info.symbol.starts_with("local ") {
                continue;
            }
            let from_kind = symbol_kinds.get(&info.symbol).cloned().flatten();
            let from = map_scip_symbol(&info.symbol, language, &project_packages, from_kind);
            for rel in &info.relationships {
                if rel.symbol.is_empty() || rel.symbol.starts_with("local ") {
                    continue;
                }
                if rel.is_implementation {
                    let to_kind = symbol_kinds.get(&rel.symbol).cloned().flatten();
                    let to = map_scip_symbol(&rel.symbol, language, &project_packages, to_kind);
                    observations.push(Observation::Relation {
                        kind: "implements".to_owned(),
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
        // Fallback when no source bytes are available: assume 0-based scalar offsets.
        (start_raw + 1, end_raw + 1, None)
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
                    // Offset fell inside a surrogate pair.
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
                    // Offset fell inside a multibyte UTF-8 sequence.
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
    let Some(parsed) = parse_scip_symbol(symbol) else {
        return EntityKeyObs::Project {
            unit: BTreeMap::new(),
            path: symbol.to_owned(),
            kind,
        };
    };

    let canonical_path = format_descriptors(&parsed.package_name, &parsed.descriptors, language);
    let is_project = project_packages.contains(&parsed.package_name)
        || project_packages.contains(&parsed.package_name.replace('-', "_"));

    if is_project {
        let mut unit = BTreeMap::new();
        if !parsed.package_name.is_empty() && parsed.package_name != "." {
            match language {
                "rust" => {
                    unit.insert("package".to_owned(), parsed.package_name.clone());
                    if !parsed.package_version.is_empty() && parsed.package_version != "." {
                        unit.insert("package-version".to_owned(), parsed.package_version.clone());
                    }
                }
                _ => {
                    unit.insert("name".to_owned(), parsed.package_name.clone());
                }
            }
        }
        EntityKeyObs::Project {
            unit,
            path: canonical_path,
            kind,
        }
    } else {
        let version = (!parsed.package_version.is_empty() && parsed.package_version != ".")
            .then_some(parsed.package_version);
        EntityKeyObs::External {
            distribution: parsed.package_name,
            version,
            path: canonical_path,
            kind,
        }
    }
}

struct ParsedScipSymbol {
    package_name: String,
    package_version: String,
    descriptors: Vec<String>,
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

fn split_scip_descriptors(desc: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = desc.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '`' {
            // Backtick-escaped identifier
            i += 1;
            while i < chars.len() {
                if chars[i] == '`' {
                    if chars.get(i + 1) == Some(&'`') {
                        cur.push('`');
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    cur.push(chars[i]);
                    i += 1;
                }
            }
            continue;
        }
        match ch {
            '/' | '#' | '.' | ':' | '!' => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                i += 1;
            }
            '(' => {
                // Method disambiguator `(...)` followed by `.` or parameter `(p)`
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                while i < chars.len() && chars[i] != ')' {
                    i += 1;
                }
                if i < chars.len() {
                    i += 1; // ')'
                }
                if chars.get(i) == Some(&'.') {
                    i += 1;
                }
            }
            '[' => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                i += 1;
                while i < chars.len() && chars[i] != ']' {
                    cur.push(chars[i]);
                    i += 1;
                }
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                if i < chars.len() {
                    i += 1;
                }
            }
            _ => {
                cur.push(ch);
                i += 1;
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn format_descriptors(package_name: &str, descriptors: &[String], language: &str) -> String {
    match language {
        "rust" => {
            let crate_name = package_name.replace('-', "_");
            if descriptors.is_empty() {
                crate_name
            } else if descriptors.first().map(String::as_str) == Some(crate_name.as_str()) {
                descriptors.join("::")
            } else if !crate_name.is_empty() && crate_name != "." {
                format!("{crate_name}::{}", descriptors.join("::"))
            } else {
                descriptors.join("::")
            }
        }
        _ => descriptors.join("."),
    }
}

fn collect_project_packages(dataset: &Value) -> BTreeSet<String> {
    let mut packages = BTreeSet::new();
    if let Some(name) = dataset.pointer("/project/name").and_then(Value::as_str) {
        packages.insert(name.to_owned());
    }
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
            if let Some(name) = u.get("name").and_then(Value::as_str) {
                packages.insert(name.to_owned());
            }
        }
    }
    packages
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
    if roles & (SymbolRole::Import as i32) != 0 {
        Some("import".to_owned())
    } else if roles & (SymbolRole::WriteAccess as i32) != 0 {
        Some("write".to_owned())
    } else if roles & (SymbolRole::ReadAccess as i32) != 0 {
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
        .max_by_key(|(def_site, _)| (def_site.start_line, def_site.start_col))
        .map(|(_, entity)| entity.clone())
}
