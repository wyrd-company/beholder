// ---
// relationships:
//   implements: semantic-oracle-model
//   references: semantic-oracle-signatures
// ---
//! Format-neutral semantic-oracle evaluator.
//!
//! Compares normalized [`ObservationSet`] output produced by any indexer adapter
//! against one semantic-oracle dataset bound to a single context. Every expected
//! fact unit and every observation lands in exactly one evaluation category,
//! grouped across project, context, fact kind, role, disposition, origin, basis,
//! API boundary, and signature slot class without a weighted aggregate score.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::locator::{Locator, Position, SourceText};
use crate::project::ProjectFiles;
use crate::rules::ProfileRules;
use crate::signature::{self, SlotClass};

/// Observation forms defined by `semantic-oracle-model`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ObservationForm {
    Document,
    Membership,
    Definition,
    Reference,
    Relation,
    DeclaredVisibility,
    EffectiveVisibility,
    PublicApiMember,
    Signature,
    Extension,
}

impl ObservationForm {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Membership => "membership",
            Self::Definition => "definition",
            Self::Reference => "reference",
            Self::Relation => "relation",
            Self::DeclaredVisibility => "declared-visibility",
            Self::EffectiveVisibility => "effective-visibility",
            Self::PublicApiMember => "public-api-member",
            Self::Signature => "signature",
            Self::Extension => "extension",
        }
    }
}

/// Signature capabilities declared by an adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignatureCapability {
    SignatureShape,
    SignatureDeclaredType,
    SignatureInferredType,
    SignatureValue,
    SignatureAutoTrait,
}

impl SignatureCapability {
    pub fn for_slot_class(class: SlotClass) -> Self {
        match class {
            SlotClass::Shape => Self::SignatureShape,
            SlotClass::DeclaredType => Self::SignatureDeclaredType,
            SlotClass::InferredType => Self::SignatureInferredType,
            SlotClass::Value => Self::SignatureValue,
            SlotClass::AutoTrait => Self::SignatureAutoTrait,
        }
    }
}

/// Capabilities an adapter declares it can produce.
///
/// Expected fact units outside these capabilities are classified as
/// `unsupported` rather than `missing`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterCapabilities {
    #[serde(default)]
    pub forms: BTreeSet<ObservationForm>,
    /// Supported reference roles. Empty means all reference roles are supported
    /// whenever `ObservationForm::Reference` is declared.
    #[serde(default)]
    pub reference_roles: BTreeSet<String>,
    /// Supported relation kinds (`inherits`, `implements`, `overrides`,
    /// `aliases`, `exports`). Empty means all relation kinds are supported
    /// whenever `ObservationForm::Relation` is declared.
    #[serde(default)]
    pub relation_kinds: BTreeSet<String>,
    /// Supported effective-visibility boundaries (`unit`, `project`, `external`).
    /// Empty means all boundaries are supported whenever
    /// `ObservationForm::EffectiveVisibility` is declared.
    #[serde(default)]
    pub visibility_boundaries: BTreeSet<String>,
    /// Supported extension kinds (for example `rust:reachable-unnameable`).
    #[serde(default)]
    pub extensions: BTreeSet<String>,
    /// Supported signature slot classes.
    #[serde(default)]
    pub signature: BTreeSet<SignatureCapability>,
}

impl AdapterCapabilities {
    /// A full-capability declaration covering every common form and signature class.
    pub fn all_common() -> Self {
        Self {
            forms: [
                ObservationForm::Document,
                ObservationForm::Membership,
                ObservationForm::Definition,
                ObservationForm::Reference,
                ObservationForm::Relation,
                ObservationForm::DeclaredVisibility,
                ObservationForm::EffectiveVisibility,
                ObservationForm::PublicApiMember,
                ObservationForm::Signature,
            ]
            .into_iter()
            .collect(),
            reference_roles: BTreeSet::new(),
            relation_kinds: BTreeSet::new(),
            visibility_boundaries: BTreeSet::new(),
            extensions: BTreeSet::new(),
            signature: [
                SignatureCapability::SignatureShape,
                SignatureCapability::SignatureDeclaredType,
                SignatureCapability::SignatureInferredType,
                SignatureCapability::SignatureValue,
                SignatureCapability::SignatureAutoTrait,
            ]
            .into_iter()
            .collect(),
        }
    }

    pub fn supports_form(&self, form: ObservationForm) -> bool {
        self.forms.contains(&form)
    }

    pub fn supports_reference_role(&self, role: &str) -> bool {
        self.supports_form(ObservationForm::Reference)
            && (self.reference_roles.is_empty() || self.reference_roles.contains(role))
    }

    pub fn supports_relation_kind(&self, kind: &str) -> bool {
        self.supports_form(ObservationForm::Relation)
            && (self.relation_kinds.is_empty() || self.relation_kinds.contains(kind))
    }

    pub fn supports_visibility_boundary(&self, boundary: &str) -> bool {
        self.supports_form(ObservationForm::EffectiveVisibility)
            && (self.visibility_boundaries.is_empty()
                || self.visibility_boundaries.contains(boundary))
    }

    pub fn supports_extension(&self, kind: &str) -> bool {
        self.supports_form(ObservationForm::Extension) && self.extensions.contains(kind)
    }

    pub fn supports_signature_class(&self, class: SlotClass) -> bool {
        self.supports_form(ObservationForm::Signature)
            && self
                .signature
                .contains(&SignatureCapability::for_slot_class(class))
    }
}

/// Normalized source span in the model's 1-based Unicode scalar coordinate system.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Site {
    pub path: String,
    pub start_line: usize,
    pub start_col: usize,
    pub end_line: usize,
    pub end_col: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl Site {
    pub fn from_locator(locator: &Locator) -> Self {
        Self {
            path: locator.path.clone(),
            start_line: locator.start.line,
            start_col: locator.start.column,
            end_line: locator.end.line,
            end_col: locator.end.column,
            text: Some(locator.text.clone()),
        }
    }

    pub fn new(
        path: impl Into<String>,
        start: Position,
        end: Position,
        text: Option<String>,
    ) -> Self {
        Self {
            path: path.into(),
            start_line: start.line,
            start_col: start.column,
            end_line: end.line,
            end_col: end.column,
            text,
        }
    }

    /// Coordinate key ignoring text (exact span coordinates).
    pub fn span_key(&self) -> (&str, usize, usize, usize, usize) {
        (
            &self.path,
            self.start_line,
            self.start_col,
            self.end_line,
            self.end_col,
        )
    }

    pub fn display_compact(&self) -> String {
        format!(
            "{}:{}:{}-{}:{}",
            self.path, self.start_line, self.start_col, self.end_line, self.end_col
        )
    }
}

/// Entity identifier emitted by an adapter.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "kebab-case")]
pub enum EntityKeyObs {
    /// Direct dataset entity or external id (used in controlled fixtures or
    /// when an adapter already mapped keys).
    Id { id: String },
    /// Project entity key `(unit key, canonical path, optional kind)`.
    Project {
        #[serde(default)]
        unit: BTreeMap<String, String>,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
    },
    /// External entity key `(distribution, optional version, canonical path, optional kind)`.
    External {
        distribution: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
    },
}

impl EntityKeyObs {
    pub fn id(id: impl Into<String>) -> Self {
        Self::Id { id: id.into() }
    }

    pub fn display_key(&self) -> String {
        match self {
            Self::Id { id } => id.clone(),
            Self::Project { unit, path, kind } => {
                let unit_str = format_kv(unit);
                match kind {
                    Some(k) => format!("project({unit_str})::{path}:{k}"),
                    None => format!("project({unit_str})::{path}"),
                }
            }
            Self::External {
                distribution,
                version,
                path,
                kind,
            } => {
                let ver = version.as_deref().unwrap_or("*");
                match kind {
                    Some(k) => format!("ext({distribution}@{ver})::{path}:{k}"),
                    None => format!("ext({distribution}@{ver})::{path}"),
                }
            }
        }
    }
}

/// Unit key emitted by an adapter for document membership observations.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UnitKeyObs {
    Id(String),
    Members(BTreeMap<String, String>),
}

impl UnitKeyObs {
    pub fn display_key(&self) -> String {
        match self {
            Self::Id(id) => id.clone(),
            Self::Members(members) => format_kv(members),
        }
    }
}

/// Normalized observation emitted by an adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "form", rename_all = "kebab-case")]
pub enum Observation {
    Document {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
    },
    Membership {
        path: String,
        unit: UnitKeyObs,
    },
    Definition {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Site>,
        entity: EntityKeyObs,
        #[serde(default)]
        out_of_profile: bool,
    },
    Reference {
        at: Site,
        target: EntityKeyObs,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<EntityKeyObs>,
        #[serde(default)]
        out_of_profile: bool,
    },
    Relation {
        kind: String,
        from: EntityKeyObs,
        to: EntityKeyObs,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    DeclaredVisibility {
        entity: EntityKeyObs,
        value: String,
    },
    EffectiveVisibility {
        entity: EntityKeyObs,
        boundary: String,
        access: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
    },
    PublicApiMember {
        distribution: String,
        entity: EntityKeyObs,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        access: Option<String>,
    },
    Signature {
        entity: EntityKeyObs,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alternative: Option<Site>,
        slot: String,
        value: String,
    },
    Extension {
        kind: String,
        key: BTreeMap<String, Value>,
        #[serde(default)]
        values: BTreeMap<String, Value>,
    },
}

/// Complete normalized input produced by an adapter for one bound context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservationSet {
    pub adapter: String,
    pub context: String,
    pub capabilities: AdapterCapabilities,
    #[serde(default)]
    pub observations: Vec<Observation>,
}

/// Evaluation category assigned to every fact unit and observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    Matched,
    Missing,
    Unexpected,
    WrongTarget,
    WrongRole,
    WrongSource,
    WrongValue,
    Duplicate,
    Unsupported,
    OutOfProfile,
    Stale,
    Indeterminate,
}

impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Matched => "matched",
            Self::Missing => "missing",
            Self::Unexpected => "unexpected",
            Self::WrongTarget => "wrong-target",
            Self::WrongRole => "wrong-role",
            Self::WrongSource => "wrong-source",
            Self::WrongValue => "wrong-value",
            Self::Duplicate => "duplicate",
            Self::Unsupported => "unsupported",
            Self::OutOfProfile => "out-of-profile",
            Self::Stale => "stale",
            Self::Indeterminate => "indeterminate",
        }
    }

    pub fn is_incorrect(self) -> bool {
        matches!(
            self,
            Self::WrongTarget | Self::WrongRole | Self::WrongSource | Self::WrongValue
        )
    }
}

/// Category counts for one grouping bucket.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryCounts {
    pub matched: usize,
    #[serde(default)]
    pub equivalent: usize,
    pub missing: usize,
    pub unexpected: usize,
    pub wrong_target: usize,
    pub wrong_role: usize,
    pub wrong_source: usize,
    pub wrong_value: usize,
    pub duplicate: usize,
    pub unsupported: usize,
    pub out_of_profile: usize,
    pub stale: usize,
    pub indeterminate: usize,
}

impl CategoryCounts {
    pub fn increment(&mut self, category: Category) {
        match category {
            Category::Matched => self.matched += 1,
            Category::Missing => self.missing += 1,
            Category::Unexpected => self.unexpected += 1,
            Category::WrongTarget => self.wrong_target += 1,
            Category::WrongRole => self.wrong_role += 1,
            Category::WrongSource => self.wrong_source += 1,
            Category::WrongValue => self.wrong_value += 1,
            Category::Duplicate => self.duplicate += 1,
            Category::Unsupported => self.unsupported += 1,
            Category::OutOfProfile => self.out_of_profile += 1,
            Category::Stale => self.stale += 1,
            Category::Indeterminate => self.indeterminate += 1,
        }
    }

    pub fn add_assign(&mut self, other: &Self) {
        self.matched += other.matched;
        self.equivalent += other.equivalent;
        self.missing += other.missing;
        self.unexpected += other.unexpected;
        self.wrong_target += other.wrong_target;
        self.wrong_role += other.wrong_role;
        self.wrong_source += other.wrong_source;
        self.wrong_value += other.wrong_value;
        self.duplicate += other.duplicate;
        self.unsupported += other.unsupported;
        self.out_of_profile += other.out_of_profile;
        self.stale += other.stale;
        self.indeterminate += other.indeterminate;
    }

    pub fn incorrect(&self) -> usize {
        self.wrong_target + self.wrong_role + self.wrong_source + self.wrong_value
    }

    /// `matched / (matched + missing + incorrect)`, or `None` when denominator is 0.
    pub fn recall(&self) -> Option<f64> {
        let denom = self.matched + self.missing + self.incorrect();
        (denom > 0).then_some(self.matched as f64 / denom as f64)
    }

    /// `matched / (matched + unexpected + incorrect)`, or `None` when denominator is 0.
    pub fn precision(&self) -> Option<f64> {
        let denom = self.matched + self.unexpected + self.incorrect();
        (denom > 0).then_some(self.matched as f64 / denom as f64)
    }
}

/// Micro counts and derived rates for a grouping bucket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BucketMetrics {
    pub counts: CategoryCounts,
    pub incorrect: usize,
    pub recall: Option<f64>,
    pub precision: Option<f64>,
}

impl BucketMetrics {
    pub fn from_counts(counts: CategoryCounts) -> Self {
        let incorrect = counts.incorrect();
        let recall = counts.recall();
        let precision = counts.precision();
        Self {
            counts,
            incorrect,
            recall,
            precision,
        }
    }
}

/// Unweighted macro mean over projects whose denominator is non-zero.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MacroRate {
    pub mean: Option<f64>,
    pub included_projects: usize,
    pub excluded_zero_denominator: usize,
}

impl MacroRate {
    fn from_values(values: impl IntoIterator<Item = Option<f64>>) -> Self {
        let mut sum = 0.0;
        let mut included = 0usize;
        let mut excluded = 0usize;
        for value in values {
            match value {
                Some(v) => {
                    sum += v;
                    included += 1;
                }
                None => excluded += 1,
            }
        }
        Self {
            mean: (included > 0).then_some(sum / included as f64),
            included_projects: included,
            excluded_zero_denominator: excluded,
        }
    }
}

/// Macro precision and recall for one grouping key across projects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MacroMetrics {
    pub recall: MacroRate,
    pub precision: MacroRate,
}

/// One non-`matched` outcome listed in a report.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Discrepancy {
    pub project: String,
    pub context: String,
    pub form: ObservationForm,
    pub category: Category,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed: Option<String>,
    pub api_boundary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot_class: Option<String>,
}

/// All report groupings required by `semantic-oracle-model`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Groupings {
    pub by_project: BTreeMap<String, BucketMetrics>,
    pub by_context: BTreeMap<String, BucketMetrics>,
    pub by_fact_kind: BTreeMap<String, BucketMetrics>,
    pub by_role: BTreeMap<String, BucketMetrics>,
    pub by_disposition: BTreeMap<String, BucketMetrics>,
    pub by_origin: BTreeMap<String, BucketMetrics>,
    pub by_basis: BTreeMap<String, BucketMetrics>,
    pub by_api_boundary: BTreeMap<String, BucketMetrics>,
    pub by_slot_class: BTreeMap<String, BucketMetrics>,
}

/// Per-grouping macro rates and project inclusion/exclusion counts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MacroGroupings {
    pub by_context: BTreeMap<String, MacroMetrics>,
    pub by_fact_kind: BTreeMap<String, MacroMetrics>,
    pub by_role: BTreeMap<String, MacroMetrics>,
    pub by_disposition: BTreeMap<String, MacroMetrics>,
    pub by_origin: BTreeMap<String, MacroMetrics>,
    pub by_basis: BTreeMap<String, MacroMetrics>,
    pub by_api_boundary: BTreeMap<String, MacroMetrics>,
    pub by_slot_class: BTreeMap<String, MacroMetrics>,
}

/// Deterministic evaluation report for one dataset and one bound context.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationReport {
    pub project: String,
    pub language: String,
    pub context: String,
    pub adapter: String,
    pub micro: BucketMetrics,
    pub macro_rates: MacroMetrics,
    pub groupings: Groupings,
    pub macro_groupings: MacroGroupings,
    pub stale_documents: Vec<String>,
    pub non_matched: Vec<Discrepancy>,
}

/// Multi-project aggregate report preserving per-project macro means without
/// any weighted aggregate across categories or fact kinds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorpusReport {
    pub adapter: String,
    pub projects: Vec<EvaluationReport>,
    pub micro: BucketMetrics,
    pub macro_rates: MacroMetrics,
    pub groupings: Groupings,
    pub macro_by_context: BTreeMap<String, MacroMetrics>,
    pub macro_by_fact_kind: BTreeMap<String, MacroMetrics>,
    pub macro_by_role: BTreeMap<String, MacroMetrics>,
    pub macro_by_disposition: BTreeMap<String, MacroMetrics>,
    pub macro_by_origin: BTreeMap<String, MacroMetrics>,
    pub macro_by_basis: BTreeMap<String, MacroMetrics>,
    pub macro_by_api_boundary: BTreeMap<String, MacroMetrics>,
    pub macro_by_slot_class: BTreeMap<String, MacroMetrics>,
}

impl EvaluationReport {
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).expect("evaluation report serializes")
    }

    pub fn format_human(&self) -> String {
        let mut out = String::new();
        writeln!(
            out,
            "Semantic-Oracle Evaluation: {} ({}) [context: {}, adapter: {}]",
            self.project, self.language, self.context, self.adapter
        )
        .unwrap();
        writeln!(out, "Micro summary (no weighted aggregate):").unwrap();
        write_bucket(&mut out, "  total", &self.micro);
        writeln!(
            out,
            "  macro: recall={} (n={}, excluded={}), precision={} (n={}, excluded={})",
            fmt_rate(self.macro_rates.recall.mean),
            self.macro_rates.recall.included_projects,
            self.macro_rates.recall.excluded_zero_denominator,
            fmt_rate(self.macro_rates.precision.mean),
            self.macro_rates.precision.included_projects,
            self.macro_rates.precision.excluded_zero_denominator,
        )
        .unwrap();
        if !self.stale_documents.is_empty() {
            writeln!(out, "Stale documents: {}", self.stale_documents.join(", ")).unwrap();
        }
        write_grouping(
            &mut out,
            "By fact kind",
            &self.groupings.by_fact_kind,
            &self.macro_groupings.by_fact_kind,
        );
        write_grouping(
            &mut out,
            "By API boundary",
            &self.groupings.by_api_boundary,
            &self.macro_groupings.by_api_boundary,
        );
        if !self.groupings.by_slot_class.is_empty() {
            write_grouping(
                &mut out,
                "By slot class",
                &self.groupings.by_slot_class,
                &self.macro_groupings.by_slot_class,
            );
        }
        if !self.groupings.by_role.is_empty() {
            write_grouping(
                &mut out,
                "By role",
                &self.groupings.by_role,
                &self.macro_groupings.by_role,
            );
        }
        if !self.groupings.by_disposition.is_empty() {
            write_grouping(
                &mut out,
                "By disposition",
                &self.groupings.by_disposition,
                &self.macro_groupings.by_disposition,
            );
        }
        if !self.groupings.by_origin.is_empty() {
            write_grouping(
                &mut out,
                "By origin",
                &self.groupings.by_origin,
                &self.macro_groupings.by_origin,
            );
        }
        if !self.groupings.by_basis.is_empty() {
            write_grouping(
                &mut out,
                "By basis",
                &self.groupings.by_basis,
                &self.macro_groupings.by_basis,
            );
        }
        if !self.non_matched.is_empty() {
            writeln!(out, "Non-matched units ({}):", self.non_matched.len()).unwrap();
            for item in &self.non_matched {
                let reason = item
                    .reason
                    .as_deref()
                    .map(|r| format!(" ({r})"))
                    .unwrap_or_default();
                write!(
                    out,
                    "  - [{}]{} {} {}",
                    item.category.as_str(),
                    reason,
                    item.form.as_str(),
                    item.key
                )
                .unwrap();
                if let Some(expected) = &item.expected {
                    write!(out, " expected={expected}").unwrap();
                }
                if let Some(observed) = &item.observed {
                    write!(out, " observed={observed}").unwrap();
                }
                writeln!(out).unwrap();
            }
        }
        out
    }
}

impl CorpusReport {
    pub fn aggregate(adapter: impl Into<String>, projects: Vec<EvaluationReport>) -> Self {
        let mut total = CategoryCounts::default();
        let mut by_project: BTreeMap<String, CategoryCounts> = BTreeMap::new();
        let mut by_context: BTreeMap<String, CategoryCounts> = BTreeMap::new();
        let mut by_fact_kind: BTreeMap<String, CategoryCounts> = BTreeMap::new();
        let mut by_role: BTreeMap<String, CategoryCounts> = BTreeMap::new();
        let mut by_disposition: BTreeMap<String, CategoryCounts> = BTreeMap::new();
        let mut by_origin: BTreeMap<String, CategoryCounts> = BTreeMap::new();
        let mut by_basis: BTreeMap<String, CategoryCounts> = BTreeMap::new();
        let mut by_api_boundary: BTreeMap<String, CategoryCounts> = BTreeMap::new();
        let mut by_slot_class: BTreeMap<String, CategoryCounts> = BTreeMap::new();

        for report in &projects {
            total.add_assign(&report.micro.counts);
            merge_buckets(&mut by_project, &report.groupings.by_project);
            merge_buckets(&mut by_context, &report.groupings.by_context);
            merge_buckets(&mut by_fact_kind, &report.groupings.by_fact_kind);
            merge_buckets(&mut by_role, &report.groupings.by_role);
            merge_buckets(&mut by_disposition, &report.groupings.by_disposition);
            merge_buckets(&mut by_origin, &report.groupings.by_origin);
            merge_buckets(&mut by_basis, &report.groupings.by_basis);
            merge_buckets(&mut by_api_boundary, &report.groupings.by_api_boundary);
            merge_buckets(&mut by_slot_class, &report.groupings.by_slot_class);
        }

        // Aggregate per unique project first so a project evaluated across multiple
        // contexts receives equal weight (1 project) in the unweighted macro mean.
        let finalized_projects = finalize_buckets(by_project);
        let macro_rates = MacroMetrics {
            recall: MacroRate::from_values(finalized_projects.values().map(|b| b.recall)),
            precision: MacroRate::from_values(finalized_projects.values().map(|b| b.precision)),
        };

        let macro_by_context = macro_for_grouping(&projects, |g| &g.by_context);
        let macro_by_fact_kind = macro_for_grouping(&projects, |g| &g.by_fact_kind);
        let macro_by_role = macro_for_grouping(&projects, |g| &g.by_role);
        let macro_by_disposition = macro_for_grouping(&projects, |g| &g.by_disposition);
        let macro_by_origin = macro_for_grouping(&projects, |g| &g.by_origin);
        let macro_by_basis = macro_for_grouping(&projects, |g| &g.by_basis);
        let macro_by_api_boundary = macro_for_grouping(&projects, |g| &g.by_api_boundary);
        let macro_by_slot_class = macro_for_grouping(&projects, |g| &g.by_slot_class);

        Self {
            adapter: adapter.into(),
            projects,
            micro: BucketMetrics::from_counts(total),
            macro_rates,
            groupings: Groupings {
                by_project: finalized_projects,
                by_context: finalize_buckets(by_context),
                by_fact_kind: finalize_buckets(by_fact_kind),
                by_role: finalize_buckets(by_role),
                by_disposition: finalize_buckets(by_disposition),
                by_origin: finalize_buckets(by_origin),
                by_basis: finalize_buckets(by_basis),
                by_api_boundary: finalize_buckets(by_api_boundary),
                by_slot_class: finalize_buckets(by_slot_class),
            },
            macro_by_context,
            macro_by_fact_kind,
            macro_by_role,
            macro_by_disposition,
            macro_by_origin,
            macro_by_basis,
            macro_by_api_boundary,
            macro_by_slot_class,
        }
    }
}

fn merge_buckets(
    target: &mut BTreeMap<String, CategoryCounts>,
    source: &BTreeMap<String, BucketMetrics>,
) {
    for (key, value) in source {
        target
            .entry(key.clone())
            .or_default()
            .add_assign(&value.counts);
    }
}

fn finalize_buckets(map: BTreeMap<String, CategoryCounts>) -> BTreeMap<String, BucketMetrics> {
    map.into_iter()
        .map(|(k, v)| (k, BucketMetrics::from_counts(v)))
        .collect()
}

fn macro_for_grouping(
    reports: &[EvaluationReport],
    select: impl Fn(&Groupings) -> &BTreeMap<String, BucketMetrics>,
) -> BTreeMap<String, MacroMetrics> {
    let project_names: BTreeSet<&str> = reports.iter().map(|r| r.project.as_str()).collect();
    let keys: BTreeSet<String> = reports
        .iter()
        .flat_map(|r| select(&r.groupings).keys().cloned())
        .collect();
    let mut out = BTreeMap::new();
    for key in keys {
        let mut per_project: BTreeMap<&str, CategoryCounts> = project_names
            .iter()
            .map(|&name| (name, CategoryCounts::default()))
            .collect();
        for report in reports {
            if let Some(bucket) = select(&report.groupings).get(&key) {
                per_project
                    .entry(report.project.as_str())
                    .or_default()
                    .add_assign(&bucket.counts);
            }
        }
        let recall = MacroRate::from_values(per_project.values().map(CategoryCounts::recall));
        let precision = MacroRate::from_values(per_project.values().map(CategoryCounts::precision));
        out.insert(key, MacroMetrics { recall, precision });
    }
    out
}

fn fmt_rate(rate: Option<f64>) -> String {
    match rate {
        Some(v) => format!("{:.4}", v),
        None => "undefined".to_owned(),
    }
}

fn write_bucket(out: &mut String, label: &str, bucket: &BucketMetrics) {
    let c = &bucket.counts;
    let equiv = if c.equivalent > 0 {
        format!(" equivalent={}", c.equivalent)
    } else {
        String::new()
    };
    writeln!(
        out,
        "{label}: matched={}{equiv} missing={} unexpected={} incorrect={} (target={} role={} source={} value={}) duplicate={} unsupported={} out-of-profile={} stale={} indeterminate={} | recall={} precision={}",
        c.matched,
        c.missing,
        c.unexpected,
        bucket.incorrect,
        c.wrong_target,
        c.wrong_role,
        c.wrong_source,
        c.wrong_value,
        c.duplicate,
        c.unsupported,
        c.out_of_profile,
        c.stale,
        c.indeterminate,
        fmt_rate(bucket.recall),
        fmt_rate(bucket.precision),
    )
    .unwrap();
}

fn write_grouping(
    out: &mut String,
    heading: &str,
    map: &BTreeMap<String, BucketMetrics>,
    macro_map: &BTreeMap<String, MacroMetrics>,
) {
    writeln!(out, "{heading}:").unwrap();
    for (key, bucket) in map {
        let c = &bucket.counts;
        let equiv = if c.equivalent > 0 {
            format!(" equivalent={}", c.equivalent)
        } else {
            String::new()
        };
        let macro_suffix = macro_map.get(key).map_or_else(String::new, |m| {
            format!(
                " | macro-recall={} (n={}, excluded={}) macro-precision={} (n={}, excluded={})",
                fmt_rate(m.recall.mean),
                m.recall.included_projects,
                m.recall.excluded_zero_denominator,
                fmt_rate(m.precision.mean),
                m.precision.included_projects,
                m.precision.excluded_zero_denominator,
            )
        });
        writeln!(
            out,
            "  {key}: matched={}{equiv} missing={} unexpected={} incorrect={} (target={} role={} source={} value={}) duplicate={} unsupported={} out-of-profile={} stale={} indeterminate={} | recall={} precision={}{macro_suffix}",
            c.matched,
            c.missing,
            c.unexpected,
            bucket.incorrect,
            c.wrong_target,
            c.wrong_role,
            c.wrong_source,
            c.wrong_value,
            c.duplicate,
            c.unsupported,
            c.out_of_profile,
            c.stale,
            c.indeterminate,
            fmt_rate(bucket.recall),
            fmt_rate(bucket.precision),
        )
        .unwrap();
    }
}

fn single_project_macro(map: &BTreeMap<String, BucketMetrics>) -> BTreeMap<String, MacroMetrics> {
    map.iter()
        .map(|(k, b)| {
            (
                k.clone(),
                MacroMetrics {
                    recall: MacroRate::from_values([b.recall]),
                    precision: MacroRate::from_values([b.precision]),
                },
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Internal dataset projection and evaluation engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct UnitMeta {
    form: ObservationForm,
    role: Option<String>,
    disposition: Option<String>,
    origin: Option<String>,
    basis: Option<String>,
    api_boundary: String,
    slot_class: Option<String>,
}

struct Recorder {
    project: String,
    context: String,
    total: CategoryCounts,
    by_fact_kind: BTreeMap<String, CategoryCounts>,
    by_role: BTreeMap<String, CategoryCounts>,
    by_disposition: BTreeMap<String, CategoryCounts>,
    by_origin: BTreeMap<String, CategoryCounts>,
    by_basis: BTreeMap<String, CategoryCounts>,
    by_api_boundary: BTreeMap<String, CategoryCounts>,
    by_slot_class: BTreeMap<String, CategoryCounts>,
    non_matched: Vec<Discrepancy>,
}

impl Recorder {
    fn new(project: String, context: String) -> Self {
        Self {
            project,
            context,
            total: CategoryCounts::default(),
            by_fact_kind: BTreeMap::new(),
            by_role: BTreeMap::new(),
            by_disposition: BTreeMap::new(),
            by_origin: BTreeMap::new(),
            by_basis: BTreeMap::new(),
            by_api_boundary: BTreeMap::new(),
            by_slot_class: BTreeMap::new(),
            non_matched: Vec::new(),
        }
    }

    fn record(
        &mut self,
        category: Category,
        meta: &UnitMeta,
        key: String,
        reason: Option<String>,
        expected: Option<String>,
        observed: Option<String>,
    ) {
        self.total.increment(category);
        self.by_fact_kind
            .entry(meta.form.as_str().to_owned())
            .or_default()
            .increment(category);
        if let Some(role) = &meta.role {
            self.by_role
                .entry(role.clone())
                .or_default()
                .increment(category);
        }
        if let Some(disp) = &meta.disposition {
            self.by_disposition
                .entry(disp.clone())
                .or_default()
                .increment(category);
        }
        if let Some(origin) = &meta.origin {
            self.by_origin
                .entry(origin.clone())
                .or_default()
                .increment(category);
        }
        if let Some(basis) = &meta.basis {
            self.by_basis
                .entry(basis.clone())
                .or_default()
                .increment(category);
        }
        self.by_api_boundary
            .entry(meta.api_boundary.clone())
            .or_default()
            .increment(category);
        if let Some(sc) = &meta.slot_class {
            self.by_slot_class
                .entry(sc.clone())
                .or_default()
                .increment(category);
        }
        if category != Category::Matched {
            self.non_matched.push(Discrepancy {
                project: self.project.clone(),
                context: self.context.clone(),
                form: meta.form,
                category,
                reason,
                key,
                expected,
                observed,
                api_boundary: meta.api_boundary.clone(),
                slot_class: meta.slot_class.clone(),
            });
        }
    }

    fn record_equivalent(&mut self, meta: &UnitMeta) {
        self.total.equivalent += 1;
        self.by_fact_kind
            .entry(meta.form.as_str().to_owned())
            .or_default()
            .equivalent += 1;
        if let Some(role) = &meta.role {
            self.by_role.entry(role.clone()).or_default().equivalent += 1;
        }
        if let Some(disp) = &meta.disposition {
            self.by_disposition
                .entry(disp.clone())
                .or_default()
                .equivalent += 1;
        }
        if let Some(origin) = &meta.origin {
            self.by_origin.entry(origin.clone()).or_default().equivalent += 1;
        }
        if let Some(basis) = &meta.basis {
            self.by_basis.entry(basis.clone()).or_default().equivalent += 1;
        }
        self.by_api_boundary
            .entry(meta.api_boundary.clone())
            .or_default()
            .equivalent += 1;
        if let Some(sc) = &meta.slot_class {
            self.by_slot_class.entry(sc.clone()).or_default().equivalent += 1;
        }
    }

    fn finish(
        mut self,
        language: String,
        adapter: String,
        stale_documents: Vec<String>,
    ) -> EvaluationReport {
        self.non_matched.sort();
        let micro = BucketMetrics::from_counts(self.total.clone());
        let macro_rates = MacroMetrics {
            recall: MacroRate::from_values([micro.recall]),
            precision: MacroRate::from_values([micro.precision]),
        };
        let mut by_project = BTreeMap::new();
        by_project.insert(self.project.clone(), micro.clone());
        let mut by_context = BTreeMap::new();
        by_context.insert(self.context.clone(), micro.clone());

        let groupings = Groupings {
            by_project,
            by_context,
            by_fact_kind: finalize_buckets(self.by_fact_kind),
            by_role: finalize_buckets(self.by_role),
            by_disposition: finalize_buckets(self.by_disposition),
            by_origin: finalize_buckets(self.by_origin),
            by_basis: finalize_buckets(self.by_basis),
            by_api_boundary: finalize_buckets(self.by_api_boundary),
            by_slot_class: finalize_buckets(self.by_slot_class),
        };
        let macro_groupings = MacroGroupings {
            by_context: single_project_macro(&groupings.by_context),
            by_fact_kind: single_project_macro(&groupings.by_fact_kind),
            by_role: single_project_macro(&groupings.by_role),
            by_disposition: single_project_macro(&groupings.by_disposition),
            by_origin: single_project_macro(&groupings.by_origin),
            by_basis: single_project_macro(&groupings.by_basis),
            by_api_boundary: single_project_macro(&groupings.by_api_boundary),
            by_slot_class: single_project_macro(&groupings.by_slot_class),
        };

        EvaluationReport {
            project: self.project,
            language,
            context: self.context,
            adapter,
            micro,
            macro_rates,
            groupings,
            macro_groupings,
            stale_documents,
            non_matched: self.non_matched,
        }
    }
}

#[derive(Debug, Clone)]
struct UnitInfo {
    id: String,
    key_members: BTreeMap<String, String>,
    contexts: BTreeSet<String>,
}

#[derive(Debug, Clone)]
struct EntityInfo {
    id: String,
    unit: String,
    name: Option<String>,
    path: String,
    kind: String,
    language_kind: Option<String>,
    parent: Option<String>,
    origin: String,
    contexts: BTreeSet<String>,
}

#[derive(Debug, Clone)]
struct ContextRefInfo {
    site: Site,
    from: String,
    role: String,
    target: Option<String>,
}

#[derive(Debug, Clone)]
struct ExternalInfo {
    id: String,
    distribution: String,
    version: Option<String>,
    path: String,
    kind: String,
}

struct DatasetIndex {
    project: String,
    language: String,
    all_contexts: BTreeSet<String>,
    doc_sha256: BTreeMap<String, String>,
    doc_origins: BTreeMap<String, String>,
    units: BTreeMap<String, UnitInfo>,
    entities: BTreeMap<String, EntityInfo>,
    externals: BTreeMap<String, ExternalInfo>,
    public_api_entities: BTreeSet<String>,
    /// Unstated Python type slots per `(entity_id, alternative_site_span, slot_path)`.
    profile_unstated_slots: BTreeSet<(String, Option<SiteSpan>, String)>,
    /// `overrides` relations in bound context: `to` -> set of `from` entities.
    overrides_by_target: BTreeMap<String, BTreeSet<String>>,
    /// `implements`/`inherits` relations in bound context: `to` -> set of `from` types.
    subtypes_by_target: BTreeMap<String, BTreeSet<String>>,
    /// Constructor entities in bound context: `parent` -> set of constructor entity ids.
    constructors_by_parent: BTreeMap<String, BTreeSet<String>>,
    /// Bound-context references used to verify receiver-type evidence for
    /// `rust:impl-item-for-trait-call` and `csharp:override-for-virtual`.
    context_refs: Vec<ContextRefInfo>,
    /// Declared static type entity id (when a single concrete type) for parameters,
    /// variables, fields, properties, and constants in the bound context.
    entity_value_types: BTreeMap<String, String>,
    /// Declared return type entity id (when a single concrete type) for callables.
    callable_return_types: BTreeMap<String, String>,
    /// Loaded source texts for documents referenced by bound-context call sites
    /// (when project files are supplied to [`evaluate_with_files`]).
    doc_sources: BTreeMap<String, SourceText>,
}

impl DatasetIndex {
    fn build(
        dataset: &Value,
        bound_context: &str,
        files: Option<&dyn ProjectFiles>,
    ) -> Result<Self> {
        let project = dataset
            .pointer("/project/name")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let language = dataset
            .pointer("/project/language")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();

        let all_contexts: BTreeSet<String> = dataset
            .get("contexts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|c| c.get("id").and_then(Value::as_str).map(str::to_owned))
            .collect();
        if !all_contexts.contains(bound_context) {
            bail!(
                "context `{bound_context}` is not declared in dataset `{project}` (available: {})",
                all_contexts.iter().cloned().collect::<Vec<_>>().join(", ")
            );
        }

        let profile_rules = ProfileRules::for_language(&language);

        let mut doc_sha256 = BTreeMap::new();
        let mut doc_origins = BTreeMap::new();
        for doc in arr(dataset, "documents") {
            if let Some(path) = doc.get("path").and_then(Value::as_str) {
                if let Some(sha) = doc.get("sha256").and_then(Value::as_str) {
                    doc_sha256.insert(path.to_owned(), sha.to_owned());
                }
                if let Some(origin) = doc.get("origin").and_then(Value::as_str) {
                    doc_origins.insert(path.to_owned(), origin.to_owned());
                }
            }
        }

        let mut units = BTreeMap::new();
        for unit in arr(dataset, "units") {
            let Some(id) = unit.get("id").and_then(Value::as_str) else {
                continue;
            };
            let contexts = fact_contexts(unit, &all_contexts);
            let mut key_members = BTreeMap::new();
            let member_names: &[&str] = profile_rules.map_or(&["kind", "name"], |r| r.unit_key);
            for &name in member_names {
                if let Some(v) = unit.get(name) {
                    key_members.insert(name.to_owned(), scalar_string(v));
                }
            }
            if let Some(name) = unit.get("name").and_then(Value::as_str) {
                key_members
                    .entry("name".to_owned())
                    .or_insert_with(|| name.to_owned());
            }
            if let Some(kind) = unit.get("kind").and_then(Value::as_str) {
                key_members
                    .entry("kind".to_owned())
                    .or_insert_with(|| kind.to_owned());
            }
            units.insert(
                id.to_owned(),
                UnitInfo {
                    id: id.to_owned(),
                    key_members,
                    contexts,
                },
            );
        }

        let mut entities = BTreeMap::new();
        for entity in arr(dataset, "entities") {
            let Some(id) = entity.get("id").and_then(Value::as_str) else {
                continue;
            };
            let unit = entity
                .get("unit")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let default_ctxs = units
                .get(&unit)
                .map(|u| &u.contexts)
                .unwrap_or(&all_contexts);
            let contexts = fact_contexts(entity, default_ctxs);
            entities.insert(
                id.to_owned(),
                EntityInfo {
                    id: id.to_owned(),
                    unit,
                    name: entity
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    path: entity
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    kind: entity
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    language_kind: entity
                        .get("language-kind")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    parent: entity
                        .get("parent")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    origin: entity
                        .get("origin")
                        .and_then(Value::as_str)
                        .unwrap_or("source")
                        .to_owned(),
                    contexts,
                },
            );
        }

        let mut externals = BTreeMap::new();
        for ext in arr(dataset, "externals") {
            let Some(id) = ext.get("id").and_then(Value::as_str) else {
                continue;
            };
            externals.insert(
                id.to_owned(),
                ExternalInfo {
                    id: id.to_owned(),
                    distribution: ext
                        .get("distribution")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    version: ext
                        .get("version")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    path: ext
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    kind: ext
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                },
            );
        }

        let mut public_api_entities = BTreeSet::new();
        if let Some(members) = dataset
            .pointer("/public-api/members")
            .and_then(Value::as_array)
        {
            for member in members {
                if let Some(eid) = member.get("entity").and_then(Value::as_str) {
                    let default_ctxs = entities
                        .get(eid)
                        .map(|e| &e.contexts)
                        .unwrap_or(&all_contexts);
                    let ctxs = fact_contexts(member, default_ctxs);
                    if ctxs.contains(bound_context) {
                        public_api_entities.insert(eid.to_owned());
                    }
                }
            }
        }

        // Track unstated type slots per alternative & parameter group for Python,
        // where unannotated parameter/return/variable types are out-of-profile.
        let mut profile_unstated_slots: BTreeSet<(String, Option<SiteSpan>, String)> =
            BTreeSet::new();
        if language == "python" {
            let mut entities_with_sig = BTreeSet::new();
            if let Some(sigs) = dataset
                .pointer("/public-api/signatures")
                .and_then(Value::as_array)
            {
                for sig in sigs {
                    let Some(eid) = sig.get("entity").and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(ent) = entities.get(eid) else {
                        continue;
                    };
                    if !fact_contexts(sig, &ent.contexts).contains(bound_context) {
                        continue;
                    }
                    entities_with_sig.insert(eid.to_owned());
                    if let Some(alts) = sig.get("alternatives").and_then(Value::as_array) {
                        if !alts.is_empty() {
                            for alt in alts {
                                let alt_span = alt
                                    .get("at")
                                    .and_then(Locator::from_value)
                                    .map(|l| span_owned(&Site::from_locator(&l)));
                                let mut unstated = BTreeSet::new();
                                collect_python_unstated_slots(alt, &ent.kind, "", &mut unstated);
                                for slot in unstated {
                                    profile_unstated_slots.insert((
                                        eid.to_owned(),
                                        alt_span.clone(),
                                        slot,
                                    ));
                                }
                            }
                            continue;
                        }
                    }
                    let mut unstated = BTreeSet::new();
                    collect_python_unstated_slots(sig, &ent.kind, "", &mut unstated);
                    for slot in unstated {
                        profile_unstated_slots.insert((eid.to_owned(), None, slot));
                    }
                }
            }
            for eid in &public_api_entities {
                if entities_with_sig.contains(eid) {
                    continue;
                }
                let Some(ent) = entities.get(eid) else {
                    continue;
                };
                if ent.kind == "callable" {
                    profile_unstated_slots.insert((eid.clone(), None, "returns".to_owned()));
                } else if matches!(ent.kind.as_str(), "variable" | "field") {
                    profile_unstated_slots.insert((eid.clone(), None, "type".to_owned()));
                }
            }
        }

        let mut overrides_by_target: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut subtypes_by_target: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for rel in arr(dataset, "relations") {
            let Some(kind) = rel.get("kind").and_then(Value::as_str) else {
                continue;
            };
            let (Some(from), Some(to)) = (
                rel.get("from").and_then(Value::as_str),
                rel.get("to").and_then(Value::as_str),
            ) else {
                continue;
            };
            let default_ctxs = entities
                .get(from)
                .map(|e| &e.contexts)
                .unwrap_or(&all_contexts);
            if !fact_contexts(rel, default_ctxs).contains(bound_context) {
                continue;
            }
            if kind == "overrides" {
                overrides_by_target
                    .entry(to.to_owned())
                    .or_default()
                    .insert(from.to_owned());
            } else if matches!(kind, "implements" | "inherits") {
                subtypes_by_target
                    .entry(to.to_owned())
                    .or_default()
                    .insert(from.to_owned());
            }
        }

        let mut context_refs = Vec::new();
        for reference in arr(dataset, "references") {
            let Some(loc) = reference.get("at").and_then(Locator::from_value) else {
                continue;
            };
            let from = reference
                .get("from")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let default_ctxs = entities
                .get(&from)
                .map(|e| &e.contexts)
                .unwrap_or(&all_contexts);
            if !fact_contexts(reference, default_ctxs).contains(bound_context) {
                continue;
            }
            let role = reference
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("read")
                .to_owned();
            let target = reference
                .get("target")
                .and_then(Value::as_str)
                .map(str::to_owned);
            context_refs.push(ContextRefInfo {
                site: Site::from_locator(&loc),
                from,
                role,
                target,
            });
        }

        let mut entity_value_types: BTreeMap<String, String> = BTreeMap::new();
        let mut callable_return_types: BTreeMap<String, String> = BTreeMap::new();
        if let Some(sigs) = dataset
            .pointer("/public-api/signatures")
            .and_then(Value::as_array)
        {
            for sig in sigs {
                let Some(eid) = sig.get("entity").and_then(Value::as_str) else {
                    continue;
                };
                let default_ctxs = entities
                    .get(eid)
                    .map(|e| &e.contexts)
                    .unwrap_or(&all_contexts);
                if !fact_contexts(sig, default_ctxs).contains(bound_context) {
                    continue;
                }
                if let Some(ty) = sig.get("type").and_then(extract_single_type_entity_ref) {
                    entity_value_types.insert(eid.to_owned(), ty);
                }
                if let Some(ret) = sig.get("returns").and_then(extract_single_type_entity_ref) {
                    callable_return_types.insert(eid.to_owned(), ret);
                }
                if let Some(params) = sig.get("parameters").and_then(Value::as_array) {
                    for p in params {
                        let Some(pname) = p.get("name").and_then(Value::as_str) else {
                            continue;
                        };
                        let Some(pty) = p.get("type").and_then(extract_single_type_entity_ref)
                        else {
                            continue;
                        };
                        for ent in entities.values() {
                            if ent.contexts.contains(bound_context)
                                && ent.kind == "parameter"
                                && ent.parent.as_deref() == Some(eid)
                                && ent.name.as_deref() == Some(pname)
                            {
                                entity_value_types.insert(ent.id.clone(), pty.clone());
                            }
                        }
                    }
                }
            }
        }
        // Also extract parameter/variable/field static types from co-located `type`
        // references on the entity's declaration line when unique.
        for entity in arr(dataset, "entities") {
            let Some(eid) = entity.get("id").and_then(Value::as_str) else {
                continue;
            };
            if entity_value_types.contains_key(eid) {
                continue;
            }
            let Some(info) = entities.get(eid) else {
                continue;
            };
            if !info.contexts.contains(bound_context)
                || !matches!(
                    info.kind.as_str(),
                    "parameter" | "variable" | "field" | "property" | "constant"
                )
            {
                continue;
            }
            let Some(def_site) = arr(entity, "definitions")
                .first()
                .and_then(|d| d.get("at"))
                .and_then(Locator::from_value)
                .map(|l| Site::from_locator(&l))
            else {
                continue;
            };
            let same_line_types: BTreeSet<&str> = context_refs
                .iter()
                .filter(|r| {
                    r.role == "type"
                        && r.site.path == def_site.path
                        && r.site.start_line == def_site.start_line
                        && (r.from == eid || Some(r.from.as_str()) == info.parent.as_deref())
                })
                .filter_map(|r| r.target.as_deref())
                .filter(|t| entities.get(*t).is_some_and(|e| e.kind == "type"))
                .collect();
            if same_line_types.len() == 1 {
                if let Some(&ty) = same_line_types.iter().next() {
                    entity_value_types.insert(eid.to_owned(), ty.to_owned());
                }
            }
        }

        let mut constructors_by_parent: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for ent in entities.values() {
            if !ent.contexts.contains(bound_context) {
                continue;
            }
            if ent.language_kind.as_deref() == Some("constructor") {
                if let Some(parent) = &ent.parent {
                    constructors_by_parent
                        .entry(parent.clone())
                        .or_default()
                        .insert(ent.id.clone());
                }
            }
        }

        let mut doc_sources = BTreeMap::new();
        if let Some(project_files) = files {
            let paths: BTreeSet<&str> = context_refs.iter().map(|r| r.site.path.as_str()).collect();
            for path in paths {
                if let Ok(Some(bytes)) = project_files.read(path) {
                    if let Ok(src) = SourceText::decode(&bytes) {
                        doc_sources.insert(path.to_owned(), src);
                    }
                }
            }
        }

        Ok(Self {
            project,
            language,
            all_contexts,
            doc_sha256,
            doc_origins,
            units,
            entities,
            externals,
            public_api_entities,
            profile_unstated_slots,
            overrides_by_target,
            subtypes_by_target,
            constructors_by_parent,
            context_refs,
            entity_value_types,
            callable_return_types,
            doc_sources,
        })
    }

    fn api_boundary_for_entity(&self, entity_id: &str) -> String {
        if self.public_api_entities.contains(entity_id) {
            "public-api".to_owned()
        } else {
            "non-public-api".to_owned()
        }
    }

    fn resolve_unit(&self, key: &UnitKeyObs) -> Option<String> {
        match key {
            UnitKeyObs::Id(id) => self.units.contains_key(id).then(|| id.clone()),
            UnitKeyObs::Members(members) => {
                if members.is_empty() {
                    return None;
                }
                let matches: Vec<&str> = self
                    .units
                    .values()
                    .filter(|u| {
                        members
                            .iter()
                            .all(|(k, v)| u.key_members.get(k).is_some_and(|uv| uv == v))
                    })
                    .map(|u| u.id.as_str())
                    .collect();
                (matches.len() == 1).then(|| matches[0].to_owned())
            }
        }
    }

    fn resolve_entity(&self, key: &EntityKeyObs, context: &str) -> Option<String> {
        self.resolve_entity_inner(key, context, true)
    }

    fn resolve_entity_ignoring_kind(&self, key: &EntityKeyObs, context: &str) -> Option<String> {
        self.resolve_entity_inner(key, context, false)
    }

    fn resolve_entity_inner(
        &self,
        key: &EntityKeyObs,
        context: &str,
        match_kind: bool,
    ) -> Option<String> {
        match key {
            EntityKeyObs::Id { id } => {
                if let Some(e) = self.entities.get(id) {
                    if e.contexts.contains(context) {
                        return Some(id.clone());
                    }
                }
                if self.externals.contains_key(id) {
                    return Some(id.clone());
                }
                None
            }
            EntityKeyObs::Project { unit, path, kind } => {
                let unit_id = if unit.is_empty() {
                    None
                } else {
                    Some(self.resolve_unit(&UnitKeyObs::Members(unit.clone()))?)
                };
                let matches: Vec<&str> = self
                    .entities
                    .values()
                    .filter(|e| e.contexts.contains(context))
                    .filter(|e| unit_id.as_deref().is_none_or(|u| e.unit == u))
                    .filter(|e| e.path == *path)
                    .filter(|e| !match_kind || kind.as_deref().is_none_or(|k| e.kind == k))
                    .map(|e| e.id.as_str())
                    .collect();
                (matches.len() == 1).then(|| matches[0].to_owned())
            }
            EntityKeyObs::External {
                distribution,
                version,
                path,
                kind,
            } => {
                let exact: Vec<&str> = self
                    .externals
                    .values()
                    .filter(|e| e.distribution == *distribution && e.path == *path)
                    .filter(|e| {
                        version
                            .as_deref()
                            .is_none_or(|v| e.version.as_deref() == Some(v))
                    })
                    .filter(|e| !match_kind || kind.as_deref().is_none_or(|k| e.kind == k))
                    .map(|e| e.id.as_str())
                    .collect();
                if exact.len() == 1 {
                    return Some(exact[0].to_owned());
                }
                // Model rule: dataset omits `version` when only one version of a
                // distribution is resolved. Normalize a versioned adapter observation
                // against a sole unversioned external for that distribution+path.
                if version.is_some() && exact.is_empty() {
                    let same_dist_path: Vec<&ExternalInfo> = self
                        .externals
                        .values()
                        .filter(|e| e.distribution == *distribution && e.path == *path)
                        .filter(|e| !match_kind || kind.as_deref().is_none_or(|k| e.kind == k))
                        .collect();
                    if same_dist_path.len() == 1 && same_dist_path[0].version.is_none() {
                        return Some(same_dist_path[0].id.clone());
                    }
                }
                None
            }
        }
    }

    /// Resolves the concrete receiver type entity that owns an overriding
    /// implementation item (either its direct `type` parent, or the `for <Type>`
    /// receiver of its enclosing Rust `trait-impl` `extension` entity).
    fn receiver_type_of_override(
        &self,
        override_entity: &str,
        expected_target: &str,
    ) -> Option<String> {
        let ent = self.entities.get(override_entity)?;
        let parent_id = ent.parent.as_deref()?;
        let parent = self.entities.get(parent_id)?;
        if parent.kind == "type" {
            return Some(parent.id.clone());
        }
        if parent.kind == "extension" {
            // Rust `impl <Trait> for <Type>#<n>`: match the `<Type>` path suffix.
            if let Some((_, rhs)) = parent.path.rsplit_once(" for ") {
                let type_path = rhs.split('#').next().unwrap_or(rhs).trim();
                let matches: Vec<&str> = self
                    .entities
                    .values()
                    .filter(|e| e.kind == "type" && e.path == type_path)
                    .map(|e| e.id.as_str())
                    .collect();
                if matches.len() == 1 {
                    return Some(matches[0].to_owned());
                }
            }
            // Fallback: unique non-trait `type` reference owned by the `impl` block
            // that implements the expected target's parent trait.
            let trait_owner = self
                .entities
                .get(expected_target)
                .and_then(|e| e.parent.as_deref());
            let impl_types: BTreeSet<&str> = self
                .context_refs
                .iter()
                .filter(|r| r.from == parent.id && r.role == "type")
                .filter_map(|r| r.target.as_deref())
                .filter(|&t| {
                    Some(t) != trait_owner && self.entities.get(t).is_some_and(|e| e.kind == "type")
                })
                .collect();
            if impl_types.len() == 1 {
                return impl_types.into_iter().next().map(str::to_owned);
            }
        }
        None
    }

    /// Resolves the concrete receiver type evidenced by a single reference.
    fn ref_receiver_type(&self, r: &ContextRefInfo) -> Option<String> {
        let target = r.target.as_deref()?;
        match r.role.as_str() {
            "construct" => self.entities.get(target).and_then(|e| {
                if e.kind == "type" {
                    Some(e.id.clone())
                } else if e.language_kind.as_deref() == Some("constructor") {
                    e.parent
                        .as_deref()
                        .and_then(|p| self.entities.get(p))
                        .filter(|p| p.kind == "type")
                        .map(|p| p.id.clone())
                } else {
                    None
                }
            }),
            "qualifier" | "type" => self
                .entities
                .get(target)
                .filter(|e| e.kind == "type")
                .map(|e| e.id.clone()),
            "read" | "read-write" => self.entity_value_types.get(target).cloned(),
            "call" => self.callable_return_types.get(target).cloned(),
            _ => None,
        }
    }

    /// Determines the single unambiguously evidenced concrete receiver type at
    /// `call_site` (in `from`) for a call to `expected_target`, or `None` if
    /// receiver selection is absent or ambiguous.
    fn evidenced_receiver_type(
        &self,
        call_site: &Site,
        from: &str,
        expected_target: &str,
    ) -> Option<String> {
        // Tier 1a: when document source is available, parse the receiver expression
        // immediately before `call_site` with balanced delimiters (`()`, `{}`, `<>`)
        // so nested calls like `new A(new B()).f()` and `new A(42).f()` resolve to
        // `A`, explicit casts like `((T)new A(new B())).f()` resolve to the cast
        // type `T`, and separate statements like `new A(); b.f()` resolve to `b`.
        if let Some(src) = self.doc_sources.get(&call_site.path) {
            match find_source_receiver(src, call_site, self.language == "rust") {
                SourceReceiver::ExplicitType(sl, sc, el, ec) => {
                    return self
                        .context_refs
                        .iter()
                        .find(|r| {
                            r.from == from
                                && r.site.path == call_site.path
                                && r.site.start_line == sl
                                && r.site.start_col == sc
                                && r.site.end_line == el
                                && r.site.end_col == ec
                        })
                        .and_then(|r| self.ref_receiver_type(r));
                }
                SourceReceiver::ExprHead(sl, sc, el, ec) => {
                    if let Some(recv_ref) = self.context_refs.iter().find(|r| {
                        r.from == from
                            && r.site.path == call_site.path
                            && r.site.start_line == sl
                            && r.site.start_col == sc
                            && r.site.end_line == el
                            && r.site.end_col == ec
                    }) {
                        return self.ref_receiver_type(recv_ref);
                    }
                }
                SourceReceiver::Opaque => return None,
                SourceReceiver::None => {}
            }
        } else {
            // Tier 1b (no source text available): accept only strictly un-nestable
            // directly attached receiver expressions whose column gap cannot hide
            // an intervening argument list or separate statement:
            // - `a.f` (`read`/`read-write`, gap == 1 for `.`)
            // - `A::f` / `A.f` (`qualifier`, gap == 1 for `.` or 2 for `::`)
            // - `make().f` (`call`, gap == 3 for `().`)
            // - Rust unit struct `A.f` (`construct`, gap == 1 for `.`)
            // - C# parameterless `new A().f` / `new A{}.f` (`construct`, gap == 3;
            //   nested `new A(new B()).f()` has gap 4 `()).` and requires source).
            let same_line_preceding = self
                .context_refs
                .iter()
                .filter(|r| {
                    r.from == from
                        && r.site.path == call_site.path
                        && r.site.start_line == call_site.start_line
                        && r.site.end_col < call_site.start_col
                })
                .max_by_key(|r| r.site.end_col);
            if let Some(prev) = same_line_preceding {
                let gap = call_site.start_col.saturating_sub(prev.site.end_col);
                let directly_attached = match prev.role.as_str() {
                    "read" | "read-write" => gap == 1,
                    "qualifier" => gap == 1 || gap == 2,
                    "call" => gap == 3,
                    "construct" if self.language == "rust" => gap == 1,
                    "construct" if self.language == "csharp" => gap == 3,
                    _ => false,
                };
                if directly_attached {
                    return self.ref_receiver_type(prev);
                }
            }
        }

        // Tier 2: when no directly attached receiver expression sits immediately
        // before `call_site`, accept a unique prior subtype/implementor referenced
        // in `from` strictly before `call_site` (e.g. `let c = Circle { .. }; c.area()`).
        // If the trait/base type itself or multiple candidate types appear in `from`
        // (such as `let b = B; let _ = A; b.f();`), the receiver is ambiguous and
        // remains uncredited.
        let expected_owner = self
            .entities
            .get(expected_target)
            .and_then(|e| e.parent.as_deref());
        let mut candidate_types: BTreeSet<String> = BTreeSet::new();
        for r in &self.context_refs {
            if r.from != from || r.site.path != call_site.path {
                continue;
            }
            if (r.site.start_line, r.site.start_col) >= (call_site.start_line, call_site.start_col)
            {
                continue;
            }
            let Some(ty) = self.ref_receiver_type(r) else {
                continue;
            };
            let is_relevant = Some(ty.as_str()) == expected_owner
                || expected_owner.is_some_and(|owner| {
                    self.subtypes_by_target
                        .get(owner)
                        .is_some_and(|subs| subs.contains(&ty))
                })
                || self
                    .overrides_by_target
                    .get(expected_target)
                    .is_some_and(|ovs| {
                        ovs.iter().any(|ov| {
                            self.receiver_type_of_override(ov, expected_target)
                                .as_deref()
                                == Some(ty.as_str())
                        })
                    });
            if is_relevant {
                candidate_types.insert(ty);
            }
        }
        if candidate_types.len() == 1 {
            let only = candidate_types.into_iter().next()?;
            if Some(only.as_str()) != expected_owner {
                return Some(only);
            }
        }
        None
    }

    /// Evaluates profile-declared target equivalence rules.
    fn is_equivalent_target(
        &self,
        call_site: &Site,
        from: &str,
        fact_role: &str,
        expected_target: &str,
        observed_target: &str,
    ) -> bool {
        match self.language.as_str() {
            "typescript" => {
                // `typescript:constructor-for-class`: construct targeting class C
                // accepts C's constructor entity.
                fact_role == "construct"
                    && self
                        .constructors_by_parent
                        .get(expected_target)
                        .is_some_and(|ctors| ctors.contains(observed_target))
            }
            "dart" => {
                // `dart:class-for-unnamed-constructor`: construct targeting unnamed
                // `.new` constructor accepts its enclosing class.
                fact_role == "construct"
                    && self.entities.get(expected_target).is_some_and(|e| {
                        e.language_kind.as_deref() == Some("constructor")
                            && e.parent.as_deref() == Some(observed_target)
                            && (e.name.is_none() || e.name.as_deref() == Some("new"))
                            && (e.path.ends_with(".new") || e.path.ends_with("::new"))
                    })
            }
            "csharp" => {
                // `csharp:type-for-constructor`: construct/attribute targeting constructor
                // accepts the constructed type.
                let ctor_equiv = matches!(fact_role, "construct" | "attribute" | "annotation")
                    && self.entities.get(expected_target).is_some_and(|e| {
                        e.language_kind.as_deref() == Some("constructor")
                            && e.parent.as_deref() == Some(observed_target)
                    });
                // `csharp:override-for-virtual`: call/read/write targeting virtual member
                // accepts the override in the receiver's static type when evidenced.
                let override_equiv = matches!(fact_role, "call" | "read" | "write" | "read-write")
                    && self
                        .overrides_by_target
                        .get(expected_target)
                        .is_some_and(|ovs| ovs.contains(observed_target))
                    && self
                        .evidenced_receiver_type(call_site, from, expected_target)
                        .is_some_and(|recv| {
                            self.receiver_type_of_override(observed_target, expected_target)
                                .as_deref()
                                == Some(recv.as_str())
                        });
                ctor_equiv || override_equiv
            }
            "rust" => {
                // `rust:impl-item-for-trait-call`: call targeting trait item accepts
                // the receiver-selected implementation item when evidenced.
                fact_role == "call"
                    && self
                        .overrides_by_target
                        .get(expected_target)
                        .is_some_and(|ovs| ovs.contains(observed_target))
                    && self
                        .evidenced_receiver_type(call_site, from, expected_target)
                        .is_some_and(|recv| {
                            self.receiver_type_of_override(observed_target, expected_target)
                                .as_deref()
                                == Some(recv.as_str())
                        })
            }
            _ => false,
        }
    }

    /// Resolves an entity key in any context other than `bound_context`, returning
    /// all distinct entity ids it resolves to.
    fn resolve_in_other_contexts(
        &self,
        key: &EntityKeyObs,
        bound_context: &str,
    ) -> BTreeSet<String> {
        let mut ids = BTreeSet::new();
        for c in &self.all_contexts {
            if c.as_str() == bound_context {
                continue;
            }
            if let Some(id) = self.resolve_entity(key, c) {
                ids.insert(id);
            }
        }
        ids
    }

    /// Checks whether an entity key resolves in some context other than `bound_context`.
    fn exists_in_other_context(&self, key: &EntityKeyObs, bound_context: &str) -> bool {
        !self
            .resolve_in_other_contexts(key, bound_context)
            .is_empty()
    }
}

/// Evaluates `observations` against `dataset` for `observations.context`.
pub fn evaluate(dataset: &Value, observations: &ObservationSet) -> Result<EvaluationReport> {
    evaluate_with_files(dataset, observations, None)
}

/// Evaluates `observations` against `dataset` for `observations.context`,
/// optionally reading project source files for source-backed receiver checks.
pub fn evaluate_with_files(
    dataset: &Value,
    observations: &ObservationSet,
    files: Option<&dyn ProjectFiles>,
) -> Result<EvaluationReport> {
    let idx = DatasetIndex::build(dataset, &observations.context, files)?;
    let ctx = observations.context.as_str();
    let caps = &observations.capabilities;

    // 1. Detect stale documents first.
    let mut stale_docs = BTreeSet::new();
    for obs in &observations.observations {
        if let Observation::Document {
            path,
            sha256: Some(obs_sha),
        } = obs
        {
            if let Some(expected_sha) = idx.doc_sha256.get(path) {
                if expected_sha != obs_sha {
                    stale_docs.insert(path.clone());
                }
            }
        }
    }

    let mut rec = Recorder::new(idx.project.clone(), ctx.to_owned());

    eval_memberships(
        dataset,
        &idx,
        ctx,
        caps,
        &observations.observations,
        &stale_docs,
        &mut rec,
    );
    eval_definitions(
        dataset,
        &idx,
        ctx,
        caps,
        &observations.observations,
        &stale_docs,
        &mut rec,
    );
    eval_references(
        dataset,
        &idx,
        ctx,
        caps,
        &observations.observations,
        &stale_docs,
        &mut rec,
    );
    eval_relations(
        dataset,
        &idx,
        ctx,
        caps,
        &observations.observations,
        &stale_docs,
        &mut rec,
    );
    eval_declared_visibility(
        dataset,
        &idx,
        ctx,
        caps,
        &observations.observations,
        &mut rec,
    );
    eval_effective_visibility(
        dataset,
        &idx,
        ctx,
        caps,
        &observations.observations,
        &mut rec,
    );
    eval_public_api_members(
        dataset,
        &idx,
        ctx,
        caps,
        &observations.observations,
        &mut rec,
    );
    eval_signatures(
        dataset,
        &idx,
        ctx,
        caps,
        &observations.observations,
        &stale_docs,
        &mut rec,
    );
    eval_extensions(
        dataset,
        &idx,
        ctx,
        caps,
        &observations.observations,
        &stale_docs,
        &mut rec,
    );

    Ok(rec.finish(
        idx.language,
        observations.adapter.clone(),
        stale_docs.into_iter().collect(),
    ))
}

// ---------------------------------------------------------------------------
// Per-form 3-pass evaluation
// ---------------------------------------------------------------------------

fn eval_memberships(
    dataset: &Value,
    idx: &DatasetIndex,
    ctx: &str,
    caps: &AdapterCapabilities,
    observations: &[Observation],
    stale_docs: &BTreeSet<String>,
    rec: &mut Recorder,
) {
    struct Fact {
        path: String,
        unit: String,
        meta: UnitMeta,
        paired: bool,
    }
    let mut facts = Vec::new();
    let mut other_ctx_facts: BTreeSet<(String, String)> = BTreeSet::new();
    for doc in arr(dataset, "documents") {
        if doc.get("disposition").and_then(Value::as_str) != Some("indexed") {
            continue;
        }
        let Some(path) = doc.get("path").and_then(Value::as_str) else {
            continue;
        };
        let origin = doc
            .get("origin")
            .and_then(Value::as_str)
            .unwrap_or("source")
            .to_owned();
        for member in arr(doc, "members") {
            let Some(unit) = member.get("unit").and_then(Value::as_str) else {
                continue;
            };
            let default_ctxs = idx
                .units
                .get(unit)
                .map(|u| &u.contexts)
                .unwrap_or(&idx.all_contexts);
            let ctxs = fact_contexts(member, default_ctxs);
            if ctxs.contains(ctx) {
                let meta = UnitMeta {
                    form: ObservationForm::Membership,
                    role: None,
                    disposition: None,
                    origin: Some(origin.clone()),
                    basis: None,
                    api_boundary: "non-public-api".to_owned(),
                    slot_class: None,
                };
                if stale_docs.contains(path) {
                    rec.record(
                        Category::Stale,
                        &meta,
                        format!("{path}@{unit}"),
                        Some("stale-document".to_owned()),
                        Some(unit.to_owned()),
                        None,
                    );
                } else {
                    facts.push(Fact {
                        path: path.to_owned(),
                        unit: unit.to_owned(),
                        meta,
                        paired: false,
                    });
                }
            } else {
                other_ctx_facts.insert((path.to_owned(), unit.to_owned()));
            }
        }
    }

    let mut obs_list: Vec<(String, UnitKeyObs, Option<String>)> = observations
        .iter()
        .filter_map(|o| match o {
            Observation::Membership { path, unit } => {
                Some((path.clone(), unit.clone(), idx.resolve_unit(unit)))
            }
            _ => None,
        })
        .collect();
    obs_list.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.display_key().cmp(&b.1.display_key()))
    });

    let mut matched_exact: BTreeSet<(String, String)> = BTreeSet::new();
    let mut obs_done = vec![false; obs_list.len()];

    // Stale observations first
    for (i, (path, unit_obs, _)) in obs_list.iter().enumerate() {
        if stale_docs.contains(path) {
            obs_done[i] = true;
            let meta = UnitMeta {
                form: ObservationForm::Membership,
                role: None,
                disposition: None,
                origin: idx.doc_origins.get(path).cloned(),
                basis: None,
                api_boundary: "non-public-api".to_owned(),
                slot_class: None,
            };
            rec.record(
                Category::Stale,
                &meta,
                format!("{path}@{}", unit_obs.display_key()),
                Some("stale-document".to_owned()),
                None,
                Some(unit_obs.display_key()),
            );
        }
    }

    // Keep unsupported membership facts out of pairing (preserving stale precedence).
    if !caps.supports_form(ObservationForm::Membership) {
        for f in &mut facts {
            f.paired = true;
            rec.record(
                Category::Unsupported,
                &f.meta,
                format!("{}@{}", f.path, f.unit),
                None,
                Some(f.unit.clone()),
                None,
            );
        }
    }

    // Pass 1: exact
    for (i, (path, _, resolved_unit)) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let Some(unit) = resolved_unit else {
            continue;
        };
        if let Some(f) = facts
            .iter_mut()
            .find(|f| !f.paired && f.path == *path && f.unit == *unit)
        {
            f.paired = true;
            obs_done[i] = true;
            matched_exact.insert((path.clone(), unit.clone()));
            rec.record(
                Category::Matched,
                &f.meta,
                format!("{path}@{unit}"),
                None,
                None,
                None,
            );
        }
    }

    // Duplicate check
    for (i, (path, unit_obs, resolved_unit)) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        if let Some(unit) = resolved_unit {
            if matched_exact.contains(&(path.clone(), unit.clone())) {
                obs_done[i] = true;
                let meta = UnitMeta {
                    form: ObservationForm::Membership,
                    role: None,
                    disposition: None,
                    origin: idx.doc_origins.get(path).cloned(),
                    basis: None,
                    api_boundary: "non-public-api".to_owned(),
                    slot_class: None,
                };
                rec.record(
                    Category::Duplicate,
                    &meta,
                    format!("{path}@{unit}"),
                    None,
                    None,
                    Some(unit_obs.display_key()),
                );
            }
        }
    }

    // Pass 2: key pass (pairing key: path; compared: unit -> wrong-value)
    for (i, (path, unit_obs, resolved_unit)) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let candidates: Vec<usize> = facts
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.paired && f.path == *path)
            .map(|(fi, _)| fi)
            .collect();
        if candidates.len() == 1 {
            let fi = candidates[0];
            facts[fi].paired = true;
            obs_done[i] = true;
            let obs_str = resolved_unit
                .clone()
                .unwrap_or_else(|| unit_obs.display_key());
            rec.record(
                Category::WrongValue,
                &facts[fi].meta,
                path.clone(),
                None,
                Some(facts[fi].unit.clone()),
                Some(obs_str),
            );
        }
    }

    // Pass 3: remainder (unsupported facts were already recorded before Pass 1)
    for f in &facts {
        if !f.paired {
            rec.record(
                Category::Missing,
                &f.meta,
                format!("{}@{}", f.path, f.unit),
                None,
                Some(f.unit.clone()),
                None,
            );
        }
    }
    for (i, (path, unit_obs, resolved_unit)) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let reason = resolved_unit
            .as_ref()
            .filter(|u| other_ctx_facts.contains(&(path.clone(), (*u).clone())))
            .map(|_| "context-mismatch".to_owned());
        let meta = UnitMeta {
            form: ObservationForm::Membership,
            role: None,
            disposition: None,
            origin: idx.doc_origins.get(path).cloned(),
            basis: None,
            api_boundary: "non-public-api".to_owned(),
            slot_class: None,
        };
        rec.record(
            Category::Unexpected,
            &meta,
            format!("{path}@{}", unit_obs.display_key()),
            reason,
            None,
            Some(unit_obs.display_key()),
        );
    }
}

fn eval_definitions(
    dataset: &Value,
    idx: &DatasetIndex,
    ctx: &str,
    caps: &AdapterCapabilities,
    observations: &[Observation],
    stale_docs: &BTreeSet<String>,
    rec: &mut Recorder,
) {
    struct Fact {
        entity_id: String,
        kind: String,
        site: Option<Site>,
        meta: UnitMeta,
        paired: bool,
    }

    let mut facts = Vec::new();
    let mut other_ctx_sites: BTreeSet<(String, Option<SiteSpan>)> = BTreeSet::new();
    let mut entities_per_site: BTreeMap<SiteSpan, BTreeSet<String>> = BTreeMap::new();

    for entity in arr(dataset, "entities") {
        let Some(eid) = entity.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(info) = idx.entities.get(eid) else {
            continue;
        };
        let in_ctx = info.contexts.contains(ctx);
        let defs = arr(entity, "definitions");
        let mut sites: Vec<Option<Site>> = Vec::new();
        for def in defs {
            let def_ctxs = fact_contexts(def, &info.contexts);
            if let Some(loc) = def.get("at").and_then(Locator::from_value) {
                let s = Site::from_locator(&loc);
                if def_ctxs.contains(ctx) {
                    sites.push(Some(s));
                } else {
                    other_ctx_sites.insert((eid.to_owned(), Some(span_owned(&s))));
                }
            }
        }
        if sites.is_empty() && in_ctx {
            if let Some(loc) = entity.get("anchor").and_then(Locator::from_value) {
                sites.push(Some(Site::from_locator(&loc)));
            } else if defs.is_empty() {
                sites.push(None);
            }
        } else if !in_ctx && defs.is_empty() {
            other_ctx_sites.insert((eid.to_owned(), None));
        }

        if !in_ctx {
            continue;
        }
        for site in sites {
            if let Some(s) = &site {
                entities_per_site
                    .entry(span_owned(s))
                    .or_default()
                    .insert(eid.to_owned());
            }
            let meta = UnitMeta {
                form: ObservationForm::Definition,
                role: None,
                disposition: None,
                origin: Some(info.origin.clone()),
                basis: None,
                api_boundary: idx.api_boundary_for_entity(eid),
                slot_class: None,
            };
            let key = match &site {
                Some(s) => format!("{eid}@{}", s.display_compact()),
                None => eid.to_owned(),
            };
            if site.as_ref().is_some_and(|s| stale_docs.contains(&s.path)) {
                rec.record(
                    Category::Stale,
                    &meta,
                    key,
                    Some("stale-document".to_owned()),
                    Some(eid.to_owned()),
                    None,
                );
            } else {
                facts.push(Fact {
                    entity_id: eid.to_owned(),
                    kind: info.kind.clone(),
                    site,
                    meta,
                    paired: false,
                });
            }
        }
    }

    struct DefObs {
        at: Option<Site>,
        entity: EntityKeyObs,
        out_of_profile: bool,
        resolved: Option<String>,
        obs_kind: Option<String>,
    }

    let mut obs_list: Vec<DefObs> = observations
        .iter()
        .filter_map(|o| match o {
            Observation::Definition {
                at,
                entity,
                out_of_profile,
            } => {
                let resolved = idx.resolve_entity(entity, ctx);
                let obs_kind = match entity {
                    EntityKeyObs::Project { kind, .. } | EntityKeyObs::External { kind, .. } => {
                        kind.clone()
                    }
                    EntityKeyObs::Id { .. } => None,
                };
                Some(DefObs {
                    at: at.clone(),
                    entity: entity.clone(),
                    out_of_profile: *out_of_profile,
                    resolved,
                    obs_kind,
                })
            }
            _ => None,
        })
        .collect();
    obs_list.sort_by(|a, b| {
        a.at.as_ref()
            .map(span_owned)
            .cmp(&b.at.as_ref().map(span_owned))
            .then_with(|| a.entity.display_key().cmp(&b.entity.display_key()))
    });

    let mut matched_exact: BTreeSet<(Option<SiteSpan>, String)> = BTreeSet::new();
    let mut obs_done = vec![false; obs_list.len()];

    // Stale observations
    for (i, obs) in obs_list.iter().enumerate() {
        if obs
            .at
            .as_ref()
            .is_some_and(|s| stale_docs.contains(&s.path))
        {
            obs_done[i] = true;
            let meta = UnitMeta {
                form: ObservationForm::Definition,
                role: None,
                disposition: None,
                origin: None,
                basis: None,
                api_boundary: "non-public-api".to_owned(),
                slot_class: None,
            };
            rec.record(
                Category::Stale,
                &meta,
                format!(
                    "{}@{}",
                    obs.entity.display_key(),
                    obs.at
                        .as_ref()
                        .map_or_else(String::new, Site::display_compact)
                ),
                Some("stale-document".to_owned()),
                None,
                Some(obs.entity.display_key()),
            );
        }
    }

    // Keep unsupported definition facts out of pairing (preserving stale precedence).
    if !caps.supports_form(ObservationForm::Definition) {
        for f in &mut facts {
            f.paired = true;
            let key = match &f.site {
                Some(s) => format!("{}@{}", f.entity_id, s.display_compact()),
                None => f.entity_id.clone(),
            };
            rec.record(
                Category::Unsupported,
                &f.meta,
                key,
                None,
                Some(f.entity_id.clone()),
                None,
            );
        }
    }

    let def_allows_quote_span = |f: &Fact| -> bool {
        idx.language == "typescript"
            && idx
                .entities
                .get(&f.entity_id)
                .is_some_and(|e| e.kind == "module" && e.path.starts_with("ambient:"))
    };

    // Pass 1: exact (prefer literal span match, then approved alternate span e.g. r#name / @name / ambient quotes)
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] || obs.out_of_profile {
            continue;
        }
        let Some(resolved) = &obs.resolved else {
            continue;
        };
        let obs_span = obs.at.as_ref().map(span_owned);
        let found = facts
            .iter()
            .position(|f| {
                !f.paired
                    && f.entity_id == *resolved
                    && f.site.as_ref().map(span_owned) == obs_span
                    && obs.obs_kind.as_deref().is_none_or(|k| k == f.kind)
            })
            .map(|fi| (fi, false))
            .or_else(|| {
                let obs_site = obs.at.as_ref()?;
                facts
                    .iter()
                    .position(|f| {
                        !f.paired
                            && f.entity_id == *resolved
                            && f.site.as_ref().is_some_and(|fs| {
                                sites_match_with_alt_span(
                                    &idx.language,
                                    fs,
                                    obs_site,
                                    def_allows_quote_span(f),
                                )
                                .0
                            })
                            && obs.obs_kind.as_deref().is_none_or(|k| k == f.kind)
                    })
                    .map(|fi| (fi, true))
            });
        if let Some((fi, is_equiv)) = found {
            let f = &mut facts[fi];
            f.paired = true;
            obs_done[i] = true;
            matched_exact.insert((f.site.as_ref().map(span_owned), resolved.clone()));
            matched_exact.insert((obs_span, resolved.clone()));
            let key = match &f.site {
                Some(s) => format!("{}@{}", f.entity_id, s.display_compact()),
                None => f.entity_id.clone(),
            };
            rec.record(Category::Matched, &f.meta, key, None, None, None);
            if is_equiv {
                rec.record_equivalent(&f.meta);
            }
        }
    }

    // Duplicates
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] || obs.out_of_profile {
            continue;
        }
        if let Some(resolved) = &obs.resolved {
            let obs_span = obs.at.as_ref().map(span_owned);
            if matched_exact.contains(&(obs_span, resolved.clone())) {
                obs_done[i] = true;
                let meta = UnitMeta {
                    form: ObservationForm::Definition,
                    role: None,
                    disposition: None,
                    origin: idx.entities.get(resolved).map(|e| e.origin.clone()),
                    basis: None,
                    api_boundary: idx.api_boundary_for_entity(resolved),
                    slot_class: None,
                };
                rec.record(
                    Category::Duplicate,
                    &meta,
                    format!(
                        "{resolved}@{}",
                        obs.at
                            .as_ref()
                            .map_or_else(String::new, Site::display_compact)
                    ),
                    None,
                    None,
                    Some(obs.entity.display_key()),
                );
            }
        }
    }

    // Pass 2: key pass + conflated check
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] || obs.out_of_profile {
            continue;
        }
        if let Some(site) = &obs.at {
            let sp = span_owned(site);
            // Conflated check: site defines several entities in this context and
            // observation's key resolves to none of them.
            if let Some(site_entities) = entities_per_site.get(&sp) {
                if site_entities.len() > 1
                    && obs
                        .resolved
                        .as_ref()
                        .is_none_or(|r| !site_entities.contains(r))
                {
                    obs_done[i] = true;
                    let meta = UnitMeta {
                        form: ObservationForm::Definition,
                        role: None,
                        disposition: None,
                        origin: idx.doc_origins.get(&site.path).cloned(),
                        basis: None,
                        api_boundary: "non-public-api".to_owned(),
                        slot_class: None,
                    };
                    rec.record(
                        Category::WrongTarget,
                        &meta,
                        site.display_compact(),
                        Some("conflated".to_owned()),
                        Some(site_entities.iter().cloned().collect::<Vec<_>>().join(",")),
                        Some(obs.entity.display_key()),
                    );
                    continue;
                }
            }

            let candidates: Vec<usize> = facts
                .iter()
                .enumerate()
                .filter(|(_, f)| {
                    !f.paired
                        && f.site.as_ref().is_some_and(|fs| {
                            sites_match_with_alt_span(
                                &idx.language,
                                fs,
                                site,
                                def_allows_quote_span(f),
                            )
                            .0
                        })
                })
                .map(|(fi, _)| fi)
                .collect();
            if candidates.len() == 1 {
                let fi = candidates[0];
                facts[fi].paired = true;
                obs_done[i] = true;
                let resolved_no_kind = obs
                    .resolved
                    .clone()
                    .or_else(|| idx.resolve_entity_ignoring_kind(&obs.entity, ctx));
                let (cat, reason) =
                    if resolved_no_kind.as_deref() == Some(facts[fi].entity_id.as_str()) {
                        (Category::WrongValue, Some("wrong-kind".to_owned()))
                    } else {
                        (Category::WrongTarget, None)
                    };
                rec.record(
                    cat,
                    &facts[fi].meta,
                    site.display_compact(),
                    reason,
                    Some(facts[fi].entity_id.clone()),
                    Some(obs.entity.display_key()),
                );
            }
        } else {
            // Site-less definition key pass: pair by entity key ignoring `kind`,
            // retaining uniqueness checks so kind-only mismatches score `wrong-value`.
            let resolved_no_kind = obs
                .resolved
                .clone()
                .or_else(|| idx.resolve_entity_ignoring_kind(&obs.entity, ctx));
            if let Some(eid) = resolved_no_kind {
                let candidates: Vec<usize> = facts
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| !f.paired && f.site.is_none() && f.entity_id == eid)
                    .map(|(fi, _)| fi)
                    .collect();
                if candidates.len() == 1 {
                    let fi = candidates[0];
                    facts[fi].paired = true;
                    obs_done[i] = true;
                    rec.record(
                        Category::WrongValue,
                        &facts[fi].meta,
                        facts[fi].entity_id.clone(),
                        Some("wrong-kind".to_owned()),
                        Some(facts[fi].kind.clone()),
                        Some(
                            obs.obs_kind
                                .clone()
                                .unwrap_or_else(|| obs.entity.display_key()),
                        ),
                    );
                }
            }
        }
    }

    // Pass 3: remainder (unsupported facts were already recorded before Pass 1)
    for f in &facts {
        if !f.paired {
            let key = match &f.site {
                Some(s) => format!("{}@{}", f.entity_id, s.display_compact()),
                None => f.entity_id.clone(),
            };
            rec.record(
                Category::Missing,
                &f.meta,
                key,
                None,
                Some(f.entity_id.clone()),
                None,
            );
        }
    }

    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let cat = if obs.out_of_profile {
            Category::OutOfProfile
        } else {
            Category::Unexpected
        };
        let reason = if cat == Category::Unexpected {
            let sp = obs.at.as_ref().map(span_owned);
            let other_ids = idx.resolve_in_other_contexts(&obs.entity, ctx);
            let ctx_mismatch = other_ids
                .iter()
                .any(|id| other_ctx_sites.contains(&(id.clone(), sp.clone())))
                || obs
                    .resolved
                    .as_ref()
                    .is_some_and(|id| other_ctx_sites.contains(&(id.clone(), sp)));
            ctx_mismatch.then(|| "context-mismatch".to_owned())
        } else {
            None
        };
        let meta = UnitMeta {
            form: ObservationForm::Definition,
            role: None,
            disposition: None,
            origin: obs
                .at
                .as_ref()
                .and_then(|s| idx.doc_origins.get(&s.path).cloned()),
            basis: None,
            api_boundary: "non-public-api".to_owned(),
            slot_class: None,
        };
        let key = match &obs.at {
            Some(s) => format!("{}@{}", obs.entity.display_key(), s.display_compact()),
            None => obs.entity.display_key(),
        };
        rec.record(
            cat,
            &meta,
            key,
            reason,
            None,
            Some(obs.entity.display_key()),
        );
    }
}

fn eval_references(
    dataset: &Value,
    idx: &DatasetIndex,
    ctx: &str,
    caps: &AdapterCapabilities,
    observations: &[Observation],
    stale_docs: &BTreeSet<String>,
    rec: &mut Recorder,
) {
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Disp {
        Resolved(String),
        External(String),
        Candidates(BTreeSet<String>),
        Nonexistent,
        Indeterminate,
    }

    struct Fact {
        site: Site,
        from: String,
        role: String,
        disp: Disp,
        meta: UnitMeta,
        paired: bool,
    }

    let mut facts = Vec::new();
    let mut other_ctx_refs: Vec<(SiteSpan, String, String)> = Vec::new();

    for reference in arr(dataset, "references") {
        let Some(loc) = reference.get("at").and_then(Locator::from_value) else {
            continue;
        };
        let site = Site::from_locator(&loc);
        let from = reference
            .get("from")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let role = reference
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("read")
            .to_owned();
        let default_ctxs = idx
            .entities
            .get(&from)
            .map(|e| &e.contexts)
            .unwrap_or(&idx.all_contexts);
        let ctxs = fact_contexts(reference, default_ctxs);
        if !ctxs.contains(ctx) {
            other_ctx_refs.push((span_owned(&site), role, from));
            continue;
        }
        let disp_str = reference
            .get("disposition")
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                if let Some(t) = reference.get("target").and_then(Value::as_str) {
                    if idx.externals.contains_key(t) {
                        "external"
                    } else {
                        "resolved"
                    }
                } else if reference.get("candidates").is_some() {
                    "candidates"
                } else {
                    "resolved"
                }
            })
            .to_owned();

        let disp = match disp_str.as_str() {
            "nonexistent" => Disp::Nonexistent,
            "indeterminate" => Disp::Indeterminate,
            "candidates" => {
                let set = arr(reference, "candidates")
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                Disp::Candidates(set)
            }
            "external" => Disp::External(
                reference
                    .get("target")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            ),
            _ => Disp::Resolved(
                reference
                    .get("target")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            ),
        };

        let api_boundary = match &disp {
            Disp::Resolved(t) if idx.public_api_entities.contains(t) => "public-api".to_owned(),
            _ if idx.public_api_entities.contains(&from) => "public-api".to_owned(),
            _ => "non-public-api".to_owned(),
        };

        let basis = reference
            .get("basis")
            .and_then(Value::as_str)
            .unwrap_or("static")
            .to_owned();

        let meta = UnitMeta {
            form: ObservationForm::Reference,
            role: Some(role.clone()),
            disposition: Some(disp_str),
            origin: idx.doc_origins.get(&site.path).cloned(),
            basis: Some(basis),
            api_boundary,
            slot_class: None,
        };

        if stale_docs.contains(&site.path) {
            rec.record(
                Category::Stale,
                &meta,
                format!("{}({from},{role})", site.display_compact()),
                Some("stale-document".to_owned()),
                None,
                None,
            );
        } else {
            facts.push(Fact {
                site,
                from,
                role,
                disp,
                meta,
                paired: false,
            });
        }
    }

    struct RefObs {
        at: Site,
        target: EntityKeyObs,
        resolved_target: Option<String>,
        role: Option<String>,
        from: Option<EntityKeyObs>,
        resolved_from: Option<String>,
        out_of_profile: bool,
    }

    let mut obs_list: Vec<RefObs> = observations
        .iter()
        .filter_map(|o| match o {
            Observation::Reference {
                at,
                target,
                role,
                from,
                out_of_profile,
            } => Some(RefObs {
                at: at.clone(),
                target: target.clone(),
                resolved_target: idx.resolve_entity(target, ctx),
                role: role.clone(),
                from: from.clone(),
                resolved_from: from.as_ref().and_then(|f| idx.resolve_entity(f, ctx)),
                out_of_profile: *out_of_profile,
            }),
            _ => None,
        })
        .collect();
    obs_list.sort_by(|a, b| {
        span_owned(&a.at)
            .cmp(&span_owned(&b.at))
            .then_with(|| a.target.display_key().cmp(&b.target.display_key()))
            .then_with(|| a.role.cmp(&b.role))
            .then_with(|| {
                a.from
                    .as_ref()
                    .map(EntityKeyObs::display_key)
                    .cmp(&b.from.as_ref().map(EntityKeyObs::display_key))
            })
    });

    type ExactSig = (
        (String, usize, usize, usize, usize),
        String,
        Option<String>,
        Option<String>,
    );
    let mut matched_exact: BTreeSet<ExactSig> = BTreeSet::new();
    let mut obs_done = vec![false; obs_list.len()];

    // Stale observations
    for (i, obs) in obs_list.iter().enumerate() {
        if stale_docs.contains(&obs.at.path) {
            obs_done[i] = true;
            let meta = UnitMeta {
                form: ObservationForm::Reference,
                role: obs.role.clone(),
                disposition: None,
                origin: idx.doc_origins.get(&obs.at.path).cloned(),
                basis: None,
                api_boundary: "non-public-api".to_owned(),
                slot_class: None,
            };
            rec.record(
                Category::Stale,
                &meta,
                obs.at.display_compact(),
                Some("stale-document".to_owned()),
                None,
                Some(obs.target.display_key()),
            );
        }
    }

    // Keep unsupported reference facts out of pairing and disposition credit so
    // undeclared reference forms or roles never earn `matched` (for example from
    // role-less observations or unpaired `nonexistent` facts).
    for f in &mut facts {
        if !caps.supports_reference_role(&f.role) {
            f.paired = true;
            let key = format!("{}({},{})", f.site.display_compact(), f.from, f.role);
            let expected = match &f.disp {
                Disp::Resolved(t) | Disp::External(t) => Some(t.clone()),
                Disp::Candidates(set) => Some(set.iter().cloned().collect::<Vec<_>>().join("|")),
                Disp::Nonexistent => Some("nonexistent".to_owned()),
                Disp::Indeterminate => Some("indeterminate".to_owned()),
            };
            rec.record(Category::Unsupported, &f.meta, key, None, expected, None);
        }
    }

    let target_matches_with_equiv = |f: &Fact, target: &str| -> bool {
        match &f.disp {
            Disp::Resolved(t) | Disp::External(t) => {
                t == target || idx.is_equivalent_target(&f.site, &f.from, &f.role, t, target)
            }
            Disp::Candidates(set) => {
                set.contains(target)
                    || set
                        .iter()
                        .any(|t| idx.is_equivalent_target(&f.site, &f.from, &f.role, t, target))
            }
            Disp::Nonexistent | Disp::Indeterminate => false,
        }
    };

    // Pass 1a: literal exact matches (nonexistent and indeterminate do NOT participate!)
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] || obs.out_of_profile {
            continue;
        }
        let Some(target) = &obs.resolved_target else {
            continue;
        };
        let sp = span_owned(&obs.at);
        if let Some(f) = facts.iter_mut().find(|f| {
            if f.paired || span_owned(&f.site) != sp {
                return false;
            }
            let target_matches = match &f.disp {
                Disp::Resolved(t) | Disp::External(t) => t == target,
                Disp::Candidates(set) => set.contains(target),
                Disp::Nonexistent | Disp::Indeterminate => false,
            };
            if !target_matches {
                return false;
            }
            if let Some(r) = &obs.role {
                if *r != f.role {
                    return false;
                }
            }
            !(obs.from.is_some() && obs.resolved_from.as_deref() != Some(f.from.as_str()))
        }) {
            f.paired = true;
            obs_done[i] = true;
            matched_exact.insert((
                sp,
                target.clone(),
                obs.role.clone(),
                obs.resolved_from.clone(),
            ));
            rec.record(
                Category::Matched,
                &f.meta,
                format!("{}({},{})", f.site.display_compact(), f.from, f.role),
                None,
                None,
                None,
            );
        }
    }

    let ref_allows_quote_span = |f: &Fact| -> bool {
        let role_ok = match idx.language.as_str() {
            "go" => f.role == "import",
            "dart" | "typescript" => matches!(f.role.as_str(), "import" | "export"),
            _ => false,
        };
        if !role_ok {
            return false;
        }
        match &f.disp {
            Disp::Resolved(t) => idx.entities.get(t).is_some_and(|e| e.kind == "module"),
            Disp::External(t) => idx.externals.get(t).is_some_and(|e| e.kind == "module"),
            Disp::Candidates(set) => set.iter().all(|t| {
                idx.entities.get(t).is_some_and(|e| e.kind == "module")
                    || idx.externals.get(t).is_some_and(|e| e.kind == "module")
            }),
            Disp::Nonexistent | Disp::Indeterminate => true,
        }
    };

    // Pass 1b: profile-approved equivalence targets and alternate spans (e.g.
    // `typescript:constructor-for-class`, `rust:impl-item-for-trait-call`, `r#name`, `@name`,
    // and quote-inclusive import/export string spans for Go, Dart, and TypeScript).
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] || obs.out_of_profile {
            continue;
        }
        let Some(target) = &obs.resolved_target else {
            continue;
        };
        let sp = span_owned(&obs.at);
        if let Some(f) = facts.iter_mut().find(|f| {
            if f.paired {
                return false;
            }
            let (site_ok, _alt) = sites_match_with_alt_span(
                &idx.language,
                &f.site,
                &obs.at,
                ref_allows_quote_span(f),
            );
            if !site_ok {
                return false;
            }
            let target_matches = target_matches_with_equiv(f, target);
            if !target_matches {
                return false;
            }
            if let Some(r) = &obs.role {
                if *r != f.role {
                    return false;
                }
            }
            !(obs.from.is_some() && obs.resolved_from.as_deref() != Some(f.from.as_str()))
        }) {
            f.paired = true;
            obs_done[i] = true;
            matched_exact.insert((
                sp,
                target.clone(),
                obs.role.clone(),
                obs.resolved_from.clone(),
            ));
            matched_exact.insert((
                span_owned(&f.site),
                target.clone(),
                obs.role.clone(),
                obs.resolved_from.clone(),
            ));
            rec.record(
                Category::Matched,
                &f.meta,
                format!("{}({},{})", f.site.display_compact(), f.from, f.role),
                None,
                None,
                None,
            );
            rec.record_equivalent(&f.meta);
        }
    }

    // Duplicate check
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] || obs.out_of_profile {
            continue;
        }
        if let Some(target) = &obs.resolved_target {
            let sig = (
                span_owned(&obs.at),
                target.clone(),
                obs.role.clone(),
                obs.resolved_from.clone(),
            );
            if matched_exact.contains(&sig) {
                obs_done[i] = true;
                let meta = UnitMeta {
                    form: ObservationForm::Reference,
                    role: obs.role.clone(),
                    disposition: None,
                    origin: idx.doc_origins.get(&obs.at.path).cloned(),
                    basis: None,
                    api_boundary: "non-public-api".to_owned(),
                    slot_class: None,
                };
                rec.record(
                    Category::Duplicate,
                    &meta,
                    obs.at.display_compact(),
                    None,
                    None,
                    Some(obs.target.display_key()),
                );
            }
        }
    }

    // Pass 2: key pass (pairing key: site; if several unpaired facts remain at the
    // site, the one whose `from` equals the observation's `from`; if still >1 or
    // no matching `from` at a multi-fact site -> unexpected (unattributed)).
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] || obs.out_of_profile {
            continue;
        }
        let at_site: Vec<usize> = facts
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                !f.paired
                    && sites_match_with_alt_span(
                        &idx.language,
                        &f.site,
                        &obs.at,
                        ref_allows_quote_span(f),
                    )
                    .0
            })
            .map(|(fi, _)| fi)
            .collect();
        if at_site.is_empty() {
            continue;
        }
        let chosen = if at_site.len() == 1 {
            Some(at_site[0])
        } else if let Some(obs_from) = &obs.resolved_from {
            let matching_from: Vec<usize> = at_site
                .iter()
                .copied()
                .filter(|&fi| facts[fi].from == *obs_from)
                .collect();
            if matching_from.len() == 1 {
                Some(matching_from[0])
            } else {
                None
            }
        } else {
            None
        };

        let Some(fi) = chosen else {
            // Multiple unpaired facts remain at this site with no unique `from` match.
            obs_done[i] = true;
            let meta = UnitMeta {
                form: ObservationForm::Reference,
                role: obs.role.clone(),
                disposition: None,
                origin: idx.doc_origins.get(&obs.at.path).cloned(),
                basis: None,
                api_boundary: "non-public-api".to_owned(),
                slot_class: None,
            };
            rec.record(
                Category::Unexpected,
                &meta,
                obs.at.display_compact(),
                Some("unattributed".to_owned()),
                None,
                Some(obs.target.display_key()),
            );
            continue;
        };

        facts[fi].paired = true;
        obs_done[i] = true;
        let f = &facts[fi];
        let key = format!("{}({},{})", f.site.display_compact(), f.from, f.role);
        match &f.disp {
            Disp::Indeterminate => {
                rec.record(
                    Category::Indeterminate,
                    &f.meta,
                    key,
                    None,
                    Some("indeterminate".to_owned()),
                    Some(obs.target.display_key()),
                );
            }
            Disp::Nonexistent => {
                rec.record(
                    Category::WrongTarget,
                    &f.meta,
                    key,
                    None,
                    Some("nonexistent".to_owned()),
                    Some(obs.target.display_key()),
                );
            }
            Disp::Resolved(expected_t) | Disp::External(expected_t) => {
                let target_ok = obs
                    .resolved_target
                    .as_deref()
                    .is_some_and(|t| target_matches_with_equiv(f, t));
                let role_ok = obs.role.as_deref().is_none_or(|r| r == f.role);
                let cat = if !target_ok {
                    Category::WrongTarget
                } else if !role_ok {
                    Category::WrongRole
                } else {
                    Category::WrongSource
                };
                rec.record(
                    cat,
                    &f.meta,
                    key,
                    None,
                    Some(format!("{expected_t} ({}, from={})", f.role, f.from)),
                    Some(format!(
                        "{} ({:?}, from={:?})",
                        obs.target.display_key(),
                        obs.role,
                        obs.from.as_ref().map(EntityKeyObs::display_key)
                    )),
                );
            }
            Disp::Candidates(set) => {
                let target_ok = obs
                    .resolved_target
                    .as_deref()
                    .is_some_and(|t| target_matches_with_equiv(f, t));
                let role_ok = obs.role.as_deref().is_none_or(|r| r == f.role);
                let cat = if !target_ok {
                    Category::WrongTarget
                } else if !role_ok {
                    Category::WrongRole
                } else {
                    Category::WrongSource
                };
                rec.record(
                    cat,
                    &f.meta,
                    key,
                    None,
                    Some(set.iter().cloned().collect::<Vec<_>>().join("|")),
                    Some(obs.target.display_key()),
                );
            }
        }
    }

    // Pass 3: remainder
    for f in &facts {
        if f.paired {
            continue;
        }
        let key = format!("{}({},{})", f.site.display_compact(), f.from, f.role);
        match &f.disp {
            Disp::Nonexistent => {
                // Unpaired nonexistent fact after key pass is matched.
                rec.record(Category::Matched, &f.meta, key, None, None, None);
            }
            Disp::Indeterminate => {
                rec.record(
                    Category::Indeterminate,
                    &f.meta,
                    key,
                    None,
                    Some("indeterminate".to_owned()),
                    None,
                );
            }
            Disp::Resolved(t) | Disp::External(t) => {
                let cat = if caps.supports_reference_role(&f.role) {
                    Category::Missing
                } else {
                    Category::Unsupported
                };
                rec.record(cat, &f.meta, key, None, Some(t.clone()), None);
            }
            Disp::Candidates(set) => {
                let cat = if caps.supports_reference_role(&f.role) {
                    Category::Missing
                } else {
                    Category::Unsupported
                };
                rec.record(
                    cat,
                    &f.meta,
                    key,
                    None,
                    Some(set.iter().cloned().collect::<Vec<_>>().join("|")),
                    None,
                );
            }
        }
    }

    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let cat = if obs.out_of_profile {
            Category::OutOfProfile
        } else {
            Category::Unexpected
        };
        let reason = if cat == Category::Unexpected {
            let sp = span_owned(&obs.at);
            let other_from_ids: BTreeSet<String> = obs
                .from
                .as_ref()
                .map(|fk| {
                    let mut set = idx.resolve_in_other_contexts(fk, ctx);
                    if let Some(cur) = &obs.resolved_from {
                        set.insert(cur.clone());
                    }
                    set
                })
                .unwrap_or_default();
            let ctx_mismatch = other_ctx_refs
                .iter()
                .any(|(other_sp, other_role, other_from)| {
                    *other_sp == sp
                        && obs.role.as_deref().is_none_or(|r| r == other_role)
                        && (obs.from.is_none() || other_from_ids.contains(other_from))
                });
            ctx_mismatch.then(|| "context-mismatch".to_owned())
        } else {
            None
        };
        let meta = UnitMeta {
            form: ObservationForm::Reference,
            role: obs.role.clone(),
            disposition: None,
            origin: idx.doc_origins.get(&obs.at.path).cloned(),
            basis: None,
            api_boundary: "non-public-api".to_owned(),
            slot_class: None,
        };
        rec.record(
            cat,
            &meta,
            obs.at.display_compact(),
            reason,
            None,
            Some(obs.target.display_key()),
        );
    }
}

fn eval_relations(
    dataset: &Value,
    idx: &DatasetIndex,
    ctx: &str,
    caps: &AdapterCapabilities,
    observations: &[Observation],
    stale_docs: &BTreeSet<String>,
    rec: &mut Recorder,
) {
    struct Fact {
        kind: String,
        from: String,
        to: String,
        name: Option<String>,
        meta: UnitMeta,
        paired: bool,
    }

    let mut facts = Vec::new();
    let mut other_ctx: BTreeSet<(String, String, String, Option<String>)> = BTreeSet::new();
    let mut stale_rel_keys: BTreeSet<(String, String, String, Option<String>)> = BTreeSet::new();

    for rel in arr(dataset, "relations") {
        let Some(kind) = rel.get("kind").and_then(Value::as_str) else {
            continue;
        };
        let Some(from) = rel.get("from").and_then(Value::as_str) else {
            continue;
        };
        let Some(to) = rel.get("to").and_then(Value::as_str) else {
            continue;
        };
        let name = rel.get("name").and_then(Value::as_str).map(str::to_owned);
        let default_ctxs = idx
            .entities
            .get(from)
            .map(|e| &e.contexts)
            .unwrap_or(&idx.all_contexts);
        let ctxs = fact_contexts(rel, default_ctxs);
        if !ctxs.contains(ctx) {
            other_ctx.insert((kind.to_owned(), from.to_owned(), to.to_owned(), name));
            continue;
        }
        let api_boundary = if idx.public_api_entities.contains(from) {
            "public-api".to_owned()
        } else {
            "non-public-api".to_owned()
        };
        let meta = UnitMeta {
            form: ObservationForm::Relation,
            role: Some(kind.to_owned()),
            disposition: None,
            origin: idx.entities.get(from).map(|e| e.origin.clone()),
            basis: None,
            api_boundary,
            slot_class: None,
        };
        let establishing_path = rel
            .get("at")
            .and_then(|a| a.get("path"))
            .and_then(Value::as_str);
        if establishing_path.is_some_and(|p| stale_docs.contains(p)) {
            stale_rel_keys.insert((
                kind.to_owned(),
                from.to_owned(),
                to.to_owned(),
                name.clone(),
            ));
            rec.record(
                Category::Stale,
                &meta,
                format_rel_key(kind, from, to, name.as_deref()),
                Some("stale-document".to_owned()),
                Some(to.to_owned()),
                None,
            );
        } else {
            facts.push(Fact {
                kind: kind.to_owned(),
                from: from.to_owned(),
                to: to.to_owned(),
                name,
                meta,
                paired: false,
            });
        }
    }

    struct RelObs {
        kind: String,
        from_key: EntityKeyObs,
        to_key: EntityKeyObs,
        from: Option<String>,
        to: Option<String>,
        name: Option<String>,
    }

    let mut obs_list: Vec<RelObs> = observations
        .iter()
        .filter_map(|o| match o {
            Observation::Relation {
                kind,
                from,
                to,
                name,
            } => Some(RelObs {
                kind: kind.clone(),
                from_key: from.clone(),
                to_key: to.clone(),
                from: idx.resolve_entity(from, ctx),
                to: idx.resolve_entity(to, ctx),
                name: name.clone(),
            }),
            _ => None,
        })
        .collect();
    obs_list.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| a.from_key.display_key().cmp(&b.from_key.display_key()))
            .then_with(|| a.to_key.display_key().cmp(&b.to_key.display_key()))
            .then_with(|| a.name.cmp(&b.name))
    });

    let mut matched_exact: BTreeSet<(String, String, String, Option<String>)> = BTreeSet::new();
    let mut obs_done = vec![false; obs_list.len()];

    // Stale observations matching located stale relation facts
    for (i, obs) in obs_list.iter().enumerate() {
        if let (Some(from), Some(to)) = (&obs.from, &obs.to) {
            if stale_rel_keys.contains(&(
                obs.kind.clone(),
                from.clone(),
                to.clone(),
                obs.name.clone(),
            )) {
                obs_done[i] = true;
                let meta = UnitMeta {
                    form: ObservationForm::Relation,
                    role: Some(obs.kind.clone()),
                    disposition: None,
                    origin: idx.entities.get(from).map(|e| e.origin.clone()),
                    basis: None,
                    api_boundary: idx.api_boundary_for_entity(from),
                    slot_class: None,
                };
                rec.record(
                    Category::Stale,
                    &meta,
                    format_rel_key(&obs.kind, from, to, obs.name.as_deref()),
                    Some("stale-document".to_owned()),
                    None,
                    Some(to.clone()),
                );
            }
        }
    }

    // Keep unsupported relation facts out of pairing (preserving stale precedence).
    for f in &mut facts {
        if !caps.supports_relation_kind(&f.kind) {
            f.paired = true;
            rec.record(
                Category::Unsupported,
                &f.meta,
                format_rel_key(&f.kind, &f.from, &f.to, f.name.as_deref()),
                None,
                Some(f.to.clone()),
                None,
            );
        }
    }

    // Pass 1: exact
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let (Some(from), Some(to)) = (&obs.from, &obs.to) else {
            continue;
        };
        if let Some(f) = facts.iter_mut().find(|f| {
            !f.paired && f.kind == obs.kind && f.from == *from && f.to == *to && f.name == obs.name
        }) {
            f.paired = true;
            obs_done[i] = true;
            matched_exact.insert((obs.kind.clone(), from.clone(), to.clone(), obs.name.clone()));
            rec.record(
                Category::Matched,
                &f.meta,
                format_rel_key(&f.kind, &f.from, &f.to, f.name.as_deref()),
                None,
                None,
                None,
            );
        }
    }

    // Duplicate
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        if let (Some(from), Some(to)) = (&obs.from, &obs.to) {
            if matched_exact.contains(&(
                obs.kind.clone(),
                from.clone(),
                to.clone(),
                obs.name.clone(),
            )) {
                obs_done[i] = true;
                let meta = UnitMeta {
                    form: ObservationForm::Relation,
                    role: Some(obs.kind.clone()),
                    disposition: None,
                    origin: None,
                    basis: None,
                    api_boundary: idx.api_boundary_for_entity(from),
                    slot_class: None,
                };
                rec.record(
                    Category::Duplicate,
                    &meta,
                    format_rel_key(&obs.kind, from, to, obs.name.as_deref()),
                    None,
                    None,
                    Some(to.clone()),
                );
            }
        }
    }

    // Pass 2: key pass — pairing key `(kind, from)` or `(kind, from, name)` for exports.
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let Some(from) = &obs.from else {
            continue;
        };
        let candidates: Vec<usize> = facts
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                !f.paired
                    && f.kind == obs.kind
                    && f.from == *from
                    && (obs.kind != "exports" || f.name == obs.name)
            })
            .map(|(fi, _)| fi)
            .collect();
        if candidates.len() == 1 {
            let fi = candidates[0];
            facts[fi].paired = true;
            obs_done[i] = true;
            let obs_to = obs.to.clone().unwrap_or_else(|| obs.to_key.display_key());
            rec.record(
                Category::WrongTarget,
                &facts[fi].meta,
                format_rel_key(
                    &facts[fi].kind,
                    &facts[fi].from,
                    &facts[fi].to,
                    facts[fi].name.as_deref(),
                ),
                None,
                Some(facts[fi].to.clone()),
                Some(obs_to),
            );
        }
    }

    // Pass 3: remainder (unsupported facts were already recorded before Pass 1)
    for f in &facts {
        if !f.paired {
            rec.record(
                Category::Missing,
                &f.meta,
                format_rel_key(&f.kind, &f.from, &f.to, f.name.as_deref()),
                None,
                Some(f.to.clone()),
                None,
            );
        }
    }

    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let reason = match (&obs.from, &obs.to) {
            (Some(f), Some(t))
                if other_ctx.contains(&(
                    obs.kind.clone(),
                    f.clone(),
                    t.clone(),
                    obs.name.clone(),
                )) =>
            {
                Some("context-mismatch".to_owned())
            }
            _ => None,
        };
        let meta = UnitMeta {
            form: ObservationForm::Relation,
            role: Some(obs.kind.clone()),
            disposition: None,
            origin: None,
            basis: None,
            api_boundary: obs.from.as_deref().map_or_else(
                || "non-public-api".to_owned(),
                |f| idx.api_boundary_for_entity(f),
            ),
            slot_class: None,
        };
        rec.record(
            Category::Unexpected,
            &meta,
            format_rel_key(
                &obs.kind,
                &obs.from_key.display_key(),
                &obs.to_key.display_key(),
                obs.name.as_deref(),
            ),
            reason,
            None,
            Some(obs.to_key.display_key()),
        );
    }
}

fn eval_declared_visibility(
    dataset: &Value,
    idx: &DatasetIndex,
    ctx: &str,
    caps: &AdapterCapabilities,
    observations: &[Observation],
    rec: &mut Recorder,
) {
    struct Fact {
        entity: String,
        value: String,
        meta: UnitMeta,
        paired: bool,
    }
    let mut facts = Vec::new();
    for entity in arr(dataset, "entities") {
        let Some(eid) = entity.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(info) = idx.entities.get(eid) else {
            continue;
        };
        if !info.contexts.contains(ctx) {
            continue;
        }
        let Some(dv) = entity
            .get("declared-visibility")
            .and_then(|v| value_in_context(v, ctx))
        else {
            continue;
        };
        let Some(val) = dv.get("value").and_then(Value::as_str) else {
            continue;
        };
        facts.push(Fact {
            entity: eid.to_owned(),
            value: val.to_owned(),
            meta: UnitMeta {
                form: ObservationForm::DeclaredVisibility,
                role: None,
                disposition: None,
                origin: Some(info.origin.clone()),
                basis: None,
                api_boundary: idx.api_boundary_for_entity(eid),
                slot_class: None,
            },
            paired: false,
        });
    }

    let mut obs_list: Vec<(EntityKeyObs, Option<String>, String)> = observations
        .iter()
        .filter_map(|o| match o {
            Observation::DeclaredVisibility { entity, value } => Some((
                entity.clone(),
                idx.resolve_entity(entity, ctx),
                value.clone(),
            )),
            _ => None,
        })
        .collect();
    obs_list.sort_by(|a, b| {
        a.0.display_key()
            .cmp(&b.0.display_key())
            .then_with(|| a.2.cmp(&b.2))
    });

    let mut matched_exact: BTreeSet<(String, String)> = BTreeSet::new();
    let mut obs_done = vec![false; obs_list.len()];

    if !caps.supports_form(ObservationForm::DeclaredVisibility) {
        for f in &mut facts {
            f.paired = true;
            rec.record(
                Category::Unsupported,
                &f.meta,
                f.entity.clone(),
                None,
                Some(f.value.clone()),
                None,
            );
        }
    }

    for (i, (_, resolved, value)) in obs_list.iter().enumerate() {
        let Some(eid) = resolved else {
            continue;
        };
        if let Some(f) = facts
            .iter_mut()
            .find(|f| !f.paired && f.entity == *eid && f.value == *value)
        {
            f.paired = true;
            obs_done[i] = true;
            matched_exact.insert((eid.clone(), value.clone()));
            rec.record(Category::Matched, &f.meta, eid.clone(), None, None, None);
        }
    }

    for (i, (_, resolved, value)) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        if let Some(eid) = resolved {
            if matched_exact.contains(&(eid.clone(), value.clone())) {
                obs_done[i] = true;
                let meta = UnitMeta {
                    form: ObservationForm::DeclaredVisibility,
                    role: None,
                    disposition: None,
                    origin: None,
                    basis: None,
                    api_boundary: idx.api_boundary_for_entity(eid),
                    slot_class: None,
                };
                rec.record(
                    Category::Duplicate,
                    &meta,
                    eid.clone(),
                    None,
                    None,
                    Some(value.clone()),
                );
            }
        }
    }

    for (i, (_, resolved, value)) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let Some(eid) = resolved else {
            continue;
        };
        let candidates: Vec<usize> = facts
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.paired && f.entity == *eid)
            .map(|(fi, _)| fi)
            .collect();
        if candidates.len() == 1 {
            let fi = candidates[0];
            facts[fi].paired = true;
            obs_done[i] = true;
            rec.record(
                Category::WrongValue,
                &facts[fi].meta,
                eid.clone(),
                None,
                Some(facts[fi].value.clone()),
                Some(value.clone()),
            );
        }
    }

    for f in &facts {
        if !f.paired {
            rec.record(
                Category::Missing,
                &f.meta,
                f.entity.clone(),
                None,
                Some(f.value.clone()),
                None,
            );
        }
    }
    for (i, (ek, _, value)) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let reason = idx
            .exists_in_other_context(ek, ctx)
            .then(|| "context-mismatch".to_owned());
        let meta = UnitMeta {
            form: ObservationForm::DeclaredVisibility,
            role: None,
            disposition: None,
            origin: None,
            basis: None,
            api_boundary: "non-public-api".to_owned(),
            slot_class: None,
        };
        rec.record(
            Category::Unexpected,
            &meta,
            ek.display_key(),
            reason,
            None,
            Some(value.clone()),
        );
    }
}

fn eval_effective_visibility(
    dataset: &Value,
    idx: &DatasetIndex,
    ctx: &str,
    caps: &AdapterCapabilities,
    observations: &[Observation],
    rec: &mut Recorder,
) {
    struct Fact {
        entity: String,
        boundary: String,
        canonical: BTreeSet<BoundaryClause>,
        display: String,
        meta: UnitMeta,
        paired: bool,
    }
    let mut facts = Vec::new();
    for entity in arr(dataset, "entities") {
        let Some(eid) = entity.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(info) = idx.entities.get(eid) else {
            continue;
        };
        if !info.contexts.contains(ctx) {
            continue;
        }
        let Some(ev) = entity
            .get("effective-visibility")
            .and_then(|v| value_in_context(v, ctx))
            .and_then(Value::as_object)
        else {
            continue;
        };
        for boundary in ["unit", "project", "external"] {
            let Some(val) = ev.get(boundary) else {
                continue;
            };
            let canonical = canonicalize_boundary_value(val);
            let display = format_canonical_boundary(&canonical);
            facts.push(Fact {
                entity: eid.to_owned(),
                boundary: boundary.to_owned(),
                canonical,
                display,
                meta: UnitMeta {
                    form: ObservationForm::EffectiveVisibility,
                    role: Some(boundary.to_owned()),
                    disposition: None,
                    origin: Some(info.origin.clone()),
                    basis: None,
                    api_boundary: idx.api_boundary_for_entity(eid),
                    slot_class: None,
                },
                paired: false,
            });
        }
    }

    struct EvObs {
        ek: EntityKeyObs,
        entity: Option<String>,
        boundary: String,
        canonical: BTreeSet<BoundaryClause>,
        display: String,
    }
    let mut obs_list: Vec<EvObs> = observations
        .iter()
        .filter_map(|o| match o {
            Observation::EffectiveVisibility {
                entity,
                boundary,
                access,
                scope,
                within,
                value,
            } => {
                let canonical = if let Some(raw) = value {
                    canonicalize_boundary_value(raw)
                } else {
                    canonicalize_ev_obs(access, scope.as_ref(), within.as_ref())
                };
                let display = format_canonical_boundary(&canonical);
                Some(EvObs {
                    ek: entity.clone(),
                    entity: idx.resolve_entity(entity, ctx),
                    boundary: boundary.clone(),
                    canonical,
                    display,
                })
            }
            _ => None,
        })
        .collect();
    obs_list.sort_by(|a, b| {
        a.ek.display_key()
            .cmp(&b.ek.display_key())
            .then_with(|| a.boundary.cmp(&b.boundary))
            .then_with(|| a.display.cmp(&b.display))
    });

    let mut matched_exact: BTreeSet<(String, String, BTreeSet<BoundaryClause>)> = BTreeSet::new();
    let mut obs_done = vec![false; obs_list.len()];

    for f in &mut facts {
        if !caps.supports_visibility_boundary(&f.boundary) {
            f.paired = true;
            rec.record(
                Category::Unsupported,
                &f.meta,
                format!("{}:{}", f.entity, f.boundary),
                None,
                Some(f.display.clone()),
                None,
            );
        }
    }

    for (i, obs) in obs_list.iter().enumerate() {
        let Some(eid) = &obs.entity else {
            continue;
        };
        if let Some(f) = facts.iter_mut().find(|f| {
            !f.paired
                && f.entity == *eid
                && f.boundary == obs.boundary
                && f.canonical == obs.canonical
        }) {
            f.paired = true;
            obs_done[i] = true;
            matched_exact.insert((eid.clone(), obs.boundary.clone(), obs.canonical.clone()));
            rec.record(
                Category::Matched,
                &f.meta,
                format!("{eid}:{}", f.boundary),
                None,
                None,
                None,
            );
        }
    }

    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        if let Some(eid) = &obs.entity {
            if matched_exact.contains(&(eid.clone(), obs.boundary.clone(), obs.canonical.clone())) {
                obs_done[i] = true;
                let meta = UnitMeta {
                    form: ObservationForm::EffectiveVisibility,
                    role: Some(obs.boundary.clone()),
                    disposition: None,
                    origin: None,
                    basis: None,
                    api_boundary: idx.api_boundary_for_entity(eid),
                    slot_class: None,
                };
                rec.record(
                    Category::Duplicate,
                    &meta,
                    format!("{eid}:{}", obs.boundary),
                    None,
                    None,
                    Some(obs.display.clone()),
                );
            }
        }
    }

    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let Some(eid) = &obs.entity else {
            continue;
        };
        let candidates: Vec<usize> = facts
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.paired && f.entity == *eid && f.boundary == obs.boundary)
            .map(|(fi, _)| fi)
            .collect();
        if candidates.len() == 1 {
            let fi = candidates[0];
            facts[fi].paired = true;
            obs_done[i] = true;
            rec.record(
                Category::WrongValue,
                &facts[fi].meta,
                format!("{eid}:{}", obs.boundary),
                None,
                Some(facts[fi].display.clone()),
                Some(obs.display.clone()),
            );
        }
    }

    for f in &facts {
        if !f.paired {
            rec.record(
                Category::Missing,
                &f.meta,
                format!("{}:{}", f.entity, f.boundary),
                None,
                Some(f.display.clone()),
                None,
            );
        }
    }
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let reason = idx
            .exists_in_other_context(&obs.ek, ctx)
            .then(|| "context-mismatch".to_owned());
        let meta = UnitMeta {
            form: ObservationForm::EffectiveVisibility,
            role: Some(obs.boundary.clone()),
            disposition: None,
            origin: None,
            basis: None,
            api_boundary: "non-public-api".to_owned(),
            slot_class: None,
        };
        rec.record(
            Category::Unexpected,
            &meta,
            format!("{}:{}", obs.ek.display_key(), obs.boundary),
            reason,
            None,
            Some(obs.display.clone()),
        );
    }
}

fn eval_public_api_members(
    dataset: &Value,
    idx: &DatasetIndex,
    ctx: &str,
    caps: &AdapterCapabilities,
    observations: &[Observation],
    rec: &mut Recorder,
) {
    struct Fact {
        distribution: String,
        entity: String,
        path: String,
        access: String,
        meta: UnitMeta,
        paired: bool,
    }
    let mut facts = Vec::new();
    let mut other_ctx: BTreeSet<(String, String, String)> = BTreeSet::new();

    if let Some(members) = dataset
        .pointer("/public-api/members")
        .and_then(Value::as_array)
    {
        for member in members {
            let Some(dist) = member.get("distribution").and_then(Value::as_str) else {
                continue;
            };
            let Some(eid) = member.get("entity").and_then(Value::as_str) else {
                continue;
            };
            let access = member
                .get("access")
                .and_then(Value::as_str)
                .unwrap_or("all")
                .to_owned();
            let basis = member
                .get("basis")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let default_ctxs = idx
                .entities
                .get(eid)
                .map(|e| &e.contexts)
                .unwrap_or(&idx.all_contexts);
            let ctxs = fact_contexts(member, default_ctxs);
            for path in arr(member, "paths").iter().filter_map(Value::as_str) {
                if !ctxs.contains(ctx) {
                    other_ctx.insert((dist.to_owned(), eid.to_owned(), path.to_owned()));
                    continue;
                }
                facts.push(Fact {
                    distribution: dist.to_owned(),
                    entity: eid.to_owned(),
                    path: path.to_owned(),
                    access: access.clone(),
                    meta: UnitMeta {
                        form: ObservationForm::PublicApiMember,
                        role: None,
                        disposition: None,
                        origin: idx.entities.get(eid).map(|e| e.origin.clone()),
                        basis: basis.clone(),
                        api_boundary: "public-api".to_owned(),
                        slot_class: None,
                    },
                    paired: false,
                });
            }
        }
    }

    struct ApiObs {
        distribution: String,
        ek: EntityKeyObs,
        entity: Option<String>,
        path: String,
        access: Option<String>,
    }
    let mut obs_list: Vec<ApiObs> = observations
        .iter()
        .filter_map(|o| match o {
            Observation::PublicApiMember {
                distribution,
                entity,
                path,
                access,
            } => Some(ApiObs {
                distribution: distribution.clone(),
                ek: entity.clone(),
                entity: idx.resolve_entity(entity, ctx),
                path: path.clone(),
                access: access.clone(),
            }),
            _ => None,
        })
        .collect();
    obs_list.sort_by(|a, b| {
        a.distribution
            .cmp(&b.distribution)
            .then_with(|| a.ek.display_key().cmp(&b.ek.display_key()))
            .then_with(|| a.path.cmp(&b.path))
    });

    let mut matched_exact: BTreeSet<(String, String, String, Option<String>)> = BTreeSet::new();
    let mut obs_done = vec![false; obs_list.len()];

    if !caps.supports_form(ObservationForm::PublicApiMember) {
        for f in &mut facts {
            f.paired = true;
            rec.record(
                Category::Unsupported,
                &f.meta,
                format!("{}:{}:{}", f.distribution, f.entity, f.path),
                None,
                Some(f.path.clone()),
                None,
            );
        }
    }

    // Pass 1: exact
    for (i, obs) in obs_list.iter().enumerate() {
        let Some(eid) = &obs.entity else {
            continue;
        };
        if let Some(f) = facts.iter_mut().find(|f| {
            !f.paired
                && f.distribution == obs.distribution
                && f.entity == *eid
                && f.path == obs.path
                && obs.access.as_deref().is_none_or(|a| a == f.access)
        }) {
            f.paired = true;
            obs_done[i] = true;
            matched_exact.insert((
                obs.distribution.clone(),
                eid.clone(),
                obs.path.clone(),
                obs.access.clone(),
            ));
            rec.record(
                Category::Matched,
                &f.meta,
                format!("{}:{eid}:{}", f.distribution, f.path),
                None,
                None,
                None,
            );
        }
    }

    // Duplicate
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        if let Some(eid) = &obs.entity {
            if matched_exact.contains(&(
                obs.distribution.clone(),
                eid.clone(),
                obs.path.clone(),
                obs.access.clone(),
            )) {
                obs_done[i] = true;
                let meta = UnitMeta {
                    form: ObservationForm::PublicApiMember,
                    role: None,
                    disposition: None,
                    origin: None,
                    basis: None,
                    api_boundary: "public-api".to_owned(),
                    slot_class: None,
                };
                rec.record(
                    Category::Duplicate,
                    &meta,
                    format!("{}:{eid}:{}", obs.distribution, obs.path),
                    None,
                    None,
                    Some(obs.path.clone()),
                );
            }
        }
    }

    // Pass 2: key pass — pairing key `(distribution, entity)`; compared: path, then access -> wrong-value
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let Some(eid) = &obs.entity else {
            continue;
        };
        let candidates: Vec<usize> = facts
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.paired && f.distribution == obs.distribution && f.entity == *eid)
            .map(|(fi, _)| fi)
            .collect();
        if candidates.len() == 1 {
            let fi = candidates[0];
            facts[fi].paired = true;
            obs_done[i] = true;
            rec.record(
                Category::WrongValue,
                &facts[fi].meta,
                format!("{}:{eid}", obs.distribution),
                None,
                Some(format!("{} ({})", facts[fi].path, facts[fi].access)),
                Some(format!("{} ({:?})", obs.path, obs.access)),
            );
        }
    }

    // Pass 3: remainder (unsupported facts were already recorded before Pass 1)
    for f in &facts {
        if !f.paired {
            rec.record(
                Category::Missing,
                &f.meta,
                format!("{}:{}:{}", f.distribution, f.entity, f.path),
                None,
                Some(f.path.clone()),
                None,
            );
        }
    }
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let reason = obs
            .entity
            .as_ref()
            .filter(|eid| {
                other_ctx.contains(&(obs.distribution.clone(), (*eid).clone(), obs.path.clone()))
            })
            .map(|_| "context-mismatch".to_owned());
        let meta = UnitMeta {
            form: ObservationForm::PublicApiMember,
            role: None,
            disposition: None,
            origin: None,
            basis: None,
            api_boundary: "public-api".to_owned(),
            slot_class: None,
        };
        rec.record(
            Category::Unexpected,
            &meta,
            format!("{}:{}:{}", obs.distribution, obs.ek.display_key(), obs.path),
            reason,
            None,
            Some(obs.path.clone()),
        );
    }
}

fn eval_signatures(
    dataset: &Value,
    idx: &DatasetIndex,
    ctx: &str,
    caps: &AdapterCapabilities,
    observations: &[Observation],
    stale_docs: &BTreeSet<String>,
    rec: &mut Recorder,
) {
    struct Fact {
        entity: String,
        alternative: Option<Site>,
        slot: String,
        class: SlotClass,
        value: String,
        meta: UnitMeta,
        paired: bool,
    }

    let mut facts = Vec::new();
    let mut other_ctx_keys: BTreeSet<(String, String)> = BTreeSet::new();

    if let Some(sigs) = dataset
        .pointer("/public-api/signatures")
        .and_then(Value::as_array)
    {
        for record in sigs {
            let Some(eid) = record.get("entity").and_then(Value::as_str) else {
                continue;
            };
            let default_ctxs = idx
                .entities
                .get(eid)
                .map(|e| &e.contexts)
                .unwrap_or(&idx.all_contexts);
            let ctxs = fact_contexts(record, default_ctxs);
            let alt_sites: Vec<Option<Site>> = record
                .get("alternatives")
                .and_then(Value::as_array)
                .map(|alts| {
                    alts.iter()
                        .map(|a| {
                            a.get("at")
                                .and_then(Locator::from_value)
                                .map(|l| Site::from_locator(&l))
                        })
                        .collect()
                })
                .unwrap_or_default();

            for slot in signature::slots(record) {
                if !ctxs.contains(ctx) {
                    other_ctx_keys.insert((eid.to_owned(), slot.path));
                    continue;
                }
                let alt_site = slot
                    .alternative
                    .and_then(|i| alt_sites.get(i).cloned().flatten());
                let meta = UnitMeta {
                    form: ObservationForm::Signature,
                    role: None,
                    disposition: None,
                    origin: idx.entities.get(eid).map(|e| e.origin.clone()),
                    basis: None,
                    api_boundary: "public-api".to_owned(),
                    slot_class: Some(slot.class.as_str().to_owned()),
                };
                if alt_site
                    .as_ref()
                    .is_some_and(|s| stale_docs.contains(&s.path))
                {
                    rec.record(
                        Category::Stale,
                        &meta,
                        format_sig_key(eid, alt_site.as_ref(), &slot.path),
                        Some("stale-document".to_owned()),
                        Some(slot.text),
                        None,
                    );
                } else {
                    facts.push(Fact {
                        entity: eid.to_owned(),
                        alternative: alt_site,
                        slot: slot.path,
                        class: slot.class,
                        value: slot.text,
                        meta,
                        paired: false,
                    });
                }
            }
        }
    }

    // Sort facts canonically so alternative pairing without `at` is deterministic.
    facts.sort_by(|a, b| {
        a.entity
            .cmp(&b.entity)
            .then_with(|| {
                a.alternative
                    .as_ref()
                    .map(span_owned)
                    .cmp(&b.alternative.as_ref().map(span_owned))
            })
            .then_with(|| a.slot.cmp(&b.slot))
    });

    struct SigObs {
        ek: EntityKeyObs,
        entity: Option<String>,
        alternative: Option<Site>,
        slot: String,
        value: String,
    }
    let mut obs_list: Vec<SigObs> = observations
        .iter()
        .filter_map(|o| match o {
            Observation::Signature {
                entity,
                alternative,
                slot,
                value,
            } => Some(SigObs {
                ek: entity.clone(),
                entity: idx.resolve_entity(entity, ctx),
                alternative: alternative.clone(),
                slot: slot.clone(),
                value: value.clone(),
            }),
            _ => None,
        })
        .collect();
    obs_list.sort_by(|a, b| {
        a.alternative
            .as_ref()
            .map(span_owned)
            .cmp(&b.alternative.as_ref().map(span_owned))
            .then_with(|| a.ek.display_key().cmp(&b.ek.display_key()))
            .then_with(|| a.slot.cmp(&b.slot))
            .then_with(|| a.value.cmp(&b.value))
    });

    // Keep unsupported facts out of pairing so an adapter lacking a signature
    // capability never receives credit for matching an unsupported slot class.
    for f in &mut facts {
        if !caps.supports_signature_class(f.class) {
            f.paired = true;
            rec.record(
                Category::Unsupported,
                &f.meta,
                format_sig_key(&f.entity, f.alternative.as_ref(), &f.slot),
                None,
                Some(f.value.clone()),
                None,
            );
        }
    }

    // Track exact matched observations with their matched SlotClass so duplicates
    // preserve the matched slot's class (e.g. `inferred-type`).
    let mut matched_exact_explicit: BTreeMap<
        (String, Option<SiteSpan>, String, String),
        SlotClass,
    > = BTreeMap::new();
    let mut matched_exact_any_alt: BTreeMap<(String, String, String), SlotClass> = BTreeMap::new();
    let mut obs_done = vec![false; obs_list.len()];

    // Record observations from stale documents before any pairing so they are
    // classified `stale` and excluded from precision.
    for (i, obs) in obs_list.iter().enumerate() {
        if obs
            .alternative
            .as_ref()
            .is_some_and(|s| stale_docs.contains(&s.path))
        {
            obs_done[i] = true;
            let class = infer_slot_class(&obs.slot);
            let meta = UnitMeta {
                form: ObservationForm::Signature,
                role: None,
                disposition: None,
                origin: obs
                    .entity
                    .as_ref()
                    .and_then(|eid| idx.entities.get(eid).map(|e| e.origin.clone())),
                basis: None,
                api_boundary: "public-api".to_owned(),
                slot_class: Some(class.as_str().to_owned()),
            };
            rec.record(
                Category::Stale,
                &meta,
                format_sig_key(
                    obs.entity.as_deref().unwrap_or(&obs.ek.display_key()),
                    obs.alternative.as_ref(),
                    &obs.slot,
                ),
                Some("stale-document".to_owned()),
                None,
                Some(obs.value.clone()),
            );
        }
    }

    // Pass 1: exact (also handles alternatives without `at`: pairs with first
    // unpaired alternative in canonical order that has its value!).
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let Some(eid) = &obs.entity else {
            continue;
        };
        let obs_alt_span = obs.alternative.as_ref().map(span_owned);
        let found = facts.iter_mut().find(|f| {
            if f.paired || f.entity != *eid || f.slot != obs.slot || f.value != obs.value {
                return false;
            }
            match &obs_alt_span {
                Some(sp) => f.alternative.as_ref().map(span_owned).as_ref() == Some(sp),
                None => true,
            }
        });
        if let Some(f) = found {
            f.paired = true;
            obs_done[i] = true;
            matched_exact_explicit.insert(
                (
                    eid.clone(),
                    obs_alt_span,
                    obs.slot.clone(),
                    obs.value.clone(),
                ),
                f.class,
            );
            matched_exact_any_alt
                .insert((eid.clone(), obs.slot.clone(), obs.value.clone()), f.class);
            rec.record(
                Category::Matched,
                &f.meta,
                format_sig_key(&f.entity, f.alternative.as_ref(), &f.slot),
                None,
                None,
                None,
            );
        }
    }

    // Duplicate check: only when no unpaired alternative has its value (already true after Pass 1).
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let Some(eid) = &obs.entity else {
            continue;
        };
        let obs_alt_span = obs.alternative.as_ref().map(span_owned);
        let dup_class = match &obs_alt_span {
            Some(_) => matched_exact_explicit
                .get(&(
                    eid.clone(),
                    obs_alt_span.clone(),
                    obs.slot.clone(),
                    obs.value.clone(),
                ))
                .copied(),
            None => matched_exact_any_alt
                .get(&(eid.clone(), obs.slot.clone(), obs.value.clone()))
                .copied(),
        };
        if let Some(class) = dup_class {
            obs_done[i] = true;
            let meta = UnitMeta {
                form: ObservationForm::Signature,
                role: None,
                disposition: None,
                origin: idx.entities.get(eid).map(|e| e.origin.clone()),
                basis: None,
                api_boundary: "public-api".to_owned(),
                slot_class: Some(class.as_str().to_owned()),
            };
            rec.record(
                Category::Duplicate,
                &meta,
                format_sig_key(eid, obs.alternative.as_ref(), &obs.slot),
                None,
                None,
                Some(obs.value.clone()),
            );
        }
    }

    // Pass 2: key pass — pairing key `(entity, alternative, slot path)`
    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let Some(eid) = &obs.entity else {
            continue;
        };
        let obs_alt_span = obs.alternative.as_ref().map(span_owned);
        let candidates: Vec<usize> = facts
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                if f.paired || f.entity != *eid || f.slot != obs.slot {
                    return false;
                }
                match &obs_alt_span {
                    Some(sp) => f.alternative.as_ref().map(span_owned).as_ref() == Some(sp),
                    None => true,
                }
            })
            .map(|(fi, _)| fi)
            .collect();
        if candidates.len() == 1 {
            let fi = candidates[0];
            facts[fi].paired = true;
            obs_done[i] = true;
            let reason = obs.value.contains("@?{").then(|| "unresolved".to_owned());
            rec.record(
                Category::WrongValue,
                &facts[fi].meta,
                format_sig_key(
                    &facts[fi].entity,
                    facts[fi].alternative.as_ref(),
                    &facts[fi].slot,
                ),
                reason,
                Some(facts[fi].value.clone()),
                Some(obs.value.clone()),
            );
        }
    }

    // Pass 3: remainder (unsupported facts were already recorded before Pass 1)
    for f in &facts {
        if !f.paired {
            rec.record(
                Category::Missing,
                &f.meta,
                format_sig_key(&f.entity, f.alternative.as_ref(), &f.slot),
                None,
                Some(f.value.clone()),
                None,
            );
        }
    }

    for (i, obs) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let obs_alt_span = obs.alternative.as_ref().map(span_owned);
        let is_out_of_profile = obs.entity.as_ref().is_some_and(|eid| match &obs_alt_span {
            Some(sp) => idx.profile_unstated_slots.contains(&(
                eid.clone(),
                Some(sp.clone()),
                obs.slot.clone(),
            )),
            None => {
                idx.profile_unstated_slots
                    .contains(&(eid.clone(), None, obs.slot.clone()))
                    || idx
                        .profile_unstated_slots
                        .iter()
                        .any(|(e, alt, s)| e == eid && alt.is_some() && s == &obs.slot)
            }
        });
        let cat = if is_out_of_profile {
            Category::OutOfProfile
        } else {
            Category::Unexpected
        };
        let reason = if cat == Category::Unexpected {
            obs.entity
                .as_ref()
                .filter(|eid| other_ctx_keys.contains(&((*eid).clone(), obs.slot.clone())))
                .map(|_| "context-mismatch".to_owned())
        } else {
            None
        };
        let class = infer_slot_class(&obs.slot);
        let meta = UnitMeta {
            form: ObservationForm::Signature,
            role: None,
            disposition: None,
            origin: obs
                .entity
                .as_ref()
                .and_then(|eid| idx.entities.get(eid).map(|e| e.origin.clone())),
            basis: None,
            api_boundary: "public-api".to_owned(),
            slot_class: Some(class.as_str().to_owned()),
        };
        rec.record(
            cat,
            &meta,
            format_sig_key(&obs.ek.display_key(), obs.alternative.as_ref(), &obs.slot),
            reason,
            None,
            Some(obs.value.clone()),
        );
    }
}

fn eval_extensions(
    dataset: &Value,
    idx: &DatasetIndex,
    ctx: &str,
    caps: &AdapterCapabilities,
    observations: &[Observation],
    stale_docs: &BTreeSet<String>,
    rec: &mut Recorder,
) {
    let Some(ext_map) = dataset.get("extensions").and_then(Value::as_object) else {
        return;
    };
    let profile_rules = ProfileRules::for_language(&idx.language);

    struct Fact {
        kind: String,
        key: BTreeMap<String, Value>,
        values: BTreeMap<String, Value>,
        meta: UnitMeta,
        paired: bool,
    }
    let mut facts = Vec::new();
    for (kind, entries) in ext_map {
        let Some(entries) = entries.as_array() else {
            continue;
        };
        let key_fields: &[&str] = profile_rules
            .and_then(|r| r.extensions.iter().find(|e| e.kind == kind))
            .map_or(&[], |e| e.key);
        for entry in entries {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let ctxs = fact_contexts(entry, &idx.all_contexts);
            if !ctxs.contains(ctx) {
                continue;
            }
            let mut key = BTreeMap::new();
            let mut values = BTreeMap::new();
            for (k, v) in obj {
                if k == "contexts" {
                    continue;
                }
                if key_fields.contains(&k.as_str()) {
                    key.insert(k.clone(), v.clone());
                } else {
                    values.insert(k.clone(), v.clone());
                }
            }
            let api_boundary = key.get("entity").and_then(Value::as_str).map_or_else(
                || "non-public-api".to_owned(),
                |e| idx.api_boundary_for_entity(e),
            );
            let basis = values
                .get("basis")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let meta = UnitMeta {
                form: ObservationForm::Extension,
                role: Some(kind.clone()),
                disposition: None,
                origin: None,
                basis,
                api_boundary,
                slot_class: None,
            };
            let is_stale = has_stale_locator_in_maps(&key, &values, stale_docs);
            if is_stale {
                rec.record(
                    Category::Stale,
                    &meta,
                    format!("{kind}:{}", json_key(&key)),
                    Some("stale-document".to_owned()),
                    Some(json_key(&values)),
                    None,
                );
            } else {
                facts.push(Fact {
                    kind: kind.clone(),
                    key,
                    values,
                    meta,
                    paired: false,
                });
            }
        }
    }

    type ExtObs = (String, BTreeMap<String, Value>, BTreeMap<String, Value>);
    let mut obs_list: Vec<ExtObs> = observations
        .iter()
        .filter_map(|o| match o {
            Observation::Extension { kind, key, values } => {
                Some((kind.clone(), key.clone(), values.clone()))
            }
            _ => None,
        })
        .collect();
    obs_list.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| json_key(&a.1).cmp(&json_key(&b.1)))
    });

    // Keep unsupported extension facts out of pairing (preserving stale precedence).
    for f in &mut facts {
        if !caps.supports_extension(&f.kind) {
            f.paired = true;
            rec.record(
                Category::Unsupported,
                &f.meta,
                format!("{}:{}", f.kind, json_key(&f.key)),
                None,
                Some(json_key(&f.values)),
                None,
            );
        }
    }

    let mut matched_exact: BTreeSet<(String, String, String)> = BTreeSet::new();
    let mut obs_done = vec![false; obs_list.len()];

    // Stale extension observations first (using any locator members in key/values).
    for (i, (kind, key, values)) in obs_list.iter().enumerate() {
        if has_stale_locator_in_maps(key, values, stale_docs) {
            obs_done[i] = true;
            let api_boundary = key.get("entity").and_then(Value::as_str).map_or_else(
                || "non-public-api".to_owned(),
                |e| idx.api_boundary_for_entity(e),
            );
            let meta = UnitMeta {
                form: ObservationForm::Extension,
                role: Some(kind.clone()),
                disposition: None,
                origin: None,
                basis: None,
                api_boundary,
                slot_class: None,
            };
            rec.record(
                Category::Stale,
                &meta,
                format!("{kind}:{}", json_key(key)),
                Some("stale-document".to_owned()),
                None,
                Some(json_key(values)),
            );
        }
    }

    for (i, (kind, key, values)) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        if let Some(f) = facts
            .iter_mut()
            .find(|f| !f.paired && f.kind == *kind && f.key == *key && f.values == *values)
        {
            f.paired = true;
            obs_done[i] = true;
            matched_exact.insert((kind.clone(), json_key(key), json_key(values)));
            rec.record(
                Category::Matched,
                &f.meta,
                format!("{kind}:{}", json_key(key)),
                None,
                None,
                None,
            );
        }
    }

    for (i, (kind, key, values)) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        if matched_exact.contains(&(kind.clone(), json_key(key), json_key(values))) {
            obs_done[i] = true;
            let meta = UnitMeta {
                form: ObservationForm::Extension,
                role: Some(kind.clone()),
                disposition: None,
                origin: None,
                basis: None,
                api_boundary: "non-public-api".to_owned(),
                slot_class: None,
            };
            rec.record(
                Category::Duplicate,
                &meta,
                format!("{kind}:{}", json_key(key)),
                None,
                None,
                Some(json_key(values)),
            );
        }
    }

    for (i, (kind, key, values)) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let candidates: Vec<usize> = facts
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.paired && f.kind == *kind && f.key == *key)
            .map(|(fi, _)| fi)
            .collect();
        if candidates.len() == 1 {
            let fi = candidates[0];
            facts[fi].paired = true;
            obs_done[i] = true;
            rec.record(
                Category::WrongValue,
                &facts[fi].meta,
                format!("{kind}:{}", json_key(key)),
                None,
                Some(json_key(&facts[fi].values)),
                Some(json_key(values)),
            );
        }
    }

    for f in &facts {
        if !f.paired {
            rec.record(
                Category::Missing,
                &f.meta,
                format!("{}:{}", f.kind, json_key(&f.key)),
                None,
                Some(json_key(&f.values)),
                None,
            );
        }
    }
    for (i, (kind, key, values)) in obs_list.iter().enumerate() {
        if obs_done[i] {
            continue;
        }
        let meta = UnitMeta {
            form: ObservationForm::Extension,
            role: Some(kind.clone()),
            disposition: None,
            origin: None,
            basis: None,
            api_boundary: "non-public-api".to_owned(),
            slot_class: None,
        };
        rec.record(
            Category::Unexpected,
            &meta,
            format!("{kind}:{}", json_key(key)),
            None,
            None,
            Some(json_key(values)),
        );
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn arr<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn fact_contexts(record: &Value, default: &BTreeSet<String>) -> BTreeSet<String> {
    match record.get("contexts").and_then(Value::as_array) {
        Some(list) => list
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        None => default.clone(),
    }
}

fn scalar_string(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

fn format_kv(map: &BTreeMap<String, String>) -> String {
    map.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(",")
}

type SiteSpan = (String, usize, usize, usize, usize);

fn span_owned(site: &Site) -> SiteSpan {
    (
        site.path.clone(),
        site.start_line,
        site.start_col,
        site.end_line,
        site.end_col,
    )
}

fn format_rel_key(kind: &str, from: &str, to: &str, name: Option<&str>) -> String {
    match name {
        Some(n) => format!("{kind}({from}->{to} as {n})"),
        None => format!("{kind}({from}->{to})"),
    }
}

fn format_sig_key(entity: &str, alt: Option<&Site>, slot: &str) -> String {
    match alt {
        Some(site) => format!("{entity}[{}].{slot}", site.display_compact()),
        None => format!("{entity}.{slot}"),
    }
}

fn json_key(map: &BTreeMap<String, Value>) -> String {
    serde_json::to_string(&json!(map)).unwrap_or_default()
}

/// Selects the value of a context-variant attribute (`[{contexts: [...], value: ...}]`)
/// for `ctx`, or returns `raw` directly if it is not a context-variant list.
fn value_in_context<'a>(raw: &'a Value, ctx: &str) -> Option<&'a Value> {
    if let Some(arr) = raw.as_array() {
        for entry in arr {
            if let Some(ctxs) = entry.get("contexts").and_then(Value::as_array) {
                if ctxs.iter().any(|c| c.as_str() == Some(ctx)) {
                    return entry.get("value");
                }
            }
        }
        None
    } else {
        Some(raw)
    }
}

/// Checks whether `obs_site` matches `fact_site`, allowing profile-declared
/// alternate spans:
/// - Rust raw identifier `r#name` -> `name`
/// - C# verbatim identifier `@name` -> `name`
/// - Quote-inclusive import/export/module string spans when `allow_quote_span` is true
///   (Go import path strings, Dart import/export URI strings, TypeScript module specifiers
///   and ambient module declarations).
///
/// Returns `(matched, is_alternate_span)`.
fn sites_match_with_alt_span(
    language: &str,
    fact_site: &Site,
    obs_site: &Site,
    allow_quote_span: bool,
) -> (bool, bool) {
    if span_owned(fact_site) == span_owned(obs_site) {
        return (true, false);
    }
    if fact_site.path != obs_site.path
        || fact_site.start_line != obs_site.start_line
        || fact_site.end_line != obs_site.end_line
        || fact_site.start_line != fact_site.end_line
    {
        return (false, false);
    }
    if allow_quote_span
        && obs_site.start_col + 1 == fact_site.start_col
        && obs_site.end_col == fact_site.end_col + 1
    {
        let text_ok = match (&fact_site.text, &obs_site.text) {
            (Some(ft), Some(ot)) => {
                let bytes = ot.as_bytes();
                bytes.len() >= 2
                    && bytes[0] == bytes[bytes.len() - 1]
                    && matches!(bytes[0], b'"' | b'\'' | b'`')
                    && &ot[1..ot.len() - 1] == ft
            }
            _ => true,
        };
        if text_ok {
            return (true, true);
        }
    }
    if fact_site.end_col != obs_site.end_col {
        return (false, false);
    }
    match language {
        "rust" => {
            let is_raw = fact_site
                .text
                .as_deref()
                .is_some_and(|t| t.starts_with("r#"))
                && obs_site.start_col == fact_site.start_col + 2;
            (is_raw, is_raw)
        }
        "csharp" => {
            let is_verbatim = fact_site
                .text
                .as_deref()
                .is_some_and(|t| t.starts_with('@'))
                && obs_site.start_col == fact_site.start_col + 1;
            (is_verbatim, is_verbatim)
        }
        _ => (false, false),
    }
}

enum SourceReceiver {
    /// No member/path operator precedes the call site.
    None,
    /// An explicit cast or complex expression whose static type cannot be
    /// inferred by falling back to prior statements in `from`.
    Opaque,
    /// An explicit cast target type span `(T)expr` — authoritative (no Tier 2 fallback).
    ExplicitType(usize, usize, usize, usize),
    /// Head identifier span of the receiver expression (may be an unreferenced
    /// local variable such as `c` in `c.area()`, which allows Tier 2 fallback).
    ExprHead(usize, usize, usize, usize),
}

/// Scans backward from `call_site` in `src` with balanced delimiters (`()`, `{}`,
/// `<>`) to identify the receiver expression's static type source (preserving
/// explicit C# casts such as `((T)new A(new B())).f()`, Rust unary borrows and
/// derefs such as `(&A).f()` / `(&mut A).f()` / `(*a).f()`, and rejecting opaque
/// binary/conditional expressions inside receiver parentheses).
fn find_source_receiver(src: &SourceText, call_site: &Site, is_rust: bool) -> SourceReceiver {
    let mut chars: Vec<(usize, usize, char)> = Vec::new();
    for line_no in 1..=call_site.start_line {
        let Some(line_text) = src.line(line_no) else {
            return SourceReceiver::None;
        };
        for (idx, ch) in line_text.chars().enumerate() {
            let col = idx + 1;
            if line_no == call_site.start_line && col >= call_site.start_col {
                break;
            }
            chars.push((line_no, col, ch));
        }
        if line_no < call_site.start_line {
            chars.push((line_no, line_text.chars().count() + 1, '\n'));
        }
    }

    let is_ident = |ch: char| ch.is_alphanumeric() || ch == '_';
    let skip_ws = |chars: &[(usize, usize, char)], i: &mut usize| {
        while *i > 0 && chars[*i - 1].2.is_whitespace() {
            *i -= 1;
        }
    };
    let balance_backward =
        |chars: &[(usize, usize, char)], i: &mut usize, open: char, close: char| -> bool {
            if *i == 0 || chars[*i - 1].2 != close {
                return false;
            }
            let mut depth = 0usize;
            let mut quote: Option<char> = None;
            while *i > 0 {
                *i -= 1;
                let ch = chars[*i].2;
                if let Some(q) = quote {
                    if ch == q {
                        let mut slashes = 0usize;
                        let mut k = *i;
                        while k > 0 && chars[k - 1].2 == '\\' {
                            slashes += 1;
                            k -= 1;
                        }
                        if slashes & 1 == 0 {
                            quote = None;
                        }
                    }
                    continue;
                }
                if ch == '"' {
                    quote = Some('"');
                    continue;
                }
                if ch == close {
                    depth += 1;
                } else if ch == open {
                    depth -= 1;
                    if depth == 0 {
                        return true;
                    }
                }
            }
            false
        };
    let collect_ident_span = |chars: &[(usize, usize, char)],
                              end_idx: usize|
     -> Option<(usize, usize, usize, usize, usize)> {
        let mut start = end_idx;
        while start > 0 && is_ident(chars[start - 1].2) {
            start -= 1;
        }
        if start == end_idx {
            return None;
        }
        if start >= 2 && chars[start - 2].2 == 'r' && chars[start - 1].2 == '#' {
            start -= 2;
        } else if start >= 1 && chars[start - 1].2 == '@' {
            start -= 1;
        }
        let (sl, sc, _) = chars[start];
        let (el, lc, _) = chars[end_idx - 1];
        Some((start, sl, sc, el, lc + 1))
    };

    let mut i = chars.len();
    skip_ws(&chars, &mut i);
    // Require a member/path operator immediately before the call site.
    if i >= 2
        && ((chars[i - 2].2 == ':' && chars[i - 1].2 == ':')
            || (chars[i - 2].2 == '?' && chars[i - 1].2 == '.'))
    {
        i -= 2;
    } else if i >= 1 && chars[i - 1].2 == '.' {
        i -= 1;
    } else {
        return SourceReceiver::None;
    }

    let mut unwrapped_opens: Vec<usize> = Vec::new();
    let mut had_suffix_ctor_or_call = false;
    loop {
        skip_ws(&chars, &mut i);
        if i == 0 {
            return SourceReceiver::None;
        }
        match chars[i - 1].2 {
            ')' => {
                let close_pos = i;
                if !balance_backward(&chars, &mut i, '(', ')') {
                    return SourceReceiver::Opaque;
                }
                let open_pos = i;
                skip_ws(&chars, &mut i);
                if i > 0 && chars[i - 1].2 == '>' {
                    if !balance_backward(&chars, &mut i, '<', '>') {
                        return SourceReceiver::Opaque;
                    }
                    skip_ws(&chars, &mut i);
                }
                if i > 0 && is_ident(chars[i - 1].2) {
                    had_suffix_ctor_or_call = true;
                    break;
                }
                // Parenthesized receiver expression like `(new A()).f()` or `((T)new A()).f()`:
                // record the enclosing `(` and inspect inside the parentheses.
                if close_pos > open_pos + 1 {
                    unwrapped_opens.push(open_pos);
                    i = close_pos - 1;
                    continue;
                }
                return SourceReceiver::Opaque;
            }
            '}' => {
                if !balance_backward(&chars, &mut i, '{', '}') {
                    return SourceReceiver::Opaque;
                }
                had_suffix_ctor_or_call = true;
            }
            '>' => {
                if !balance_backward(&chars, &mut i, '<', '>') {
                    return SourceReceiver::Opaque;
                }
            }
            ch if is_ident(ch) => break,
            _ => return SourceReceiver::Opaque,
        }
    }

    let head_end = i;
    let Some((mut head_start, sl, sc, el, ec)) = collect_ident_span(&chars, head_end) else {
        return SourceReceiver::Opaque;
    };

    // Because `.` / `?.` / `::` bind tighter than unary casts `(T)`, `as`, `??`,
    // and `?:`, operators outside an unparenthesized receiver (for example
    // `cond ? new A().f() : 0` or `x ?? new A().f()`) surround the call rather
    // than the receiver itself. Only inspect casts/operators inside enclosing
    // receiver parentheses.
    let Some(&outer_open) = unwrapped_opens.first() else {
        return SourceReceiver::ExprHead(sl, sc, el, ec);
    };

    // Walk left past qualifier chains (`Ns.A` / `crate::A`) within `outer_open`.
    let mut has_qualifier = false;
    loop {
        let mut prev = head_start;
        skip_ws(&chars, &mut prev);
        if prev >= outer_open + 3 && chars[prev - 2].2 == ':' && chars[prev - 1].2 == ':' {
            prev -= 2;
            skip_ws(&chars, &mut prev);
            if let Some((ns_start, ..)) = collect_ident_span(&chars, prev) {
                if ns_start > outer_open {
                    head_start = ns_start;
                    has_qualifier = true;
                    continue;
                }
            }
        } else if prev >= outer_open + 2 && chars[prev - 1].2 == '.' {
            prev -= 1;
            skip_ws(&chars, &mut prev);
            if let Some((ns_start, ..)) = collect_ident_span(&chars, prev) {
                if ns_start > outer_open {
                    head_start = ns_start;
                    has_qualifier = true;
                    continue;
                }
            }
        }
        break;
    }

    let enclosing_open = |pos: usize| -> usize {
        unwrapped_opens
            .iter()
            .copied()
            .rev()
            .find(|&open| open < pos)
            .unwrap_or(outer_open)
    };

    let mut pos = head_start;
    skip_ws(&chars, &mut pos);
    let mut result = SourceReceiver::ExprHead(sl, sc, el, ec);
    // In Rust, track the net borrow depth (`&`/`&mut` => +1, `*` => -1) and its
    // minimum reached while scanning leftward from the head expression. A negative
    // minimum means `*` dereferenced the head expression itself (not an inner `&`),
    // which is only type-preserving when the head is a proven `&` reference rather
    // than a `Deref` wrapper (such as `(*A(B)).f()` or `fn caller(a: A) { (*a).f(); }`).
    let mut rust_borrow_depth: isize = 0;
    let mut rust_min_borrow_depth: isize = 0;

    // Check for `new` (`new A(...)`) or `as` (`expr as T`) inside `outer_open`.
    if pos > outer_open + 1 {
        if let Some((kw_start, ..)) = collect_ident_span(&chars, pos) {
            if kw_start > outer_open {
                let kw: String = chars[kw_start..pos].iter().map(|c| c.2).collect();
                if kw == "as" {
                    // `expr as T` gives this parenthesized subexpression static type `T`,
                    // but an outer cast like `((T)(x as A)).f()` can still override it.
                    result = SourceReceiver::ExplicitType(sl, sc, el, ec);
                    pos = enclosing_open(kw_start);
                } else if kw == "new" {
                    pos = kw_start;
                }
            }
        }
    }

    // Walk leftward all the way to `outer_open` so the outermost cast or operator
    // governing the entire receiver wins (e.g. `((T)(A)x).f()` -> `T`,
    // `((T)(x as A)).f()` -> `T`, `(cond ? x : new A()).f()` -> `Opaque`),
    // while preserving Rust unary borrows (`(&A).f()`, `(&mut A).f()`) and
    // dereferences of proven references (`(*&A).f()`, `let a = &A; (*a).f();`).
    loop {
        skip_ws(&chars, &mut pos);
        if pos <= outer_open + 1 {
            break;
        }
        match chars[pos - 1].2 {
            '(' => {
                pos -= 1;
            }
            '&' if is_rust => {
                rust_borrow_depth += 1;
                pos -= 1;
            }
            '*' if is_rust => {
                rust_borrow_depth -= 1;
                rust_min_borrow_depth = rust_min_borrow_depth.min(rust_borrow_depth);
                pos -= 1;
            }
            ch if is_rust && is_ident(ch) => {
                let mut accepted_mut_borrow = false;
                if let Some((kw_start, ..)) = collect_ident_span(&chars, pos) {
                    if kw_start > outer_open {
                        let kw: String = chars[kw_start..pos].iter().map(|c| c.2).collect();
                        if kw == "mut" {
                            let mut before_mut = kw_start;
                            skip_ws(&chars, &mut before_mut);
                            if before_mut > outer_open + 1 && chars[before_mut - 1].2 == '&' {
                                rust_borrow_depth += 1;
                                pos = before_mut - 1;
                                accepted_mut_borrow = true;
                            }
                        }
                    }
                }
                if !accepted_mut_borrow {
                    result = SourceReceiver::Opaque;
                    pos = enclosing_open(pos);
                }
            }
            ')' if !is_rust => {
                let cast_close = pos;
                let mut cast_open = cast_close;
                if !balance_backward(&chars, &mut cast_open, '(', ')') || cast_open <= outer_open {
                    return SourceReceiver::Opaque;
                }
                let mut inner = cast_close - 1;
                skip_ws(&chars, &mut inner);
                // Strip optional nullable `?` or generic args `<...>` on the cast target type.
                if inner > cast_open && chars[inner - 1].2 == '?' {
                    inner -= 1;
                    skip_ws(&chars, &mut inner);
                }
                if inner > cast_open && chars[inner - 1].2 == '>' {
                    let mut g = inner;
                    if balance_backward(&chars, &mut g, '<', '>') && g > cast_open {
                        inner = g;
                        skip_ws(&chars, &mut inner);
                    }
                }
                if let Some((_, csl, csc, cel, cec)) = collect_ident_span(&chars, inner) {
                    result = SourceReceiver::ExplicitType(csl, csc, cel, cec);
                } else {
                    result = SourceReceiver::Opaque;
                }
                pos = cast_open;
            }
            _ => {
                // Conditional (`?:`), null-coalescing (`??`), assignment, or binary
                // operator inside the current parenthesized group makes this group's
                // static type opaque, while still allowing an enclosing outer cast
                // (e.g. `((T)(cond ? x : new A())).f()`) to determine the outer type.
                result = SourceReceiver::Opaque;
                pos = enclosing_open(pos);
            }
        }
    }

    if is_rust && rust_min_borrow_depth < 0 && matches!(result, SourceReceiver::ExprHead(..)) {
        let required_refs = (-rust_min_borrow_depth) as usize;
        if had_suffix_ctor_or_call || has_qualifier {
            return SourceReceiver::Opaque;
        }
        let head_ident: String = chars[head_start..head_end].iter().map(|c| c.2).collect();
        if rust_binding_ref_depth(&chars[..outer_open], &head_ident) < required_refs {
            return SourceReceiver::Opaque;
        }
    }

    result
}

/// Counts the leading Rust `&` reference depth of the most recent binding of
/// `ident` before `outer_open` (either `let [mut] ident [: &...] = &...` or a
/// parameter `ident: &...`). Returns `0` when no binding is found, when the
/// binding is a non-reference value (such as `a: A` or `let a = A(B)`), or when
/// the reference wraps a trait object (`&dyn ...`) or deref expression (`&*...`).
fn rust_binding_ref_depth(prefix: &[(usize, usize, char)], ident: &str) -> usize {
    let text: String = prefix.iter().map(|c| c.2).collect();
    let bytes = text.as_bytes();
    let mut tokens: Vec<(String, usize)> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Skip `//` line comments and `/* ... */` block comments.
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            let mut cdepth = 1usize;
            while i + 1 < bytes.len() && cdepth > 0 {
                if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    cdepth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    cdepth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if cdepth > 0 {
                i = bytes.len();
            }
            continue;
        }
        // Skip raw string literals (`r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`).
        {
            let r_pos = if b == b'r' {
                Some(i)
            } else if matches!(b, b'b' | b'c') && bytes.get(i + 1) == Some(&b'r') {
                Some(i + 1)
            } else {
                None
            };
            if let Some(rp) = r_pos {
                let mut hashes = 0usize;
                let mut j = rp + 1;
                while bytes.get(j) == Some(&b'#') {
                    hashes += 1;
                    j += 1;
                }
                if bytes.get(j) == Some(&b'"') {
                    let start = i;
                    j += 1;
                    while j < bytes.len() {
                        if bytes[j] == b'"' {
                            let mut h = 0usize;
                            while h < hashes && bytes.get(j + 1 + h) == Some(&b'#') {
                                h += 1;
                            }
                            if h == hashes {
                                j += 1 + hashes;
                                break;
                            }
                        }
                        j += 1;
                    }
                    tokens.push(("\"\"".to_owned(), start));
                    i = j;
                    continue;
                }
            }
        }
        // Skip string literals (`"..."`, `b"..."`, `c"..."`).
        if b == b'"' || (matches!(b, b'b' | b'c') && bytes.get(i + 1) == Some(&b'"')) {
            let start = i;
            if b != b'"' {
                i += 1;
            }
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            tokens.push(("\"\"".to_owned(), start));
            continue;
        }
        // Lifetime `'a` (distinguished from char literal `'x'`).
        if b == b'\'' {
            let start = i;
            i += 1;
            if i < bytes.len() && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
                let mut end = i;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
                {
                    end += 1;
                }
                if bytes.get(end) != Some(&b'\'') {
                    tokens.push((text[start..end].to_owned(), start));
                    i = end;
                    continue;
                }
            }
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                } else if bytes[i] == b'\'' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            tokens.push(("''".to_owned(), start));
            continue;
        }
        // Identifier or raw identifier `r#foo`.
        if b == b'r'
            && bytes.get(i + 1) == Some(&b'#')
            && bytes
                .get(i + 2)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        {
            let start = i;
            i += 2;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            tokens.push((text[start..i].to_owned(), start));
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            tokens.push((text[start..i].to_owned(), start));
            continue;
        }
        // Multi-char punctuation `::`, `->`, `=>`, `<=`, `>=`, and `&&`.
        if let Some(two) = bytes.get(i..i + 2) {
            if matches!(two, b"::" | b"->" | b"=>" | b"<=" | b">=") {
                tokens.push((text[i..i + 2].to_owned(), i));
                i += 2;
                continue;
            }
            if two == b"&&" {
                // Split `&&` into two `&` tokens so `&&A` and `&&T` count as depth 2.
                tokens.push(("&".to_owned(), i));
                tokens.push(("&".to_owned(), i + 1));
                i += 2;
                continue;
            }
        }
        let ch = text[i..].chars().next().unwrap();
        tokens.push((ch.to_string(), i));
        i += ch.len_utf8();
    }

    let count_ref_tokens = |mut idx: usize, is_type: bool| -> usize {
        let mut depth = 0usize;
        while idx < tokens.len() && tokens[idx].0 == "&" {
            depth += 1;
            idx += 1;
            if is_type && idx < tokens.len() && tokens[idx].0.starts_with('\'') {
                idx += 1;
            }
            if idx < tokens.len() && tokens[idx].0 == "mut" {
                idx += 1;
            }
        }
        if depth == 0 {
            return 0;
        }
        // Reject `&dyn Trait` (trait object) and `&*wrapper` / `&(*wrapper)` (re-borrow of a Deref).
        while idx < tokens.len() && tokens[idx].0 == "(" {
            idx += 1;
        }
        if let Some((next, _)) = tokens.get(idx) {
            if next == "dyn" || next == "*" || next == "raw" {
                return 0;
            }
        }
        depth
    };

    let is_ident_tok = |tok: &str| -> bool {
        tok.starts_with("r#")
            || tok
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
    };

    // Maintain a lexical block scope stack (`{` pushes, `}` pops). Function
    // declarations (`fn <name>`) parse only top-level parameters at paren depth 1
    // (ignoring `fn(...)` function-pointer types) and attach them to the function
    // body's `{` block. Local `let` bindings take effect only after their
    // initializer terminates at `;` at depth 0, and are discarded on block exit.
    let mut scopes: Vec<Option<usize>> = vec![None];
    // `(param_binding, base_paren_depth, base_bracket_depth)` relative to the
    // enclosing delimiters around `fn <name>` (supporting functions wrapped in
    // `macro!(fn ...)` or `macro![fn ...]` as well as `-> [u8; 1]` return types).
    let mut pending_fn_param: Option<(Option<usize>, usize, usize)> = None;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut k = 0;
    while k < tokens.len() {
        match tokens[k].0.as_str() {
            "fn" if tokens.get(k + 1).is_some_and(|(t, _)| is_ident_tok(t)) => {
                // Skip function name and optional generic parameter list `<...>`.
                // `->`, `=>`, `<=`, `>=` are single tokens, and nested `()`/`[]`/`{}`
                // inside generic bounds/const expressions are balanced so `<`/`>`
                // inside them cannot close the generic parameter list early.
                let mut m = k + 2;
                if m < tokens.len() && tokens[m].0 == "<" {
                    let mut gdepth = 0usize;
                    let mut gp = 0usize;
                    let mut gb = 0usize;
                    let mut gc = 0usize;
                    while m < tokens.len() {
                        match tokens[m].0.as_str() {
                            "(" => gp += 1,
                            ")" => gp = gp.saturating_sub(1),
                            "[" => gb += 1,
                            "]" => gb = gb.saturating_sub(1),
                            "{" => gc += 1,
                            "}" => gc = gc.saturating_sub(1),
                            "<" if gp == 0 && gb == 0 && gc == 0 => gdepth += 1,
                            ">" if gp == 0 && gb == 0 && gc == 0 => {
                                gdepth -= 1;
                                if gdepth == 0 {
                                    m += 1;
                                    break;
                                }
                            }
                            _ => {}
                        }
                        m += 1;
                    }
                }
                if m < tokens.len() && tokens[m].0 == "(" {
                    // Parse top-level parameters at paren depth 1.
                    let mut pdepth = 0usize;
                    let mut adepth = 0usize;
                    let mut bdepth = 0usize;
                    let mut param_binding: Option<usize> = None;
                    let mut at_param_start = false;
                    while m < tokens.len() {
                        let tok = tokens[m].0.as_str();
                        if tok == "(" {
                            pdepth += 1;
                            if pdepth == 1 {
                                at_param_start = true;
                            }
                            m += 1;
                            continue;
                        }
                        if tok == ")" {
                            pdepth = pdepth.saturating_sub(1);
                            m += 1;
                            if pdepth == 0 {
                                break;
                            }
                            continue;
                        }
                        if pdepth == 1 && adepth == 0 && bdepth == 0 {
                            if tok == "," {
                                at_param_start = true;
                                m += 1;
                                continue;
                            }
                            if at_param_start {
                                at_param_start = false;
                                let mut p = m;
                                if tokens.get(p).is_some_and(|(t, _)| t == "mut") {
                                    p += 1;
                                }
                                if tokens.get(p).is_some_and(|(t, _)| t == ident)
                                    && tokens.get(p + 1).is_some_and(|(t, _)| t == ":")
                                {
                                    param_binding = Some(count_ref_tokens(p + 2, true));
                                }
                            }
                        }
                        match tok {
                            "<" => adepth += 1,
                            ">" => adepth = adepth.saturating_sub(1),
                            "[" => bdepth += 1,
                            "]" => bdepth = bdepth.saturating_sub(1),
                            _ => {}
                        }
                        m += 1;
                    }
                    pending_fn_param = Some((param_binding, paren_depth, bracket_depth));
                    k = m;
                    continue;
                }
            }
            "(" => paren_depth += 1,
            ")" => {
                paren_depth = paren_depth.saturating_sub(1);
                if pending_fn_param.is_some_and(|(_, bp, _)| paren_depth < bp) {
                    pending_fn_param = None;
                }
            }
            "[" => bracket_depth += 1,
            "]" => {
                bracket_depth = bracket_depth.saturating_sub(1);
                if pending_fn_param.is_some_and(|(_, _, bb)| bracket_depth < bb) {
                    pending_fn_param = None;
                }
            }
            "{" => {
                let binding = if pending_fn_param
                    .is_some_and(|(_, bp, bb)| paren_depth == bp && bracket_depth == bb)
                {
                    pending_fn_param.take().and_then(|(b, _, _)| b)
                } else {
                    None
                };
                scopes.push(binding);
            }
            "}" => {
                if pending_fn_param
                    .is_some_and(|(_, bp, bb)| paren_depth == bp && bracket_depth == bb)
                {
                    pending_fn_param = None;
                }
                if scopes.len() > 1 {
                    scopes.pop();
                }
            }
            ";" => {
                // Only a declaration-ending `;` at the function's own delimiter depth
                // (not inside `-> [u8; 1]`) ends a bodyless `fn foo(...);` declaration.
                if pending_fn_param
                    .is_some_and(|(_, bp, bb)| paren_depth == bp && bracket_depth == bb)
                {
                    pending_fn_param = None;
                }
            }
            "let" => {
                let mut m = k + 1;
                if m < tokens.len() && tokens[m].0 == "mut" {
                    m += 1;
                }
                if m < tokens.len() && tokens[m].0 == ident {
                    let after_ident = m + 1;
                    let mut depth = 0usize;
                    let mut has_binding_syntax = false;
                    if after_ident < tokens.len() && tokens[after_ident].0 == ":" {
                        depth = count_ref_tokens(after_ident + 1, true);
                        has_binding_syntax = true;
                    } else if after_ident < tokens.len() && tokens[after_ident].0 == "=" {
                        depth = count_ref_tokens(after_ident + 1, false);
                        has_binding_syntax = true;
                    } else if after_ident < tokens.len() && tokens[after_ident].0 == ";" {
                        depth = 0;
                        has_binding_syntax = true;
                    }
                    if has_binding_syntax {
                        // A local `let` binding only becomes visible AFTER its
                        // initializer completes at `;` at brace/paren/bracket depth 0.
                        let mut scan = after_ident;
                        let mut brace_d = 0usize;
                        let mut paren_d = 0usize;
                        let mut bracket_d = 0usize;
                        let mut finished_at: Option<usize> = None;
                        while scan < tokens.len() {
                            match tokens[scan].0.as_str() {
                                "{" => brace_d += 1,
                                "}" => brace_d = brace_d.saturating_sub(1),
                                "(" => paren_d += 1,
                                ")" => paren_d = paren_d.saturating_sub(1),
                                "[" => bracket_d += 1,
                                "]" => bracket_d = bracket_d.saturating_sub(1),
                                ";" if brace_d == 0 && paren_d == 0 && bracket_d == 0 => {
                                    finished_at = Some(scan);
                                    break;
                                }
                                _ => {}
                            }
                            scan += 1;
                        }
                        if let Some(semi) = finished_at {
                            *scopes.last_mut().unwrap() = Some(depth);
                            k = semi + 1;
                            continue;
                        }
                    }
                }
            }
            _ => {}
        }
        k += 1;
    }

    scopes.iter().rev().find_map(|&s| s).unwrap_or(0)
}

fn value_has_stale_locator(v: &Value, stale_docs: &BTreeSet<String>) -> bool {
    if let Some(loc) = Locator::from_value(v) {
        return stale_docs.contains(&loc.path);
    }
    match v {
        Value::Object(obj) => {
            if let Some(path) = obj.get("path").and_then(Value::as_str) {
                if obj.contains_key("start") && obj.contains_key("end") {
                    return stale_docs.contains(path);
                }
            }
            obj.values()
                .any(|child| value_has_stale_locator(child, stale_docs))
        }
        Value::Array(items) => items
            .iter()
            .any(|child| value_has_stale_locator(child, stale_docs)),
        _ => false,
    }
}

fn has_stale_locator_in_maps(
    key: &BTreeMap<String, Value>,
    values: &BTreeMap<String, Value>,
    stale_docs: &BTreeSet<String>,
) -> bool {
    if stale_docs.is_empty() {
        return false;
    }
    key.values()
        .chain(values.values())
        .any(|v| value_has_stale_locator(v, stale_docs))
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct BoundaryClause {
    access: String,
    scope: Option<Vec<String>>,
    within: Option<Vec<String>>,
}

fn sorted_string_list(val: Option<&Value>) -> Option<Vec<String>> {
    let arr = val?.as_array()?;
    let mut items: Vec<String> = arr
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    items.sort();
    Some(items)
}

fn canonicalize_single_clause(val: &Value) -> BoundaryClause {
    if let Some(s) = val.as_str() {
        return BoundaryClause {
            access: s.to_owned(),
            scope: None,
            within: None,
        };
    }
    if let Some(obj) = val.as_object() {
        let access = obj
            .get("access")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let scope = sorted_string_list(obj.get("scope"));
        let within = sorted_string_list(obj.get("within"));
        return BoundaryClause {
            access,
            scope,
            within,
        };
    }
    BoundaryClause {
        access: val.to_string(),
        scope: None,
        within: None,
    }
}

fn canonicalize_boundary_value(val: &Value) -> BTreeSet<BoundaryClause> {
    let mut set = BTreeSet::new();
    if let Some(arr) = val.as_array() {
        for item in arr {
            set.insert(canonicalize_single_clause(item));
        }
    } else {
        set.insert(canonicalize_single_clause(val));
    }
    set
}

fn canonicalize_ev_obs(
    access: &str,
    scope: Option<&Vec<String>>,
    within: Option<&Vec<String>>,
) -> BTreeSet<BoundaryClause> {
    let mut set = BTreeSet::new();
    let norm = |opt: Option<&Vec<String>>| {
        opt.map(|v| {
            let mut items = v.clone();
            items.sort();
            items
        })
    };
    set.insert(BoundaryClause {
        access: access.to_owned(),
        scope: norm(scope),
        within: norm(within),
    });
    set
}

fn format_canonical_boundary(clauses: &BTreeSet<BoundaryClause>) -> String {
    clauses
        .iter()
        .map(|c| {
            let mut s = c.access.clone();
            if let Some(scope) = &c.scope {
                s.push_str(&format!("(scope={})", scope.join(",")));
            }
            if let Some(within) = &c.within {
                s.push_str(&format!("(within={})", within.join(",")));
            }
            s
        })
        .collect::<Vec<_>>()
        .join("|")
}

fn collect_python_unstated_slots(
    node: &Value,
    entity_kind: &str,
    prefix: &str,
    out: &mut BTreeSet<String>,
) {
    let join = |p: &str, leaf: &str| {
        if p.is_empty() {
            leaf.to_owned()
        } else {
            format!("{p}.{leaf}")
        }
    };
    if let Some(overloads) = node.get("overloads").and_then(Value::as_array) {
        if !overloads.is_empty() {
            for (i, ov) in overloads.iter().enumerate() {
                let ov_prefix = join(prefix, &format!("overloads[{i}]"));
                collect_python_unstated_slots(ov, entity_kind, &ov_prefix, out);
            }
            return;
        }
    }
    if entity_kind == "callable" {
        if node.get("returns").is_none() {
            out.insert(join(prefix, "returns"));
        }
        if let Some(params) = node.get("parameters").and_then(Value::as_array) {
            for (i, p) in params.iter().enumerate() {
                if p.get("type").is_none() {
                    out.insert(join(prefix, &format!("parameters[{i}].type")));
                }
            }
        }
    } else if matches!(entity_kind, "variable" | "field") {
        if node.get("type").is_none() {
            out.insert(join(prefix, "type"));
        }
    } else if entity_kind == "property" {
        for acc in ["get", "set"] {
            if let Some(a) = node.get(acc) {
                if a.get("type").is_none() {
                    out.insert(join(prefix, &format!("{acc}.type")));
                }
            }
        }
    }
}

/// Extracts a single referenced concrete entity id from a signature type text
/// such as `@{A}`, `&@{A}`, `&mut @{A}`, or `{ "inferred": "@{A}" }`.
fn extract_single_type_entity_ref(value: &Value) -> Option<String> {
    let text = match value.get("inferred") {
        Some(inner) => inner.as_str()?,
        None => value.as_str()?,
    }
    .trim();
    let mut trimmed = text;
    while let Some(rest) = trimmed
        .strip_prefix('&')
        .or_else(|| trimmed.strip_prefix("mut "))
        .or_else(|| trimmed.strip_prefix("ref "))
        .or_else(|| trimmed.strip_prefix("in "))
        .or_else(|| trimmed.strip_prefix("out "))
    {
        trimmed = rest.trim_start();
    }
    // Strip optional Rust lifetime like `'a ` after `&`
    if trimmed.starts_with('\'') {
        if let Some((_, rest)) = trimmed.split_once(char::is_whitespace) {
            trimmed = rest.trim_start();
            if let Some(r) = trimmed.strip_prefix("mut ") {
                trimmed = r.trim_start();
            }
        }
    }
    let inner = trimmed.strip_prefix("@{")?.strip_suffix('}')?;
    (!inner.is_empty() && !inner.contains('{') && !inner.contains('}')).then(|| inner.to_owned())
}

fn infer_slot_class(slot: &str) -> SlotClass {
    let leaf = slot.rsplit('.').next().unwrap_or(slot);
    if leaf.starts_with("auto-traits") {
        SlotClass::AutoTrait
    } else if matches!(leaf, "value" | "default" | "tag" | "index") {
        SlotClass::Value
    } else if matches!(
        leaf,
        "type" | "returns" | "bounds" | "where" | "underlying" | "self-type" | "receiver"
    ) || leaf.starts_with("bases[")
        || leaf.starts_with("implementations[")
    {
        SlotClass::DeclaredType
    } else {
        SlotClass::Shape
    }
}
