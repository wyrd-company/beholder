//! Public API snapshots of Go modules.

use std::collections::{BTreeMap, BTreeSet};

use beholder::api::{
    assess, go_target_tags, snapshot, ApiChange, ApiSnapshot, ContextSpec, DistributionKey,
    DistributionSpec, GapReason, GoModule, Layout, SlotClass, Verdict,
};
use beholder::walk::SourceFile;

fn snap(files: &[(&str, &str)], layout: GoModule) -> ApiSnapshot {
    let files: Vec<SourceFile> = files
        .iter()
        .map(|(path, contents)| SourceFile {
            path: (*path).to_owned(),
            contents: (*contents).to_owned(),
        })
        .collect();
    let analysis = beholder::analysis::run(&files, &beholder::Config::default());
    snapshot(
        &analysis,
        &ContextSpec {
            id: "default".into(),
            revision: "r".to_owned(),
            distributions: vec![DistributionSpec {
                key: DistributionKey::new("example.com/m", None),
                layout: Layout::Go(layout),
            }],
        },
    )
}

fn module(text: &str) -> ApiSnapshot {
    snap(&[("m.go", text)], GoModule::new("example.com/m", ""))
}

fn paths(snapshot: &ApiSnapshot) -> Vec<String> {
    snapshot.distributions[0]
        .members
        .iter()
        .flat_map(|m| m.paths.clone())
        .map(|p| p.trim_start_matches("example.com/").to_owned())
        .collect()
}

fn slots(snapshot: &ApiSnapshot, path: &str) -> BTreeMap<String, String> {
    let path = format!("example.com/{path}");
    snapshot.distributions[0]
        .members
        .iter()
        .find(|m| m.entity.path == path)
        .unwrap_or_else(|| panic!("no member {path}: {:#?}", paths(snapshot)))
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

fn slot(snapshot: &ApiSnapshot, path: &str, slot: &str) -> String {
    slots(snapshot, path)
        .get(slot)
        .cloned()
        .unwrap_or_else(|| "none".to_owned())
}

#[test]
fn membership_follows_packages_tags_and_spelling() {
    let snapshot = snap(
        &[
            ("m.go", "package m\nfunc Shown() {}\nfunc hidden() {}\n"),
            ("m_windows.go", "package m\nfunc OnWindows() {}\n"),
            ("m_linux_amd64.go", "package m\nfunc OnLinux() {}\n"),
            ("m_test.go", "package m\nfunc InTests() {}\n"),
            (
                "tagged.go",
                "// Copyright\n\n//go:build (unix && !extra) || never\n\npackage m\nfunc OnUnix() {}\n",
            ),
            ("new.go", "//go:build go1.99\n\npackage m\nfunc Later() {}\n"),
            ("internal/x/x.go", "package x\nfunc Inside() {}\n"),
            ("cmd/tool/main.go", "package main\nfunc Tool() {}\n"),
            ("testdata/t.go", "package t\nfunc Data() {}\n"),
            ("sub/other/o.go", "package other\nfunc Nested() {}\n"),
            ("pkg/p.go", "package p\ntype T struct{ A, b int }\nfunc (t *T) M() {}\n"),
        ],
        GoModule {
            nested: ["sub".to_owned()].into(),
            tags: go_target_tags("linux", "amd64"),
            ..GoModule::new("example.com/m", "")
        },
    );
    assert_eq!(
        paths(&snapshot),
        [
            "m",
            "m.OnLinux",
            "m.OnUnix",
            "m.Shown",
            "m/pkg",
            "m/pkg.T",
            "m/pkg.T.A",
            "m/pkg.T.M"
        ]
    );
}

#[test]
fn an_embedded_field_promotes_and_a_shallower_name_wins() {
    let snapshot = module(
        "package m
type base struct { Name string; Depth int }
func (b *base) Run(n int) error { return nil }
type Outer struct { *base; Depth string }
type Unknown struct { http.Client }
",
    );
    assert_eq!(
        paths(&snapshot),
        [
            "m",
            "m.Outer",
            "m.Outer.Depth",
            "m.Unknown",
            "m.Unknown.Client",
            "m.Outer.Name",
            "m.Outer.Run"
        ]
    );
    assert_eq!(
        slot(&snapshot, "m.Outer", "underlying"),
        "struct { *@{example.com/m.base}; Depth string }"
    );
    assert_eq!(
        slot(&snapshot, "m.base.Run", "receiver"),
        "*@{example.com/m.base}"
    );
}

#[test]
fn an_embedded_type_of_a_dependency_is_a_gap() {
    let snapshot = module("package m\nimport \"net/http\"\ntype Client struct { *http.Client }\n");
    let gaps = &snapshot.distributions[0].gaps;
    assert_eq!(gaps[0].reason, GapReason::ExternalNames);
    assert_eq!(gaps[0].detail, "net/http.Client");
    assert_eq!(
        slot(&snapshot, "m.Client.Client", "type"),
        "*@{net/http.Client}"
    );
}

#[test]
fn a_type_has_one_spelling() {
    let snapshot = module(
        "package m
import ( \"io\"; alias \"example.com/dep/v2\" )
type List[T any, K interface{ ~string | ~int }] struct { next *List[T, K]; items []T; Tag byte `json:\"tag\"` }
type Reader interface { io.Reader; Close() (err error); Apply(f func(a, b int) (n int)) }
func F[T comparable](a, b int, _ rune, rest ...T) (n int, err error) { return }
func Channels(a <-chan int, b chan<- (string), c chan struct{}, d map[string][2]interface{}) {}
func G() (alias.Thing) { return nil }
type Renamed = List[int, string]
type Copy List[int, string]
",
    );
    let is = |path: &str, name: &str, expected: &str| {
        assert_eq!(slot(&snapshot, path, name), expected, "{path} {name}");
    };
    is("m.List", "type-parameters[0].bounds", "any");
    is(
        "m.List",
        "type-parameters[1].bounds",
        "interface { ~int | ~string }",
    );
    is(
        "m.List",
        "underlying",
        "struct { next *@{example.com/m.List}[T, K]; items []T; Tag uint8 \"json:\\\"tag\\\"\" }",
    );
    is("m.List.Tag", "tag", "\"json:\\\"tag\\\"\"");
    is(
        "m.Reader",
        "underlying",
        "interface { Apply(func(int, int) int); Close() error; @{io.Reader} }",
    );
    is("m.Reader", "bases[@{io.Reader}].type", "@{io.Reader}");
    is("m.F", "parameters[1].name", "b");
    is("m.F", "parameters[2].name", "none");
    is("m.F", "parameters[2].type", "int32");
    is("m.F", "parameters[3].type", "...T");
    is("m.F", "returns", "(int, error)");
    is("m.Channels", "parameters[0].type", "<-chan int");
    is("m.Channels", "parameters[1].type", "chan<- string");
    is("m.Channels", "parameters[2].type", "chan struct{}");
    is("m.Channels", "parameters[3].type", "map[string][2]any");
    is("m.G", "returns", "@{example.com/dep/v2.Thing}");
    is("m.Renamed", "type", "@{example.com/m.List}[int, string]");
    is(
        "m.Copy",
        "underlying",
        "struct { next *@{example.com/m.List}[int, string]; items []int; Tag uint8 \"json:\\\"tag\\\"\" }",
    );
}

#[test]
fn constants_are_exact_and_typed() {
    let snapshot = module(
        "package m
import \"time\"
type Level uint8
const ( Low Level = iota + 1; Mid; _; High )
const ( KB = 1 << (10 * (iota + 1)); MB )
const Ratio = 1.0 / 3
const Rounded float64 = 0.1
const Quotient = 7 / 2
const Letter = 'a' + 1
const Text = \"a\" + `b\\n`
const Yes = KB > 1
const Wait = 2 * time.Second
const Mask = ^uint8(1)
const Size = len(Text)
const TooBig int8 = 200
var Inferred = 1
var Declared []string
",
    );
    let is = |name: &str, ty: &str, value: &str| {
        let path = format!("m.{name}");
        assert_eq!(slot(&snapshot, &path, "type"), ty, "{name}");
        assert_eq!(slot(&snapshot, &path, "value"), value, "{name}");
    };
    is("Low", "@{example.com/m.Level}", "1");
    is("Mid", "@{example.com/m.Level}", "2");
    is("High", "@{example.com/m.Level}", "4");
    is("MB", "untyped int", "1048576");
    is("Ratio", "untyped float", "1/3");
    is("Rounded", "float64", "3602879701896397/36028797018963968");
    is("Quotient", "untyped int", "3");
    is("Letter", "untyped rune", "98");
    is("Text", "untyped string", "\"ab\\\\n\"");
    is("Yes", "untyped bool", "true");
    is("Wait", "?", "?");
    is("Mask", "uint8", "254");
    is("Size", "int", "4");
    is("TooBig", "int8", "?");
    assert_eq!(slot(&snapshot, "m.Inferred", "type"), "?");
    assert_eq!(slot(&snapshot, "m.Declared", "type"), "[]string");
}

#[test]
fn a_type_implements_an_interface_by_its_method_set() {
    let snapshot = module(
        "package m
type Shape interface { Area() float64; name() string }
type Circle struct{}
func (c *Circle) Area() float64 { return 0 }
func (Circle) name() string { return \"\" }
type Square struct{}
func (Square) Area() int { return 0 }
func (Square) name() string { return \"\" }
",
    );
    let base = "bases[@{example.com/m.Shape}].type";
    assert_eq!(slot(&snapshot, "m.Circle", base), "@{example.com/m.Shape}");
    assert_eq!(slot(&snapshot, "m.Square", base), "none");
}

#[test]
fn a_constant_that_many_ways_lead_to_is_followed_once() {
    let numbers: String = (1..60)
        .map(|n| format!("const a{n} = a{0} + a{0}\n", n - 1))
        .collect();
    let texts: String = (1..60)
        .map(|n| format!("const s{n} = s{0} + s{0}\n", n - 1))
        .collect();
    let snapshot = module(&format!(
        "package m\nconst a0 = 1\n{numbers}const s0 = \"x\"\n{texts}const Few = a20\nconst Long = s59\n"
    ));
    assert_eq!(slot(&snapshot, "m.Few", "value"), "1048576");
    assert_eq!(slot(&snapshot, "m.Long", "value"), "?");
}

/// An analysis read back from a store holds results and no source.
#[test]
fn an_analysis_without_source_has_a_gap_and_no_members() {
    let without = snap(&[], GoModule::new("example.com/m", ""));
    assert!(without.distributions[0].members.is_empty());
    assert_eq!(
        without.distributions[0].gaps[0].reason,
        GapReason::MissingSource
    );
    let with = module("package m\nfunc F() {}\n");
    assert!(with.distributions[0].gaps.is_empty());
    assert!(!assess(&with, &without).is_known_break());
}

/// The library does not put arguments into a generic alias.
#[test]
fn a_method_with_a_generic_alias_leaves_the_interface_open() {
    let snapshot = module(
        "package m\ntype L[T any] = []T\ntype I interface{ M() []int }\n\
         type S struct{}\nfunc (S) M() L[int] { return nil }\n\
         type O struct{}\nfunc (O) M() string { return \"\" }\n",
    );
    let base = "bases[@{example.com/m.I}].type";
    assert_eq!(
        slots(&snapshot, "m.S").get(base).map(String::as_str),
        Some("?")
    );
    assert_eq!(slots(&snapshot, "m.O").get(base), None);
}

#[test]
fn a_build_constraint_can_follow_a_block_comment() {
    let at = |header: &str| {
        let text = format!("{header}\npackage m\nfunc F() {{}}\n");
        let files = [("m.go", "package m\n"), ("f.go", text.as_str())];
        paths(&snap(&files, GoModule::new("example.com/m", "")))
    };
    let off = ["m"];
    let on = ["m", "m.F"];
    assert_eq!(at("/* Copyright */\n//go:build windows\n"), off);
    assert_eq!(
        at("/*\n Copyright\n*/\n\n// A note.\n//go:build windows\n"),
        off
    );
    assert_eq!(at("/* a */ /* b\n*/ // c\n//go:build windows\n"), off);
    assert_eq!(at("/* Copyright */\n//go:build linux\n"), on);
    assert_eq!(at("/*\n//go:build windows\n*/\n"), on);
}

#[test]
fn a_new_variadic_parameter_matters_to_an_interface_and_not_to_a_call() {
    let at = |more: &str| {
        module(&format!(
            "package m\nfunc Do(r string{more}) {{}}\n\
             type C struct{{}}\nfunc (C) Do(r string{more}) {{}}\n\
             type S interface {{ m(); Do(r string{more}) }}\n"
        ))
    };
    let assessment = assess(&at(""), &at(", o ...int"));
    let verdicts = |path: &str| -> BTreeSet<Verdict> {
        assessment.distributions[0]
            .judgements
            .iter()
            .filter(|j| match &j.change {
                ApiChange::SlotChanged { member, slot, .. } => {
                    member.path == path && slot.root() == "parameters" && slot.leaf() == "type"
                }
                _ => false,
            })
            .map(|j| j.verdict)
            .collect()
    };
    let one = |verdict: Verdict| BTreeSet::from([verdict]);
    assert_eq!(verdicts("example.com/m.Do"), one(Verdict::Compatible));
    assert_eq!(verdicts("example.com/m.C.Do"), one(Verdict::Unknown));
    // Nothing else implements a sealed interface, and a value of it is still assigned.
    assert_eq!(verdicts("example.com/m.S.Do"), one(Verdict::Unknown));
}
