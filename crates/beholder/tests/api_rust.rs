//! Public API snapshots of Rust crates.

use std::collections::BTreeMap;

use beholder::api::{
    assess, compare, snapshot, ApiChange, ApiMember, ApiObservation, ApiSnapshot, ContextSpec,
    DistributionKey, DistributionSpec, Edition, EntityKind, Evidence, GapReason, Layout, Limit,
    Presence, RustCrate, SlotClass,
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
