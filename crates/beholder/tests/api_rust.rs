//! Public API snapshots of Rust crates.

use std::collections::{BTreeMap, BTreeSet};

use beholder::api::{
    assess, compare, rust_target_cfg, snapshot, ApiChange, ApiMember, ApiObservation, ApiSnapshot,
    ContextSpec, DistributionKey, DistributionSpec, Edition, EntityKind, Evidence, GapReason,
    Layout, Limit, Presence, RustCrate, SlotClass,
};
use beholder::walk::SourceFile;

fn sources(files: &[(&str, &str)]) -> Vec<SourceFile> {
    files
        .iter()
        .map(|(path, contents)| SourceFile {
            path: (*path).to_owned(),
            contents: (*contents).to_owned(),
        })
        .collect()
}

fn context(distributions: Vec<(&str, Option<&str>, RustCrate)>) -> ContextSpec {
    ContextSpec {
        id: "default".into(),
        revision: "r".to_owned(),
        distributions: distributions
            .into_iter()
            .map(|(name, version, layout)| DistributionSpec {
                key: DistributionKey::new(name, version),
                layout: Layout::Rust(layout),
            })
            .collect(),
    }
}

fn snap(files: &[(&str, &str)], layout: RustCrate) -> ApiSnapshot {
    let analysis = beholder::analysis::run(&sources(files), &beholder::Config::default());
    snapshot(&analysis, &context(vec![("demo", None, layout)]))
}

fn lib(text: &str) -> ApiSnapshot {
    snap(
        &[("src/lib.rs", text)],
        RustCrate::new("demo", "src/lib.rs"),
    )
}

fn member<'s>(snapshot: &'s ApiSnapshot, path: &str) -> &'s ApiMember {
    snapshot
        .distributions
        .iter()
        .flat_map(|d| &d.members)
        .find(|m| m.paths.iter().any(|p| p == path))
        .unwrap_or_else(|| panic!("no member {path}: {:#?}", paths(snapshot)))
}

fn paths(snapshot: &ApiSnapshot) -> Vec<String> {
    let mut out: Vec<String> = snapshot
        .distributions
        .iter()
        .flat_map(|d| &d.members)
        .flat_map(|m| m.paths.clone())
        .collect();
    out.sort();
    out
}

fn slots(snapshot: &ApiSnapshot, path: &str) -> BTreeMap<String, String> {
    member(snapshot, path)
        .signatures
        .iter()
        .flat_map(|s| &s.slots)
        .filter(|s| s.class != SlotClass::Library)
        .map(|s| {
            let value = s.value.as_ref().map_or("?".to_owned(), ToString::to_string);
            (s.path.to_string(), value)
        })
        .collect()
}

fn expect(snapshot: &ApiSnapshot, path: &str, expected: &[(&str, &str)]) {
    let expected: BTreeMap<String, String> = expected
        .iter()
        .map(|(slot, value)| ((*slot).to_owned(), (*value).to_owned()))
        .collect();
    assert_eq!(slots(snapshot, path), expected, "{path}");
}

#[test]
fn membership_follows_modules_globs_renames_and_visibility() {
    let snapshot = snap(
        &[
            (
                "src/lib.rs",
                "mod hidden;\npub mod open;\npub use hidden::*;\npub use hidden::Kept as Renamed;\npub(crate) fn no() {}\nfn never() {}\n#[cfg(test)]\npub fn only_in_tests() {}\n",
            ),
            (
                "src/hidden.rs",
                "pub struct Kept { pub shown: u8, secret: u8 }\npub(crate) struct Internal;\nimpl Kept { pub fn new() -> Self { todo!() } fn inner(&self) {} }\n",
            ),
            (
                "src/open/mod.rs",
                "mod deep;\npub use self::deep::{Shape, Shape::Round};\n",
            ),
            ("src/open/deep.rs", "pub enum Shape { Round, Square { side: u8 } }\n"),
        ],
        RustCrate::new("demo", "src/lib.rs"),
    );
    assert_eq!(
        paths(&snapshot),
        [
            "demo",
            "demo::Kept",
            "demo::Kept::new",
            "demo::Kept::shown",
            "demo::Renamed",
            "demo::Renamed::new",
            "demo::Renamed::shown",
            "demo::open",
            "demo::open::Round",
            "demo::open::Shape",
            "demo::open::Shape::Round",
            "demo::open::Shape::Square",
            "demo::open::Shape::Square::side",
        ]
    );
    let kept = member(&snapshot, "demo::Kept");
    assert_eq!(kept.entity.path, "demo::hidden::Kept");
    assert_eq!(kept.kind, EntityKind::Type);
    expect(
        &snapshot,
        "demo::Kept::new",
        &[("returns", "@{demo::hidden::Kept}")],
    );
}

#[test]
fn a_cycle_of_re_exports_ends() {
    let snapshot =
        lib("pub mod a { pub use crate::b; }\npub mod b { pub use crate::a; pub fn f() {} }\n");
    assert_eq!(
        paths(&snapshot),
        [
            "demo",
            "demo::a",
            "demo::a::b",
            "demo::a::b::f",
            "demo::b",
            "demo::b::a",
            "demo::b::f"
        ]
    );
}

#[test]
fn a_callable_states_generics_receiver_and_modifiers() {
    let snapshot = lib(
        "use std::fmt::{self, Display};
pub struct Holder<T>(pub T);
impl<T: Clone> Holder<T> {
    pub async unsafe fn put<'a, U>(&mut self, value: &'a U, (x, y): (u8, u8)) -> Result<T, fmt::Error>
    where U: Display + 'a, Vec<T>: Send { todo!() }
}
pub extern \"C\" fn raw(callback: extern \"C\" fn(count: u32) -> i32, n: [u8; 4]) {}
",
    );
    expect(
        &snapshot,
        "demo::Holder::put",
        &[
            ("impl.type-parameters[0].name", "T"),
            ("impl.type-parameters[0].kind", "type"),
            ("impl.type-parameters[0].bounds", "@{core::clone::Clone}"),
            ("impl.self-type", "@{demo::Holder}<T>"),
            ("type-parameters[0].name", "'a"),
            ("type-parameters[0].kind", "lifetime"),
            ("type-parameters[1].name", "U"),
            ("type-parameters[1].kind", "type"),
            ("type-parameters[1].bounds", "'a + @{core::fmt::Display}"),
            ("where", "@{alloc::vec::Vec}<T>: @{core::marker::Send}"),
            ("parameters[0].name", "self"),
            ("parameters[0].mode", "self-mut-ref"),
            ("parameters[1].name", "value"),
            ("parameters[1].type", "&'a U"),
            ("parameters[2].type", "(u8, u8)"),
            ("returns", "@{core::result::Result}<T, @{core::fmt::Error}>"),
            ("modifiers[async]", "async"),
            ("modifiers[unsafe]", "unsafe"),
            ("auto-traits", "?"),
        ],
    );
    expect(
        &snapshot,
        "demo::raw",
        &[
            ("abi", "C"),
            ("parameters[0].name", "callback"),
            ("parameters[0].type", "extern \"C\" fn(u32) -> i32"),
            ("parameters[1].name", "n"),
            ("parameters[1].type", "[u8; 4]"),
        ],
    );
}

#[test]
fn a_projection_names_its_trait() {
    let snapshot = lib(
        "pub trait Source { type Item; fn next(&mut self) -> Option<Self::Item>; }
pub fn first<S: Source>(s: S) -> S::Item { todo!() }
pub fn sum<I>(i: I) -> <I as IntoIterator>::Item where I: IntoIterator<Item = u8> { todo!() }
pub fn each<I: Iterator>(i: I) -> I::Item { todo!() }
",
    );
    assert_eq!(
        slots(&snapshot, "demo::first")["returns"],
        "<S as @{demo::Source}>::@{demo::Source::Item}"
    );
    assert_eq!(
        slots(&snapshot, "demo::Source::next")["returns"],
        "@{core::option::Option}<<Self as @{demo::Source}>::@{demo::Source::Item}>"
    );
    assert_eq!(
        slots(&snapshot, "demo::sum")["type-parameters[0].bounds"],
        "@{core::iter::traits::collect::IntoIterator}<Item = u8>"
    );
    assert_eq!(
        slots(&snapshot, "demo::each")["returns"],
        "<I as @{core::iter::traits::iterator::Iterator}>::@{core::iter::traits::iterator::Iterator::Item}"
    );
}

#[test]
fn a_type_states_its_implementations() {
    let snapshot = lib("use std::fmt::Display;
#[derive(Clone, serde::Serialize)]
#[non_exhaustive]
pub struct Pair<T: Display>(pub T);
pub trait Label { const SIZE: usize; type Key; }
impl<T: Display> Label for Pair<T> { const SIZE: usize = 2 * 4; type Key = T; }
impl<T: Display> Label for Vec<T> { const SIZE: usize = 1; type Key = u8; }
");
    let pair = "bases[@{demo::Label}, @{demo::Pair}<T>]";
    let clone = "bases[@{core::clone::Clone}, @{demo::Pair}<T>]";
    let slots_of_pair = slots(&snapshot, "demo::Pair");
    assert_eq!(slots_of_pair[&format!("{pair}.bindings[SIZE].value")], "8");
    assert_eq!(slots_of_pair[&format!("{pair}.bindings[Key].type")], "T");
    assert_eq!(
        slots_of_pair[&format!("{clone}.type-parameters[0].bounds")],
        "@{core::clone::Clone} + @{core::fmt::Display}"
    );
    assert_eq!(slots_of_pair["bases[@?{serde::Serialize}].type"], "?");
    assert_eq!(slots_of_pair["modifiers[non_exhaustive]"], "non_exhaustive");
    assert_eq!(
        slots(&snapshot, "demo::Label")
            ["implementations[@{demo::Label}, @{alloc::vec::Vec}<T>].self-type"],
        "@{alloc::vec::Vec}<T>"
    );
}

#[test]
fn values_follow_constants_and_discriminants() {
    let snapshot = lib("const BASE: u32 = 0x10;
pub const NEXT: u32 = (BASE << 1) | 1;
pub const NAME: &str = \"a\\\"b\";
pub const RATE: f64 = 2.50;
pub const LEN: usize = size_of::<u8>();
pub const PAIR: (u8, u8) = (0, 0);
pub const TOO_BIG: u8 = 200 + 100;
#[repr(u8)] pub enum Level { Low = 3, Mid, High = 9 }
pub static BUFFER: [u8; LEN2] = [0; LEN2];
const LEN2: usize = 7;
");
    assert_eq!(slots(&snapshot, "demo::NEXT")["value"], "33");
    assert_eq!(slots(&snapshot, "demo::NAME")["value"], "\"a\\\"b\"");
    assert_eq!(slots(&snapshot, "demo::RATE")["value"], "2.5");
    assert_eq!(slots(&snapshot, "demo::LEN")["value"], "?");
    assert_eq!(slots(&snapshot, "demo::TOO_BIG")["value"], "?");
    expect(&snapshot, "demo::PAIR", &[("type", "(u8, u8)")]);
    assert_eq!(slots(&snapshot, "demo::Level::Mid")["value"], "4");
    assert_eq!(
        slots(&snapshot, "demo::BUFFER")["type"],
        "[u8; @{demo::LEN2}]"
    );
}

#[test]
fn a_name_in_a_dependency_is_syntactic_and_its_own_source_resolves_it() {
    let text = "pub use other::Thing;\npub fn f(t: other::Thing) {}\n";
    let mut layout = RustCrate::new("demo", "src/lib.rs");
    let other = DistributionKey::new("other-crate", Some("1.0.0"));
    layout.dependencies.insert("other".to_owned(), other);

    let alone = snap(&[("src/lib.rs", text)], layout.clone());
    let thing = member(&alone, "demo::Thing");
    assert_eq!(thing.kind, EntityKind::External);
    assert_eq!(thing.entity.distribution, "other-crate");
    let slot = member(&alone, "demo::f").signatures[0]
        .get("parameters[0].type")
        .unwrap();
    assert_eq!(slot.evidence, Evidence::Syntactic);

    let analysis = beholder::analysis::run(
        &sources(&[
            ("src/lib.rs", text),
            (
                "other/src/lib.rs",
                "mod imp { pub struct Thing; }\npub use imp::Thing;\n",
            ),
        ]),
        &beholder::Config::default(),
    );
    let both = snapshot(
        &analysis,
        &context(vec![
            ("demo", None, layout),
            (
                "other-crate",
                Some("1.0.0"),
                RustCrate::new("other", "other/src/lib.rs"),
            ),
        ]),
    );
    let slot = member(&both, "demo::f").signatures[0]
        .get("parameters[0].type")
        .unwrap();
    assert_eq!(slot.evidence, Evidence::Resolved);
    assert_eq!(
        slot.value.as_ref().unwrap().to_string(),
        "@{other::imp::Thing}"
    );
}

#[test]
fn a_place_that_can_hold_more_members_is_a_gap() {
    let mut layout = RustCrate::new("demo", "src/lib.rs");
    layout.dependencies.insert(
        "external".to_owned(),
        DistributionKey::new("external", None),
    );
    let text =
        "pub mod missing;\nbitflags! { pub struct Flags: u8 {} }\npub use external::*;\npub use undeclared::Thing;\nextern crate undeclared;\n#[wasm_bindgen]\npub fn f() {}\n";
    let snapshot = snap(&[("src/lib.rs", text)], layout);
    let gaps: Vec<(GapReason, &str, &str)> = snapshot.distributions[0]
        .gaps
        .iter()
        .map(|g| (g.reason, g.container.as_str(), g.detail.as_str()))
        .collect();
    assert_eq!(
        gaps,
        [
            (GapReason::Expansion, "demo", "bitflags"),
            (GapReason::Expansion, "demo", "wasm_bindgen"),
            (GapReason::ExternalNames, "demo", "external"),
            (GapReason::UnresolvedExport, "demo", "undeclared::Thing"),
            (GapReason::MissingSource, "demo::missing", "src/missing.rs"),
        ]
    );
}

#[test]
fn an_implementation_in_a_function_body_holds_outside_it() {
    let snapshot = lib("pub trait Mark {}
pub struct Open;
pub struct Shadowed;
pub fn f() {
    impl Mark for Open {}
    struct Shadowed;
    impl Mark for Shadowed {}
}
");
    assert!(slots(&snapshot, "demo::Open").contains_key("bases[@{demo::Mark}].type"));
    assert!(!slots(&snapshot, "demo::Shadowed").contains_key("bases[@{demo::Mark}].type"));
}

#[test]
fn an_extern_crate_name_holds_in_every_module() {
    let mut layout = RustCrate::new("demo", "src/lib.rs");
    layout
        .dependencies
        .insert("other".to_owned(), DistributionKey::new("other", None));
    let text =
        "extern crate other as short;\npub mod m { pub fn f() -> short::Thing { todo!() } }\n";
    let snapshot = snap(&[("src/lib.rs", text)], layout);
    expect(&snapshot, "demo::m::f", &[("returns", "@{other::Thing}")]);
}

#[test]
fn the_standard_library_resolves_through_a_local_facade() {
    let snapshot = lib(
        "mod lib { mod core { pub use std::*; } pub use self::core::fmt::{self, Debug}; pub use self::core::cell::Cell; }
use crate::lib::*;
pub fn f<T: Debug, P: std::ops::DerefMut>(c: Cell<T>, w: &mut fmt::Formatter, p: P::Target) {}
",
    );
    let f = slots(&snapshot, "demo::f");
    assert_eq!(f["type-parameters[0].bounds"], "@{core::fmt::Debug}");
    assert_eq!(f["parameters[0].type"], "@{core::cell::Cell}<T>");
    assert_eq!(f["parameters[1].type"], "&mut @{core::fmt::Formatter}");
    assert_eq!(
        f["parameters[2].type"],
        "<P as @{core::ops::deref::Deref}>::@{core::ops::deref::Deref::Target}"
    );
}

#[test]
fn an_option_that_a_build_script_can_set_is_a_gap() {
    let text = "#[cfg(all(unix, from_build))]\npub fn a() {}\n#[cfg(windows)]\npub fn b() {}\n#[cfg(all(windows, from_build))]\npub fn c() {}\n";
    let unset = lib(text);
    let gaps: Vec<(GapReason, &str)> = unset.distributions[0]
        .gaps
        .iter()
        .map(|g| (g.reason, g.detail.as_str()))
        .collect();
    assert_eq!(gaps, [(GapReason::UnsetOption, "from_build")]);
    let mut layout = RustCrate::new("demo", "src/lib.rs");
    layout.cfg.insert("from_build".to_owned());
    let set = snap(&[("src/lib.rs", text)], layout);
    assert_eq!(paths(&set), ["demo", "demo::a"]);
    assert!(set.distributions[0].gaps.is_empty());

    // What the option disables is not proven to be gone.
    let before = lib("pub fn a() {}\n");
    assert!(!assess(&before, &unset).is_known_break());
}

#[test]
fn a_proc_macro_crate_exports_its_macros() {
    let snapshot = snap(
        &[(
            "src/lib.rs",
            "#[proc_macro_derive(Table, attributes(col))]\npub fn table(i: TokenStream) -> TokenStream { i }\npub fn helper() {}\n",
        )],
        RustCrate {
            proc_macro: true,
            ..RustCrate::new("demo", "src/lib.rs")
        },
    );
    assert_eq!(paths(&snapshot), ["demo", "demo::Table"]);
}

#[test]
fn an_edition_2015_path_starts_at_the_root() {
    let snapshot = snap(
        &[(
            "src/lib.rs",
            "pub mod a { pub struct S; }\npub mod b { use a::S; pub fn f() -> S { S } pub fn g() -> ::a::S { S } }\n",
        )],
        RustCrate {
            edition: Edition::E2015,
            ..RustCrate::new("demo", "src/lib.rs")
        },
    );
    expect(&snapshot, "demo::b::f", &[("returns", "@{demo::a::S}")]);
    expect(&snapshot, "demo::b::g", &[("returns", "@{demo::a::S}")]);
}

#[test]
fn an_observation_is_a_stated_slot_of_the_contract() {
    let snapshot = lib("pub struct S { pub a: u8 }\n");
    let seen: Vec<String> = snapshot
        .observations()
        .into_iter()
        .map(|o| match o {
            ApiObservation::PublicApiMember { entity, path, .. } => format!("{entity} at {path}"),
            ApiObservation::Signature {
                entity,
                slot,
                value,
                ..
            } => format!("{entity} {slot} = {value}"),
        })
        .collect();
    assert_eq!(
        seen,
        [
            "demo at demo",
            "demo::S at demo::S",
            "demo::S::a at demo::S::a",
            "demo::S::a type = u8"
        ]
    );
}

/// The pairing example of the signature design: A {a,b,c}, B {d,e}, X {a,b,d,e},
/// Y {c}.
#[test]
fn members_pair_by_the_most_shared_paths() {
    let before = lib(
        "mod m { pub struct A; pub struct B; }\npub use m::{A as a, A as b, A as c, B as d, B as e};\n",
    );
    let after = lib(
        "mod m { pub struct X; pub struct Y; }\npub use m::{X as a, X as b, X as d, X as e, Y as c};\n",
    );
    let delta = compare(&before, &after);
    let changes: Vec<String> = delta.distributions[0]
        .changes
        .iter()
        .filter_map(|c| match c {
            ApiChange::MemberAdded { member } => Some(format!("+{}", member.entity)),
            ApiChange::MemberRemoved { member } => Some(format!("-{}", member.entity)),
            ApiChange::PathAdded { member, path } => Some(format!("{member} +{path}")),
            ApiChange::PathRemoved { member, path } => Some(format!("{member} -{path}")),
            _ => None,
        })
        .collect();
    assert_eq!(
        changes,
        [
            "demo::m::A -demo::c",
            "demo::m::A +demo::d",
            "demo::m::A +demo::e",
            "-demo::m::B",
            "+demo::m::Y"
        ]
    );
}

#[test]
fn a_dependency_path_that_can_be_a_re_export_is_not_a_change() {
    let mut layout = RustCrate::new("demo", "src/lib.rs");
    layout
        .dependencies
        .insert("json".to_owned(), DistributionKey::new("json", None));
    let at = |path: &str| {
        snap(
            &[(
                "src/lib.rs",
                &format!("pub fn f() -> {path} {{ todo!() }}\n"),
            )],
            layout.clone(),
        )
    };
    let before = at("json::Value");
    let moved = compare(&before, &at("json::value::Value"));
    assert!(matches!(
        moved.distributions[0].changes.as_slice(),
        [ApiChange::SlotUnknown { .. }]
    ));
    assert!(moved.is_unchanged());
    let other = compare(&before, &at("json::Number"));
    assert!(matches!(
        other.distributions[0].changes.as_slice(),
        [ApiChange::SlotChanged { .. }]
    ));
}

#[test]
fn a_distribution_or_context_in_one_snapshot_is_reported_without_members() {
    let one = lib("pub fn f() {}\n");
    let mut none = one.clone();
    none.distributions.clear();
    let delta = compare(&one, &none);
    assert_eq!(delta.distributions[0].presence, Presence::BeforeOnly);
    assert!(delta.distributions[0].changes.is_empty());

    let mut other = one.clone();
    other.context = "other".into();
    let delta = compare(&one, &other);
    assert_eq!(delta.unpaired_contexts.len(), 2);
    assert!(delta.distributions.is_empty());
}

#[test]
fn a_language_with_no_extractor_states_that_and_proves_nothing() {
    let analysis = beholder::analysis::run(
        &sources(&[("lib.py", "def f(a): return a\n")]),
        &beholder::Config::default(),
    );
    let spec = ContextSpec {
        id: "default".into(),
        revision: "r".to_owned(),
        distributions: vec![DistributionSpec {
            key: DistributionKey::new("lib", None),
            layout: Layout::Unsupported {
                language: "python".to_owned(),
            },
        }],
    };
    let snapshot = snapshot(&analysis, &spec);
    let api = &snapshot.distributions[0];
    assert!(api.members.is_empty());
    assert_eq!(api.gaps[0].reason, GapReason::UnsupportedLanguage);
    let assessment = assess(&snapshot, &snapshot);
    assert!(!assessment.is_known_break());
    assert!(matches!(
        assessment.distributions[0].limits.as_slice(),
        [Limit::Gap { .. }]
    ));
}

/// An analysis read back from a store holds results and no source.
#[test]
fn an_analysis_without_source_has_a_gap_and_no_members() {
    let mut analysis = beholder::analysis::run(
        &sources(&[("src/lib.rs", "pub fn f() {}\n")]),
        &beholder::Config::default(),
    );
    analysis.sources.clear();
    let layout = RustCrate::new("demo", "src/lib.rs");
    let without = snapshot(&analysis, &context(vec![("demo", None, layout)]));
    assert!(without.distributions[0].members.is_empty());
    assert_eq!(
        without.distributions[0].gaps[0].reason,
        GapReason::MissingSource
    );
    let assessment = assess(&lib("pub fn f() {}\n"), &without);
    assert!(!assessment.is_known_break());
}

/// Each of these takes hours when a path or a constant is followed again on every way
/// that leads to it.
#[test]
fn names_and_constants_that_many_ways_lead_to_are_followed_once() {
    let modules: String = (0..40)
        .map(|n| {
            let imports: String = (0..40)
                .map(|m| format!("pub(crate) use super::m{m}::*; "))
                .collect();
            format!("mod m{n} {{ {imports} pub struct S{n}; }}\n")
        })
        .collect();
    let constants: String = (1..60)
        .map(|n| format!("const A{n}: u64 = A{0} + A{0};\n", n - 1))
        .collect();
    let snapshot = lib(&format!(
        "{modules}pub fn f() -> m0::S39 {{ todo!() }}\npub fn g() -> m0::Missing {{ todo!() }}\nconst A0: u64 = 1;\n{constants}pub const LAST: u64 = A59;\n"
    ));
    assert_eq!(slots(&snapshot, "demo::f")["returns"], "@{demo::m39::S39}");
    assert_eq!(
        slots(&snapshot, "demo::LAST")["value"],
        (1u64 << 59).to_string()
    );
    assert_eq!(slots(&snapshot, "demo::g")["returns"], "@?{m0::Missing}");
}

/// Forty modules that re-export each other have more paths than there is room for.
#[test]
fn more_paths_than_a_snapshot_lists_is_a_gap() {
    let modules: String = (0..40)
        .map(|n| format!("pub mod m{n} {{ pub use super::*; }}\n"))
        .collect();
    let snapshot = lib(&modules);
    assert!(snapshot.distributions[0]
        .gaps
        .iter()
        .any(|g| g.reason == GapReason::TooManyPaths));
}

#[test]
fn a_bound_list_keeps_its_keyword_first() {
    let snapshot = lib(
        "pub fn f<'a>(b: &(dyn Fn(u8) + Send + 'a)) -> impl Iterator<Item = u8> + Clone + use<'a> { [].into_iter() }\n",
    );
    let f = slots(&snapshot, "demo::f");
    assert_eq!(
        f["parameters[0].type"],
        "&dyn 'a + @{core::marker::Send} + @{core::ops::function::Fn}(u8)"
    );
    assert_eq!(
        f["returns"],
        "impl @{core::clone::Clone} + @{core::iter::traits::iterator::Iterator}<Item = u8> + use<'a>"
    );
}

#[test]
fn a_name_that_two_wildcards_add_is_no_path() {
    let snapshot = lib(
        "mod a { pub struct S; pub fn only() {} }\nmod b { pub struct S; }\npub use a::*;\npub use b::*;\n",
    );
    assert_eq!(paths(&snapshot), ["demo", "demo::only"]);
}

#[test]
fn a_declaration_that_a_macro_rewrites_proves_no_break() {
    let before = lib("#[rewrite::it]\npub fn f(a: u8) {}\n");
    let after = lib("#[rewrite::it]\npub fn f(a: u16) {}\n");
    assert!(!compare(&before, &after).is_unchanged());
    assert!(!assess(&before, &after).is_known_break());
}

/// A consumer uses a type that it cannot name through the value that it has.
#[test]
fn a_change_to_a_type_that_only_a_signature_exposes_is_undecided() {
    let at = |field: &str| {
        lib(&format!(
            "mod m {{ pub struct Hidden {{ pub inner: Inner }} pub struct Inner {{ pub {field}: u8 }} }}\npub fn f() -> m::Hidden {{ todo!() }}\n"
        ))
    };
    let delta = compare(&at("a"), &at("b"));
    let changed: Vec<String> = delta.distributions[0]
        .changes
        .iter()
        .filter_map(|c| match c {
            ApiChange::SlotChanged { slot, .. } => Some(slot.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(changed, ["exposes[demo::m::Hidden]"]);
    assert!(!assess(&at("a"), &at("b")).is_known_break());
    assert!(compare(&at("a"), &at("a")).is_unchanged());
}

/// Whether the change from one source to another proves a break, and the reasons of the
/// gaps in the second.
fn assessed(before: &str, after: &str) -> (bool, Vec<GapReason>) {
    let (before, after) = (lib(before), lib(after));
    let gaps = after.distributions[0]
        .gaps
        .iter()
        .map(|g| g.reason)
        .collect();
    (assess(&before, &after).is_known_break(), gaps)
}

#[test]
fn a_disabled_part_of_a_type_or_an_implementation_is_a_gap() {
    for (before, after) in [
        (
            "pub struct W; impl Clone for W { fn clone(&self) -> W { W } }",
            "pub struct W; #[cfg(has_it)] impl Clone for W { fn clone(&self) -> W { W } }",
        ),
        (
            "pub struct W; impl W { pub fn a(&self) {} }",
            "pub struct W; #[cfg(has_it)] impl W { pub fn a(&self) {} }",
        ),
        (
            "pub struct W; impl W { pub fn a(&self) {} }",
            "pub struct W; impl W { #[cfg(has_it)] pub fn a(&self) {} }",
        ),
        ("pub enum E { A, B }", "pub enum E { A, #[cfg(has_it)] B }"),
        (
            "pub trait T { fn a(&self); }",
            "pub trait T { #[cfg(has_it)] fn a(&self); }",
        ),
        ("pub fn a() {}", "#[cfg(my_backend = \"x\")] pub fn a() {}"),
        (
            "#[derive(Clone)] pub struct W;",
            "#[cfg_attr(has_it, derive(Clone))] pub struct W;",
        ),
        (
            "pub enum E { A }",
            "#[cfg_attr(has_it, non_exhaustive)] pub enum E { A, B }",
        ),
    ] {
        assert_eq!(
            assessed(before, after),
            (false, vec![GapReason::UnsetOption]),
            "{after}"
        );
    }
}

#[test]
fn a_macro_on_what_holds_a_declaration_proves_no_break() {
    for (before, after) in [
        (
            "#[x::it] pub trait T { async fn a(&self); }",
            "pub trait T { fn a(&self) -> Box<u8>; }",
        ),
        (
            "#[x::it] pub mod m { pub fn a() {} }",
            "#[x::it] pub mod m {}",
        ),
        (
            "pub struct S; #[x::it] impl S { pub fn a(x: u8) {} }",
            "pub struct S; #[x::it] impl S { pub fn a(x: u16) {} }",
        ),
        (
            "#[x::it] mod p { pub fn a(x: u8) {} } pub use p::a;",
            "#[x::it] mod p { pub fn a(x: u16) {} } pub use p::a;",
        ),
        (
            "pub struct S; pub trait T { type A; } #[x::it] impl T for S { type A = u8; }",
            "pub struct S; pub trait T { type A; } #[x::it] impl T for S { type A = u16; }",
        ),
    ] {
        assert!(!assessed(before, after).0, "{after}");
    }
    // A macro on another item says nothing about this one.
    assert!(
        assessed(
            "#[x::it] pub fn z() {} pub fn a(x: u8) {}",
            "#[x::it] pub fn z() {} pub fn a(x: u16) {}",
        )
        .0
    );
}

#[test]
fn a_snapshot_that_stops_listing_paths_proves_no_removal() {
    let modules = |count: usize, extra: &str| -> String {
        let modules: String = (0..count)
            .map(|n| format!("pub mod m{n} {{ pub use super::*; pub fn f{n}() {{}} }}\n"))
            .collect();
        format!("{modules}{extra}")
    };
    let (is_break, gaps) = assessed(&modules(7, ""), &modules(9, "pub fn aaa() {}"));
    assert!(gaps.contains(&GapReason::TooManyPaths));
    assert!(!is_break);
}

/// The order of items and the names of parameters mean nothing to a consumer.
#[test]
fn a_hidden_type_written_another_way_is_no_change() {
    let before = lib("mod m { pub struct H<T>(pub T); impl<T> H<T> { pub fn a(&self, x: T) {} pub fn b(&self) {} } }\npub fn f() -> m::H<u8> { todo!() }\n");
    let after = lib("mod m { pub struct H<U>(pub U); impl<U> H<U> { pub fn b(&self) {} pub fn a(&self, y: U) {} } }\npub fn f() -> m::H<u8> { todo!() }\n");
    let delta = compare(&before, &after);
    assert!(
        delta.is_unchanged(),
        "{:#?}",
        delta.distributions[0].changes
    );
}

/// A chain of hidden types is followed once, and hidden types that lead to each other
/// share what they state.
#[test]
fn a_change_far_down_a_chain_of_hidden_types_shows() {
    let chain = |last: &str| -> ApiSnapshot {
        let types: String = (0..500)
            .map(|n| {
                format!(
                    "pub struct H{n} {{ pub next: H{}, pub first: Option<Box<H0>> }}\n",
                    n + 1
                )
            })
            .collect();
        lib(&format!(
            "mod m {{ {types} pub struct H500 {{ pub {last}: u8 }} }}\npub fn f() -> m::H0 {{ todo!() }}\n"
        ))
    };
    assert!(compare(&chain("a"), &chain("a")).is_unchanged());
    assert!(!compare(&chain("a"), &chain("b")).is_unchanged());
}

/// `#![..]` at the top of a file says what `#[..]` on its `mod` item would.
#[test]
fn an_inner_attribute_of_a_file_holds_for_its_module() {
    let at = |attribute: &str, layout: RustCrate| {
        let text = format!("//! A module.\n{attribute}\npub fn handle() {{}}\n");
        let files = [("src/lib.rs", "pub mod win;\n"), ("src/win.rs", &text)];
        snap(&files, layout)
    };
    let layout = || RustCrate::new("demo", "src/lib.rs");
    assert_eq!(paths(&at("#![cfg(windows)]", layout())), ["demo"]);
    let all = ["demo", "demo::win", "demo::win::handle"];
    assert_eq!(paths(&at("#![cfg(unix)]", layout())), all);
    assert_eq!(paths(&at("#![allow(dead_code)]", layout())), all);

    let hidden = at("#![doc(hidden)]", layout());
    let handle = member(&hidden, "demo::win::handle");
    let mut slots = handle.signatures.iter().flat_map(|s| &s.slots);
    assert!(slots.any(|slot| slot.path.to_string() == "hidden"));

    // A build script could turn the module on.
    let unset = at("#![cfg(has_it)]", layout());
    assert_eq!(paths(&unset), ["demo"]);
    let gaps = &unset.distributions[0].gaps;
    assert_eq!(gaps[0].reason, GapReason::UnsetOption);
}

#[test]
fn a_crate_that_its_own_attribute_turns_off_has_no_items() {
    assert_eq!(paths(&lib("#![cfg(windows)]\npub fn f() {}\n")), ["demo"]);
    let on = lib("#![no_std]\n#![cfg(unix)]\npub fn f() {}\n");
    assert_eq!(paths(&on), ["demo", "demo::f"]);
}

#[test]
fn a_derive_is_the_implementation_that_it_writes() {
    let derived = lib("#[derive(Clone)] pub struct Foo<T: Copy>(pub T);\n");
    let written = lib("pub struct Foo<T: Copy>(pub T);\n\
         impl<T: Copy + Clone> Clone for Foo<T> { fn clone(&self) -> Self { Foo(self.0) } }\n");
    let changes: Vec<ApiChange> = compare(&derived, &written)
        .distributions
        .into_iter()
        .flat_map(|d| d.changes)
        .filter(|change| !matches!(change, ApiChange::SlotUnknown { .. }))
        .collect();
    assert!(changes.is_empty(), "{changes:#?}");
}

#[test]
fn an_attribute_on_a_type_parameter_is_not_its_name() {
    let snapshot = lib("pub struct Foo<#[allow(unused)] T>(pub T);\n");
    assert_eq!(
        slots(&snapshot, "demo::Foo")["type-parameters[0].name"],
        "T"
    );
}

#[test]
fn a_pointer_sized_integer_has_the_width_of_the_target() {
    let text = "pub const MAX: usize = usize::MAX;\npub const NOT: usize = !0;\n\
                pub const BIG: usize = 1 << 40;\n";
    let at = |cfg: BTreeSet<String>| {
        let layout = RustCrate {
            cfg,
            ..RustCrate::new("demo", "src/lib.rs")
        };
        let snapshot = snap(&[("src/lib.rs", text)], layout);
        ["MAX", "NOT", "BIG"]
            .map(|name| slots(&snapshot, &format!("demo::{name}"))["value"].clone())
    };
    let wide = "18446744073709551615";
    let narrow = "4294967295";
    assert_eq!(
        at(rust_target_cfg("x86_64-unknown-linux-gnu")),
        [wide, wide, "1099511627776"]
    );
    assert_eq!(
        at(rust_target_cfg("wasm32-unknown-unknown")),
        [narrow, narrow, "?"]
    );
    assert_eq!(at(BTreeSet::new()), ["?", "?", "?"]);
}

#[test]
fn a_trait_that_requires_itself_ends() {
    let traits = "pub trait A: B {}\npub trait B: A {}\n";
    let before = lib(&format!("{traits}pub fn f<T: ?Sized + A>(_: &T) {{}}\n"));
    let after = lib(&format!("{traits}pub fn f<T: A>(_: &T) {{}}\n"));
    assert!(!assess(&before, &after).is_known_break());
}

#[test]
fn self_in_a_predicate_is_the_type_in_every_implementation() {
    let body = "fn clone(&self) -> Self { W(self.0.clone()) }";
    let written = |name: &str| {
        lib(&format!(
            "#[derive(Debug)] pub struct W<T>(pub T) where {name}: Sized;\n\
             impl<T: Clone> Clone for W<T> where {name}: Sized {{ {body} }}\n"
        ))
    };
    let delta = compare(&written("Self"), &written("W<T>"));
    let mut changes = delta.distributions.iter().flat_map(|d| &d.changes);
    assert!(changes.all(|change| matches!(change, ApiChange::SlotUnknown { slot, .. } if slot.root() == "auto-traits")));
}
