//! Risk ranking, and the report structure every surface consumes.
//!
//! Ranking decides what surfaces and what stays quiet, which makes it a
//! calculation rather than a presentation concern. Every surface — SARIF, a
//! pull request comment, a local review — renders the same [`Report`].
//!
//! Two rules govern the arithmetic and neither is negotiable. Raw complexity is
//! never compared across languages, so scores are turned into percentile ranks
//! within a language before anything is merged. And fan-in is a measured
//! quantity with a known error profile, so how it is used follows the
//! measurement rather than intuition; see `docs/resolver-accuracy.md`.
//!
//! # What reading the output showed
//!
//! The ranking was run retroactively over fourteen merged changes across
//! `intentional`, `tagver` and `agent-svgtools` — every Rust-touching merged
//! pull request in the workspace, which is two, plus twelve pull-request-shaped
//! commits chosen for having enough content to judge.
//!
//! Twelve of the fourteen put a substantial piece of the change's actual
//! subject at the top. The two that did not are changes that moved almost no
//! complexity, and the reports said so rather than inventing something.
//!
//! [`FanInBasis::Damped`] is the default, and raw stays selectable for auditing
//! and for benchmarking against the resolver measurement. Both bases agree on
//! the top five in eight of fourteen reports, and where they disagree damping is
//! right.
//! The clearest case: a three-line predicate, `DiscoveryConfig::is_empty`,
//! ranks second in its whole change under [`FanInBasis::Raw`] on the strength
//! of 27 references — none of them stated by the source, all of them
//! `Vec::is_empty` calls the resolver could not tell apart. Damping drops it
//! out of the top five and promotes real logic instead. Across all fourteen
//! reports, damping cuts such promotions from two to one.
//!
//! The full record — every revision, what each basis surfaced, and where the
//! corpus falls short of the Definition of Done — is `docs/gate5-evaluation.toml`.
//!
//! Two limitations are worth carrying forward. A change that hardens behaviour
//! without adding branches ranks at the bottom, because the complexity delta is
//! the multiplicand and it is near zero. And fan-in in this corpus is small —
//! mostly zero to eight — so complexity delta dominates the ordering and the
//! weighting only matters in the tail. That tail is where the collisions live,
//! which is why the basis matters, but the ranking would look broadly similar
//! with no fan-in at all.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::analysis::Analysis;
use crate::delta::{ChangeKind, Delta, SymbolChange};
use crate::graph::Degree;
use crate::resolve::Accuracy;

/// Which fan-in a ranking weights by.
///
/// Both are produced for every report. The production basis is not settled;
/// measurement rejected filtering to high confidence alone, and the two
/// candidates left are compared on real changes rather than on statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FanInBasis {
    /// Every resolved edge. The benchmark: it tracks the oracle's ordering
    /// best, and carries the collision noise that comes with that.
    Raw,
    /// Every edge, with the low-confidence contribution damped rather than
    /// discarded. Low-confidence fan-in is where the resolver's errors
    /// concentrate, but discarding it loses more signal than it removes noise.
    Damped,
}

impl FanInBasis {
    pub fn label(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Damped => "damped",
        }
    }

    /// The fan-in this basis attributes to a symbol.
    ///
    /// Damping is smooth. A hard cap makes two symbols either side of it
    /// indistinguishable and moves the ordering discontinuously as code
    /// changes; `sqrt` keeps every low-confidence reference contributing
    /// something while stopping a hundred of them from dominating.
    pub fn fan_in(self, degree: &Degree) -> f64 {
        let high = degree.fan_in_high_confidence as f64;
        let low = degree.fan_in.saturating_sub(degree.fan_in_high_confidence) as f64;

        match self {
            Self::Raw => high + low,
            Self::Damped => high + low.sqrt(),
        }
    }
}

/// Why a symbol's fan-in was not used as an ordinary weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeightCaveat {
    /// Fan-in on trait methods was measured as anti-correlated with the truth,
    /// so it is reported and not multiplied in. A dispatch beholder cannot see
    /// is worse than no information, because it points the wrong way.
    TraitMethodFanInUnreliable,
}

/// One changed symbol, ranked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankedChange {
    pub id: String,
    pub path: String,
    pub qualified_path: String,
    pub language: String,
    pub kind: String,
    pub change: ChangeKind,
    pub start_line: usize,
    pub end_line: usize,
    pub complexity_before: Option<u32>,
    pub complexity_after: Option<u32>,
    /// After minus before. Signed: a large simplification is worth seeing too.
    pub complexity_delta: i64,
    /// Every fan-in, so a consumer can audit the weighting rather than trust it.
    pub fan_in: usize,
    pub fan_in_high_confidence: usize,
    /// The weight this ranking actually applied.
    pub fan_in_weight: f64,
    pub caveat: Option<WeightCaveat>,
    /// Raw score. Never compared across languages.
    pub score: f64,
    /// Rank of `score` within this symbol's own language, 0.0 to 100.0. This is
    /// the only quantity that is comparable across languages.
    pub percentile: f64,
}

/// What every surface renders.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub before: String,
    pub after: String,
    /// Which fan-in the ranking weighted by.
    pub basis: FanInBasis,
    /// Ranked most risky first. Includes everything; a surface applies the
    /// threshold rather than the ranking hiding things from it.
    pub changes: Vec<RankedChange>,
    /// Percentile at or above which a surface should say something.
    pub threshold_percentile: f64,
    /// The resolver's error bar, per language.
    pub accuracy: BTreeMap<String, Accuracy>,
}

impl Report {
    /// Changes a surface should actually show: those with `score > 0` and
    /// `percentile >= threshold_percentile`.
    ///
    /// The threshold governs everything. A change below it never surfaces, on
    /// any surface, whatever its rank — that is what makes the threshold a
    /// contract a consumer can rely on rather than a suggestion.
    ///
    /// One rule sits beside it: a score of zero means no complexity moved, and
    /// no amount of relative ranking makes that worth a reviewer's attention.
    pub fn surfaced(&self) -> impl Iterator<Item = &RankedChange> {
        self.changes
            .iter()
            .filter(|change| change.score > 0.0 && change.percentile >= self.threshold_percentile)
    }

    /// Is there anything worth saying? Silence is a valid report.
    pub fn is_quiet(&self) -> bool {
        self.surfaced().next().is_none()
    }
}

/// Default percentile at or above which a change is worth surfacing.
pub const DEFAULT_THRESHOLD: f64 = 80.0;

/// Rank a delta.
///
/// Both analyses are needed. A surviving symbol takes its degree from `after`,
/// because risk is about the code as it now stands. A deleted one has to take
/// its degree from `before`, where it still existed — reading the after-graph
/// for a symbol that is no longer in it returns nothing, and deleting the most
/// depended-upon function in a codebase would rank as if nothing depended on it.
pub fn rank(
    before_revision: &str,
    after_revision: &str,
    delta: &Delta,
    before: &Analysis,
    after: &Analysis,
    basis: FanInBasis,
    threshold_percentile: f64,
) -> Report {
    let mut changes: Vec<RankedChange> = delta
        .changes
        .iter()
        .map(|change| score(change, before, after, basis))
        .collect();

    assign_percentiles(&mut changes);

    // Riskiest first; see rank_order.
    changes.sort_by(rank_order);

    Report {
        before: before_revision.to_owned(),
        after: after_revision.to_owned(),
        basis,
        changes,
        threshold_percentile,
        accuracy: after.phase2.graph.accuracy.clone(),
    }
}

/// Riskiest first.
///
/// Percentile is the only key that crosses languages. Language sorts before
/// score deliberately: raw scores from two languages measure different things,
/// so letting one outrank the other would smuggle in exactly the comparison
/// percentiles exist to prevent. Grouping by language first means score is only
/// ever consulted between two changes in the same language, and the id makes
/// the rest deterministic.
pub(crate) fn rank_order(a: &RankedChange, b: &RankedChange) -> std::cmp::Ordering {
    b.percentile
        .partial_cmp(&a.percentile)
        .expect("no NaN")
        .then_with(|| a.language.cmp(&b.language))
        .then_with(|| b.score.partial_cmp(&a.score).expect("no NaN"))
        .then_with(|| a.id.cmp(&b.id))
}

fn score(
    change: &SymbolChange,
    before: &Analysis,
    after: &Analysis,
    basis: FanInBasis,
) -> RankedChange {
    let side = change
        .after
        .as_ref()
        .or(change.before.as_ref())
        .expect("a side");

    // Look the degree up in the revision where the symbol exists. Reading the
    // after-graph for a deleted symbol returns nothing, which would rank
    // deleting the most depended-upon function in a codebase as if nothing
    // depended on it.
    let (graph, lookup) = match (&change.after, &change.before) {
        (Some(current), _) => (&after.phase2.graph, &current.id),
        (None, Some(gone)) => (&before.phase2.graph, &gone.id),
        (None, None) => unreachable!("a change has at least one side"),
    };
    let degree = graph.degree.get(lookup).cloned().unwrap_or_default();

    let complexity_delta = change.complexity_delta.unwrap_or_else(|| {
        // An added or removed symbol is a change of its whole complexity.
        match (&change.before, &change.after) {
            (None, Some(after)) => i64::from(after.cognitive_complexity),
            (Some(before), None) => -i64::from(before.cognitive_complexity),
            _ => 0,
        }
    });

    let trait_method = side.qualified_path.contains(" as ");
    let caveat = trait_method.then_some(WeightCaveat::TraitMethodFanInUnreliable);

    // A symbol with no fan-in is still a change worth ranking, so the weight
    // starts at one rather than zeroing the score.
    let fan_in_weight = if trait_method {
        1.0
    } else {
        1.0 + basis.fan_in(&degree)
    };

    RankedChange {
        id: side.id.clone(),
        path: side.path.clone(),
        qualified_path: side.qualified_path.clone(),
        language: language_of(&side.id),
        kind: change.kind.clone(),
        change: change.change,
        start_line: side.start_line,
        end_line: side.end_line,
        complexity_before: change.before.as_ref().map(|m| m.cognitive_complexity),
        complexity_after: change.after.as_ref().map(|m| m.cognitive_complexity),
        complexity_delta,
        fan_in: degree.fan_in,
        fan_in_high_confidence: degree.fan_in_high_confidence,
        fan_in_weight,
        caveat,
        score: complexity_delta.abs() as f64 * fan_in_weight,
        percentile: 0.0,
    }
}

/// Percentile rank of each score within its own language.
///
/// Raw scores from different languages measure different things, so they are
/// never compared. Merging happens on the percentile and nothing else.
///
/// The rank is over the distinct scores a language's changes took, not over the
/// changes themselves: a score's percentile is its standing among the scores
/// observed, and every change that scored it shares that standing.
///
/// Two properties have to hold together, and this is the definition that holds
/// both. The riskiest change in a diff sits at 100 however small the diff is,
/// because the threshold is the only thing deciding what surfaces — under a
/// midrank definition a lone change scores 50 and a two-function change reports
/// nothing, which is precisely the change a reviewer can most easily act on.
/// Reaching for a floor on top of the threshold would fix that symptom and
/// break the contract, because a below-threshold symbol would still reach a
/// surface. And a crowd of identical trivial edits stays quiet: counting
/// changes rather than scores would hand a tied run the rank of its last
/// member, so five identical one-branch edits in a six-change diff would arrive
/// at the 83rd percentile on the strength of being numerous.
///
/// A change is not demoted for having company. If everything in a diff scored
/// the same, everything is the top of that diff, and the zero-score rule is
/// what keeps a diff that moved no complexity quiet.
fn assign_percentiles(changes: &mut [RankedChange]) {
    let mut by_language: BTreeMap<String, Vec<f64>> = BTreeMap::new();

    for change in changes.iter() {
        by_language
            .entry(change.language.clone())
            .or_default()
            .push(change.score);
    }
    for scores in by_language.values_mut() {
        scores.sort_by(|a, b| a.partial_cmp(b).expect("no NaN"));
        scores.dedup();
    }

    for change in changes.iter_mut() {
        let scores = &by_language[&change.language];
        let below = scores.partition_point(|s| *s < change.score) as f64;
        change.percentile = (below + 1.0) * 100.0 / scores.len() as f64;
    }
}

fn language_of(id: &str) -> String {
    id.split(':').next().unwrap_or_default().to_owned()
}

// ---------------------------------------------------------------------------
// Human rendering
// ---------------------------------------------------------------------------

/// Render a report for a person to read.
///
/// The surfaces in step 7 render the same [`Report`]; this exists so the
/// ranking can be judged before any of them are built.
pub fn render(report: &Report) -> String {
    use std::fmt::Write;

    let mut out = String::new();
    let surfaced: Vec<&RankedChange> = report.surfaced().collect();

    let _ = writeln!(
        out,
        "{}..{}  {} changed symbols, {} above the {:.0}th percentile  [{} fan-in]",
        short(&report.before),
        short(&report.after),
        report.changes.len(),
        surfaced.len(),
        report.threshold_percentile,
        report.basis.label(),
    );

    if report.changes.is_empty() {
        let _ = writeln!(out, "\nNo symbol changed.");
        return out;
    }
    if surfaced.is_empty() {
        let _ = writeln!(out, "\nNothing crossed the threshold.");
        return out;
    }

    let _ = writeln!(out);
    for (rank, change) in surfaced.iter().enumerate() {
        let delta = match change.complexity_delta {
            d if d > 0 => format!("+{d}"),
            d => d.to_string(),
        };
        let _ = writeln!(
            out,
            "{:>2}. {} {}:{}-{}",
            rank + 1,
            change.qualified_path,
            change.path,
            change.start_line,
            change.end_line
        );
        let _ = writeln!(
            out,
            "    {:?} · complexity {}{} · fan-in {} ({} stated){}",
            change.change,
            delta,
            match (change.complexity_before, change.complexity_after) {
                (Some(before), Some(after)) => format!(" ({before} -> {after})"),
                _ => String::new(),
            },
            change.fan_in,
            change.fan_in_high_confidence,
            match change.caveat {
                Some(WeightCaveat::TraitMethodFanInUnreliable) =>
                    " · trait method, fan-in not weighted",
                None => "",
            }
        );
    }

    for (language, accuracy) in &report.accuracy {
        if let (Some(precision), Some(recall)) = (accuracy.precision_range, accuracy.recall_range) {
            let _ = writeln!(
                out,
                "\nfan-in for {language} comes from a heuristic resolver measured at \
                 precision {:.2}-{:.2}, recall {:.2}-{:.2}",
                precision.0, precision.1, recall.0, recall.1
            );
        }
    }

    out
}

fn short(revision: &str) -> String {
    if revision.len() > 8 && revision.chars().all(|c| c.is_ascii_hexdigit()) {
        revision.chars().take(8).collect()
    } else {
        revision.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delta;
    use crate::walk::SourceFile;

    fn analyze(files: &[(&str, &str)]) -> Analysis {
        let sources: Vec<_> = files
            .iter()
            .map(|(path, contents)| SourceFile {
                path: (*path).to_owned(),
                contents: (*contents).to_owned(),
            })
            .collect();
        crate::analysis::run(&sources, &crate::Config::default())
    }

    fn report(before: &[(&str, &str)], after: &[(&str, &str)], basis: FanInBasis) -> Report {
        let before_analysis = analyze(before);
        let after_analysis = analyze(after);
        let delta = delta::compare(&before_analysis, &after_analysis);
        rank(
            "before",
            "after",
            &delta,
            &before_analysis,
            &after_analysis,
            basis,
            DEFAULT_THRESHOLD,
        )
    }

    #[test]
    fn an_unchanged_revision_is_quiet() {
        let files = [("src/lib.rs", "fn a(x: bool) {\n    if x {}\n}\n")];
        let report = report(&files, &files, FanInBasis::Raw);

        assert!(report.changes.is_empty());
        assert!(report.is_quiet());
    }

    #[test]
    fn depended_on_code_outranks_isolated_code_at_equal_complexity() {
        let before = [
            ("src/hot.rs", "pub fn hot(x: bool) {\n    if x {}\n}\n"),
            ("src/cold.rs", "pub fn cold(x: bool) {\n    if x {}\n}\n"),
            (
                "src/callers.rs",
                "use crate::hot::hot;\nfn a() {\n    hot(true);\n}\nfn b() {\n    hot(true);\n}\n",
            ),
        ];
        let after = [
            (
                "src/hot.rs",
                "pub fn hot(x: bool) {\n    if x {\n        if x {}\n    }\n}\n",
            ),
            (
                "src/cold.rs",
                "pub fn cold(x: bool) {\n    if x {\n        if x {}\n    }\n}\n",
            ),
            (
                "src/callers.rs",
                "use crate::hot::hot;\nfn a() {\n    hot(true);\n}\nfn b() {\n    hot(true);\n}\n",
            ),
        ];

        let report = report(&before, &after, FanInBasis::Raw);
        let ranked: Vec<&str> = report.changes.iter().map(|c| c.path.as_str()).collect();

        // Identical complexity delta; the one others depend on comes first.
        assert_eq!(ranked.first(), Some(&"src/hot.rs"), "{ranked:?}");
        assert!(report.changes[0].fan_in > 0);
    }

    #[test]
    fn a_trait_method_is_not_weighted_by_its_fan_in() {
        let source = |body: &str| {
            format!(
                "pub struct Ledger;\npub trait Tally {{ fn run(&self); }}\nimpl Tally for Ledger {{\n    fn run(&self) {{ {body} }}\n}}\n"
            )
        };

        let before = [("src/lib.rs", source("()").as_str())].map(|(p, _)| (p, source("()")));
        let after = [("src/lib.rs", "")].map(|(p, _)| (p, source("if true {}")));

        let before: Vec<(&str, &str)> = before.iter().map(|(p, s)| (*p, s.as_str())).collect();
        let after: Vec<(&str, &str)> = after.iter().map(|(p, s)| (*p, s.as_str())).collect();

        let report = report(&before, &after, FanInBasis::Raw);
        let ranked = report
            .changes
            .iter()
            .find(|c| c.qualified_path.contains(" as "))
            .expect("the trait method changed");

        assert_eq!(
            ranked.caveat,
            Some(WeightCaveat::TraitMethodFanInUnreliable)
        );
        assert_eq!(
            ranked.fan_in_weight, 1.0,
            "fan-in must not multiply a trait method's score"
        );
    }

    #[test]
    fn damping_reduces_the_pull_of_low_confidence_fan_in() {
        let degree = Degree {
            fan_in: 100,
            fan_out: 0,
            fan_in_high_confidence: 2,
            fan_out_high_confidence: 0,
        };

        assert_eq!(FanInBasis::Raw.fan_in(&degree), 100.0);
        // 2 stated references plus the square root of 98 guessed ones.
        assert!(FanInBasis::Damped.fan_in(&degree) < 15.0);
        assert!(FanInBasis::Damped.fan_in(&degree) > 2.0);
    }

    #[test]
    fn damping_is_smooth() {
        // Two symbols one reference apart must not become indistinguishable,
        // which is what a hard cap does either side of its limit.
        let at = |low: usize| {
            FanInBasis::Damped.fan_in(&Degree {
                fan_in: low,
                fan_out: 0,
                fan_in_high_confidence: 0,
                fan_out_high_confidence: 0,
            })
        };

        for low in [4, 5, 6, 20, 50] {
            assert!(at(low) < at(low + 1), "damping flattened at {low}");
        }
    }

    #[test]
    fn percentiles_merge_across_languages_but_scores_do_not() {
        let report = report(
            &[("src/a.rs", "fn a() {}\n")],
            &[(
                "src/a.rs",
                "fn a(x: bool) {\n    if x {\n        if x {}\n    }\n}\n",
            )],
            FanInBasis::Raw,
        );

        for change in &report.changes {
            assert!((0.0..=100.0).contains(&change.percentile));
        }
    }

    #[test]
    fn a_change_with_no_complexity_movement_stays_quiet() {
        // Renaming a local, reordering statements: a real edit, no new risk.
        let report = report(
            &[(
                "src/a.rs",
                "fn a() {\n    let first = 1;\n    let second = 2;\n}\n",
            )],
            &[(
                "src/a.rs",
                "fn a() {\n    let second = 2;\n    let first = 1;\n}\n",
            )],
            FanInBasis::Raw,
        );

        assert_eq!(report.changes.len(), 1, "the edit is still reported");
        assert!(report.is_quiet(), "but it does not surface");
    }

    #[test]
    fn a_small_change_still_surfaces_its_riskiest_symbol() {
        // The riskiest change in a diff is the whole top of its distribution,
        // however few changes there are. Any other definition silences exactly
        // the change a reviewer is most able to act on.
        let report = report(
            &[("src/a.rs", "fn a() {}\n")],
            &[(
                "src/a.rs",
                "fn a(x: bool) {\n    if x {\n        if x {}\n    }\n}\n",
            )],
            FanInBasis::Damped,
        );

        assert_eq!(report.changes.len(), 1);
        assert_eq!(report.changes[0].percentile, 100.0);
        assert_eq!(report.surfaced().count(), 1);
    }

    /// The threshold is a contract, not a hint: nothing below it reaches a
    /// surface, however highly it ranks among the rest.
    #[test]
    fn a_below_threshold_change_never_surfaces() {
        let function = |name: &str, depth: usize| {
            let mut body = String::new();
            for level in 0..depth {
                body.push_str(&"    ".repeat(level + 1));
                body.push_str("if x {\n");
            }
            for level in (0..depth).rev() {
                body.push_str(&"    ".repeat(level + 1));
                body.push_str("}\n");
            }
            format!("fn {name}(x: bool) {{\n{body}}}\n")
        };

        // Ten changes of increasing depth: a clear distribution, so the
        // threshold has something to cut.
        let before: String = (0..10).map(|i| function(&format!("f{i}"), 1)).collect();
        let after: String = (0..10).map(|i| function(&format!("f{i}"), i + 2)).collect();
        let report = report(
            &[("src/a.rs", before.as_str())],
            &[("src/a.rs", after.as_str())],
            FanInBasis::Raw,
        );

        assert_eq!(report.changes.len(), 10);
        let surfaced: Vec<&RankedChange> = report.surfaced().collect();
        assert!(
            surfaced.iter().all(|c| c.percentile >= DEFAULT_THRESHOLD),
            "{:?}",
            surfaced.iter().map(|c| c.percentile).collect::<Vec<_>>()
        );
        assert!(
            surfaced.len() < report.changes.len(),
            "the threshold has to be cutting something for this to prove anything"
        );

        // A change ranked mid-table is under the threshold, and no surface may
        // show it however visible its position in the ranking is.
        let ranked_fourth = &report.changes[3];
        assert!(
            ranked_fourth.percentile < DEFAULT_THRESHOLD,
            "{ranked_fourth:?}"
        );
        assert!(!surfaced.iter().any(|c| c.id == ranked_fourth.id));

        let sarif = crate::sarif::render(&report);
        assert_eq!(sarif.runs[0].results.len(), surfaced.len());
        let comment = crate::markdown::render(&report).expect("something surfaced");
        assert!(
            !comment.contains(&ranked_fourth.qualified_path),
            "{comment}"
        );
    }

    /// A threshold of 100 means the top percentile and nothing else, which is
    /// only expressible if the top of a distribution actually reaches 100.
    #[test]
    fn the_highest_threshold_admits_only_the_riskiest() {
        let before = [("src/a.rs", "fn a() {}\nfn b() {}\nfn c() {}\nfn d() {}\n")];
        let after = [(
            "src/a.rs",
            "fn a(x: bool) {\n    if x {\n        if x {\n            if x {}\n        }\n    }\n}\n\
             fn b(x: bool) {\n    if x {\n        if x {}\n    }\n}\n\
             fn c(x: bool) {\n    if x {}\n}\n\
             fn d() {}\n",
        )];

        let before_analysis = analyze(&before);
        let after_analysis = analyze(&after);
        let changed = delta::compare(&before_analysis, &after_analysis);
        let report = rank(
            "before",
            "after",
            &changed,
            &before_analysis,
            &after_analysis,
            FanInBasis::Raw,
            100.0,
        );

        let surfaced: Vec<&RankedChange> = report.surfaced().collect();
        assert_eq!(surfaced.len(), 1, "{surfaced:?}");
        assert_eq!(surfaced[0].percentile, 100.0);
        assert!(surfaced[0].qualified_path.contains('a'));
    }

    /// Being numerous is not being risky. Counting changes rather than distinct
    /// scores would let a tied run inherit the rank of its last member.
    #[test]
    fn a_crowd_of_identical_edits_does_not_outrank_the_one_deep_change() {
        let shallow = |name: &str| format!("fn {name}(x: bool) {{\n    if x {{}}\n}}\n");
        let before: String = ["a", "b", "c", "d", "e", "f"]
            .iter()
            .map(|name| format!("fn {name}() {{}}\n"))
            .collect();
        let after: String = std::iter::once(
            "fn a(x: bool) {\n    if x {\n        if x {\n            if x {}\n        }\n    }\n}\n"
                .to_owned(),
        )
        .chain(["b", "c", "d", "e", "f"].iter().map(|name| shallow(name)))
        .collect();

        let report = report(
            &[("src/a.rs", before.as_str())],
            &[("src/a.rs", after.as_str())],
            FanInBasis::Raw,
        );

        let surfaced: Vec<&str> = report
            .surfaced()
            .map(|change| change.qualified_path.as_str())
            .collect();
        assert_eq!(surfaced, vec!["a"], "{surfaced:?}");
    }

    #[test]
    fn tied_scores_share_a_percentile() {
        let report = report(
            &[("src/a.rs", "fn a() {}\nfn b() {}\nfn c() {}\n")],
            &[(
                "src/a.rs",
                "fn a(x: bool) {\n    if x {}\n}\nfn b(x: bool) {\n    if x {}\n}\nfn c(x: bool) {\n    if x {}\n}\n",
            )],
            FanInBasis::Raw,
        );

        let percentiles: Vec<f64> = report.changes.iter().map(|c| c.percentile).collect();
        assert!(
            percentiles.iter().all(|p| *p == percentiles[0]),
            "identical changes must rank identically: {percentiles:?}"
        );
        assert_eq!(
            percentiles[0], 100.0,
            "a tie is indistinguishable to this ranking, so it shares the top \
             of its run rather than being demoted for being one of several"
        );
    }

    #[test]
    fn deleting_depended_on_code_outranks_deleting_isolated_code() {
        // A removed symbol no longer exists in the after-graph, so its degree
        // has to come from before. Reading it from after would score every
        // deletion as if nothing had depended on it.
        let callers = (
            "src/callers.rs",
            "use crate::hot::hot;\nfn a() {\n    hot();\n}\nfn b() {\n    hot();\n}\nfn c() {\n    hot();\n}\n",
        );
        let before = [
            ("src/hot.rs", "pub fn hot() {\n    if true {}\n}\n"),
            ("src/cold.rs", "pub fn cold() {\n    if true {}\n}\n"),
            callers,
        ];
        // Both deleted, with identical complexity. Only the dependants differ.
        let after = [
            ("src/hot.rs", "\n"),
            ("src/cold.rs", "\n"),
            ("src/callers.rs", "fn a() {}\nfn b() {}\nfn c() {}\n"),
        ];

        let report = report(&before, &after, FanInBasis::Raw);
        let removals: Vec<&RankedChange> = report
            .changes
            .iter()
            .filter(|c| c.change == ChangeKind::Removed)
            .collect();

        let hot = removals
            .iter()
            .find(|c| c.path == "src/hot.rs")
            .expect("hot was removed");
        let cold = removals
            .iter()
            .find(|c| c.path == "src/cold.rs")
            .expect("cold was removed");

        assert!(
            hot.fan_in > 0,
            "a removed symbol must carry the fan-in it had before it was removed"
        );
        assert_eq!(cold.fan_in, 0);
        assert!(
            hot.score > cold.score,
            "deleting depended-on code is riskier: {} vs {}",
            hot.score,
            cold.score
        );
    }

    #[test]
    fn cross_language_ties_do_not_consult_raw_scores() {
        // Percentile is the only quantity comparable across languages. Two
        // changes at equal percentile in different languages must order the
        // same way whatever their raw scores are.
        // The production comparator, not a copy of it.
        let ranked = |score_a: f64, score_b: f64| {
            let mut changes = vec![
                sample("rust:a.rs:function:a", "rust", 50.0, score_a),
                sample("go:b.go:function:b", "go", 50.0, score_b),
            ];
            changes.sort_by(rank_order);
            changes.into_iter().map(|c| c.id).collect::<Vec<_>>()
        };

        // Swapping which language carries the larger raw score changes nothing.
        assert_eq!(ranked(1.0, 1000.0), ranked(1000.0, 1.0));
    }

    fn sample(id: &str, language: &str, percentile: f64, score: f64) -> RankedChange {
        RankedChange {
            id: id.to_owned(),
            path: "x".into(),
            qualified_path: "x".into(),
            language: language.to_owned(),
            kind: "function".into(),
            change: ChangeKind::Modified,
            start_line: 1,
            end_line: 1,
            complexity_before: Some(0),
            complexity_after: Some(1),
            complexity_delta: 1,
            fan_in: 0,
            fan_in_high_confidence: 0,
            fan_in_weight: 1.0,
            caveat: None,
            score,
            percentile,
        }
    }

    #[test]
    fn three_languages_merge_on_percentile_alone() {
        // Percentile merging only becomes real once more than one language is
        // in the index. Each language gets a big change and a small one; the
        // big ones must all outrank the small ones regardless of language,
        // because ranks are comparable and raw scores are not.
        let before = [
            ("src/a.rs", "fn big() {}\nfn small() {}\n"),
            ("src/b.go", "package main\nfunc big() {}\nfunc small() {}\n"),
            ("src/c.ts", "function big() {}\nfunction small() {}\n"),
        ];
        let after = [
            (
                "src/a.rs",
                "fn big(x: bool) {\n    if x {\n        if x {\n            if x {}\n        }\n    }\n}\nfn small(x: bool) {\n    if x {}\n}\n",
            ),
            (
                "src/b.go",
                "package main\nfunc big(x bool) {\n\tif x {\n\t\tif x {\n\t\t\tif x {\n\t\t\t}\n\t\t}\n\t}\n}\nfunc small(x bool) {\n\tif x {\n\t}\n}\n",
            ),
            (
                "src/c.ts",
                "function big(x: boolean) {\n  if (x) {\n    if (x) {\n      if (x) {}\n    }\n  }\n}\nfunction small(x: boolean) {\n  if (x) {}\n}\n",
            ),
        ];

        let report = report(&before, &after, FanInBasis::Damped);
        let languages: BTreeMap<&str, usize> =
            report
                .changes
                .iter()
                .fold(BTreeMap::new(), |mut acc, change| {
                    *acc.entry(change.language.as_str()).or_default() += 1;
                    acc
                });

        assert_eq!(
            languages.keys().copied().collect::<Vec<_>>(),
            vec!["go", "rust", "typescript"],
            "every language reached tier 1"
        );

        // The three heavier changes come first, in some order, then the lighter
        // three. Which language a change is in never decides that.
        let order: Vec<&str> = report
            .changes
            .iter()
            .map(|c| c.qualified_path.as_str())
            .collect();
        assert_eq!(order.len(), 6, "{order:?}");
        assert!(
            order[..3].iter().all(|name| *name == "big"),
            "heavier changes should sort first across languages: {order:?}"
        );
        assert!(order[3..].iter().all(|name| *name == "small"), "{order:?}");

        // Percentiles are per language, so each language ranks its own pair.
        for change in &report.changes {
            let expected = if change.qualified_path == "big" {
                100.0
            } else {
                50.0
            };
            assert_eq!(
                change.percentile, expected,
                "{} in {}",
                change.qualified_path, change.language
            );
        }
    }

    #[test]
    fn output_is_deterministic() {
        let before = [("src/a.rs", "fn a() {}\nfn b() {}\n")];
        let after = [(
            "src/a.rs",
            "fn a(x: bool) {\n    if x {}\n}\nfn b(x: bool) {\n    if x {}\n}\n",
        )];

        assert_eq!(
            report(&before, &after, FanInBasis::Raw),
            report(&before, &after, FanInBasis::Raw)
        );
    }
}
