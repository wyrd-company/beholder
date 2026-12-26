//! Public API snapshots of TypeScript packages.

use std::collections::BTreeMap;

use beholder::api::{
    snapshot, Access, ApiMember, ApiSnapshot, ContextSpec, DistributionKey, DistributionSpec,
    Evidence, GapReason, Layout, ModuleMode, SlotClass, TypeScriptEntry, TypeScriptPackage,
};
use beholder::walk::SourceFile;

fn snap(files: &[(&str, &str)], layout: TypeScriptPackage) -> ApiSnapshot {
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
                key: DistributionKey::new("p", None),
                layout: Layout::TypeScript(layout),
            }],
        },
    )
}

fn module(text: &str) -> ApiSnapshot {
    snap(&[("p.ts", text)], TypeScriptPackage::new("p", "p.ts"))
}

fn paths(snapshot: &ApiSnapshot) -> Vec<String> {
    let mut out: Vec<String> = snapshot.distributions[0]
        .members
        .iter()
        .flat_map(|m| m.paths.clone())
        .map(|p| p.trim_start_matches("import:").to_owned())
        .collect();
    out.sort();
    out
}

fn member<'s>(snapshot: &'s ApiSnapshot, path: &str) -> &'s ApiMember {
    let path = format!("import:{path}");
    snapshot.distributions[0]
        .members
        .iter()
        .find(|m| m.paths.contains(&path))
        .unwrap_or_else(|| panic!("no member {path}: {:#?}", paths(snapshot)))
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

fn slot(snapshot: &ApiSnapshot, path: &str, slot: &str) -> String {
    slots(snapshot, path)
        .get(slot)
        .cloned()
        .unwrap_or_else(|| "none".to_owned())
}

#[test]
fn membership_follows_exports_through_modules() {
    let snapshot = snap(
        &[
            (
                "src/index.ts",
                "export * from './shapes.js';\nexport { hidden as shown } from './shapes.js';\nexport * as tools from './tools/index.js';\nimport { Shape } from './shapes.js';\nexport type { Shape as Alias };\nexport { join } from 'node:path';\nexport default class Main { static make(): Main { return new Main(); } }\nfunction secret() {}\n",
            ),
            (
                "src/shapes.ts",
                "export interface Shape { area(): number }\nexport function hidden(): void {}\nexport class Circle implements Shape {\n  private r = 1; #x = 2; protected scale = 1;\n  constructor(readonly name: string, private code: number) {}\n  area(): number { return 1; }\n  get size(): number { return 1; }\n}\nexport default 1;\n",
            ),
            ("src/tools/index.ts", "export namespace util.deep { export const x: number = 1; const y = 2; }\n"),
        ],
        TypeScriptPackage::new("p", "src/index.ts"),
    );
    assert_eq!(
        paths(&snapshot),
        [
            "p",
            "p#Alias",
            "p#Alias.area",
            "p#Circle",
            "p#Circle.area",
            "p#Circle.name",
            "p#Circle.scale",
            "p#Circle.size",
            "p#Shape",
            "p#Shape.area",
            "p#default",
            "p#default.static:make",
            "p#hidden",
            "p#join",
            "p#shown",
            "p#tools",
            "p#tools.util",
            "p#tools.util.deep",
            "p#tools.util.deep.x",
        ]
    );
    assert_eq!(
        member(&snapshot, "p#Alias").entity.path,
        "\"src/shapes.ts\"#Shape"
    );
    assert_eq!(member(&snapshot, "p#Circle.scale").access, Access::Subtypes);
    assert_eq!(member(&snapshot, "p#join").entity.path, "node:path#join");
}

#[test]
fn a_type_has_one_spelling() {
    let is = |written: &str, expected: &str| {
        let snapshot = module(&format!(
            "interface Local {{ a: string }}\nexport type X<T, K extends keyof T = keyof T> = {written};\n"
        ));
        assert_eq!(slot(&snapshot, "p#X", "type"), expected, "{written}");
    };
    is("Array<string | number>", "(number | string)[]");
    is("ReadonlyArray<T>[]", "(readonly T[])[]");
    is("readonly T[] | null", "null | readonly T[]");
    is("| 'b' | ('a')", "\"a\" | \"b\"");
    is(
        "(string | null) & Local",
        "(null | string) & @{\"p.ts\"#Local}",
    );
    is(
        "{ b?: T, readonly 'a': string; 'x-y'(n: number): void }",
        "{ readonly a: string; b?: T; \"x-y\"(n: number): void }",
    );
    is(
        "(this: Local, ...rest: T[]) => asserts rest is T[]",
        "(this: @{\"p.ts\"#Local}, ...rest: T[]) => asserts rest is T[]",
    );
    is(
        "abstract new <U extends T = T>(x?: U) => U",
        "abstract new <U extends T = T>(x?: U) => U",
    );
    is(
        "T extends (infer U)[] ? U : never",
        "T extends (infer U)[] ? U : never",
    );
    is(
        "T extends (...a: infer A) => infer R ? [A, R] : never",
        "T extends (...a: infer A) => infer R ? [A, R] : never",
    );
    is(
        "{ -readonly [P in keyof T]-?: T[P] }",
        "{ -readonly [P in keyof T]-?: T[P] }",
    );
    is("{ [key: string]: bigint }", "{ [key: string]: bigint }");
    is(
        "[a: string, b?: number, ...c: T[]]",
        "[a: string, b?: number, ...c: T[]]",
    );
    is("Local['a']", "@{\"p.ts\"#Local}[\"a\"]");
    is("`on${string}`", "`on${string}`");
    is(
        "Promise<Local>",
        "@{typescript/lib/lib.es5.d.ts#Promise}<@{\"p.ts\"#Local}>",
    );
    is("import('./p.js').X", "@{\"p.ts\"#X}");
}

#[test]
fn a_function_states_its_overloads_modes_and_unknown_inference() {
    let snapshot = module(
        "export function f(a: string): string;
export function f(a: number, b?: string): number;
export function f(a: any, b?: any): any { return a; }
export function g(first = 1, { x }: { x: number }, last: string = 'a', ...rest: number[]) { return 1; }
export const inferred = 1;
",
    );
    assert_eq!(
        slots(&snapshot, "p#f"),
        [
            ("overloads[0].parameters[0].name", "a"),
            ("overloads[0].parameters[0].type", "string"),
            ("overloads[0].returns", "string"),
            ("overloads[1].parameters[0].name", "a"),
            ("overloads[1].parameters[0].type", "number"),
            ("overloads[1].parameters[1].mode", "optional"),
            ("overloads[1].parameters[1].name", "b"),
            ("overloads[1].parameters[1].type", "string"),
            ("overloads[1].returns", "number"),
        ]
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
        .into()
    );
    let g = slots(&snapshot, "p#g");
    assert_eq!(g["parameters[0].type"], "?");
    assert!(!g.contains_key("parameters[0].mode"));
    assert!(!g.contains_key("parameters[1].name"));
    assert_eq!(g["parameters[2].mode"], "optional");
    assert_eq!(g["parameters[3].mode"], "rest");
    assert_eq!(g["returns"], "?");
    let inferred = &member(&snapshot, "p#inferred").signatures[0].slots[1];
    assert_eq!(inferred.class, SlotClass::InferredType);
    assert_eq!(inferred.evidence, Evidence::Unknown);
}

#[test]
fn a_class_and_a_merged_interface_state_their_shape() {
    let snapshot = module(
        "export abstract class A<T> extends Error implements I<T> {
  protected constructor(a: T);
  abstract run?(): void;
  static readonly kind: string;
  get v(): string; set v(x: string | number);
}
export class Plain {}
export class Derived extends Plain {}
export interface I<T> { (x: T): void; new (x: T): I<T>; [k: string]: unknown; m(x: 1): void }
export interface I<T> { m(x: 2): void; readonly p?: T }
",
    );
    let a = slots(&snapshot, "p#A");
    assert_eq!(a["constructors[0].access"], "protected");
    assert_eq!(a["constructors[0].parameters[0].type"], "T");
    assert_eq!(a["bases[@{\"p.ts\"#I}<T>].type"], "@{\"p.ts\"#I}<T>");
    assert_eq!(a["modifiers[abstract]"], "abstract");
    assert_eq!(
        slot(&snapshot, "p#A.run", "modifiers[optional]"),
        "optional"
    );
    assert_eq!(slot(&snapshot, "p#A.v", "get.type"), "string");
    assert_eq!(slot(&snapshot, "p#A.v", "set.type"), "number | string");
    assert_eq!(
        slot(&snapshot, "p#A.static:kind", "modifiers[static]"),
        "static"
    );
    assert!(slots(&snapshot, "p#Plain").is_empty());
    assert_eq!(slot(&snapshot, "p#Derived", "constructors[0]"), "?");
    let i = slots(&snapshot, "p#I");
    assert_eq!(i["call-signatures[0].parameters[0].type"], "T");
    assert_eq!(i["construct-signatures[0].returns"], "@{\"p.ts\"#I}<T>");
    assert_eq!(i["index-signatures[0].parameters[0].type"], "string");
    // The later declaration's overloads come first.
    assert_eq!(
        slot(&snapshot, "p#I.m", "overloads[0].parameters[0].type"),
        "2"
    );
    assert_eq!(slot(&snapshot, "p#I.p", "modifiers[readonly]"), "readonly");
}

#[test]
fn a_declaration_that_does_not_parse_in_full_is_unknown() {
    // The grammar has no type arguments after an import type.
    let snapshot = module(
        "export type X = import('./p.js').Y<string>;\nexport type Y<T> = T;\nexport type Z = string;\n",
    );
    assert_eq!(slot(&snapshot, "p#X", "type"), "?");
    assert_eq!(slot(&snapshot, "p#Z", "type"), "string");
    assert_eq!(
        snapshot.distributions[0].gaps[0].reason,
        GapReason::ParseError
    );
}

#[test]
fn an_enum_member_has_its_value() {
    let snapshot = module(
        "export enum E { A, B = 5, C, D = B | 8, S = 'x', T = `y`, L = 'abc'.length, U = -1 }\n",
    );
    for (name, value) in [
        ("A", "0"),
        ("B", "5"),
        ("C", "6"),
        ("D", "13"),
        ("S", "\"x\""),
        ("T", "\"y\""),
        ("L", "?"),
        ("U", "-1"),
    ] {
        assert_eq!(
            slot(&snapshot, &format!("p#E.{name}"), "value"),
            value,
            "{name}"
        );
    }
}

#[test]
fn a_declaration_file_exports_every_declaration_until_it_names_its_exports() {
    let implicit = snap(
        &[(
            "p.d.ts",
            "interface A { x }\nexport declare const b: number;\ndeclare function c(y);\n",
        )],
        TypeScriptPackage::new("p", "p.d.ts"),
    );
    assert_eq!(paths(&implicit), ["p", "p#A", "p#A.x", "p#b", "p#c"]);
    assert_eq!(slot(&implicit, "p#A.x", "type"), "any");
    assert_eq!(slot(&implicit, "p#c", "returns"), "any");
    let named = snap(
        &[(
            "p.d.ts",
            "interface A {}\nexport declare const b: A;\nexport {};\n",
        )],
        TypeScriptPackage::new("p", "p.d.ts"),
    );
    assert_eq!(paths(&named), ["p", "p#b"]);
}

#[test]
fn an_ambient_module_is_an_entry_by_its_name() {
    let entry = TypeScriptEntry {
        mode: ModuleMode::Import,
        specifier: "@scope/name".to_owned(),
        file: "index.d.ts".to_owned(),
        ambient: true,
    };
    let snapshot = snap(
        &[(
            "index.d.ts",
            "declare module '@scope/name' { export function read(): string; }\n",
        )],
        TypeScriptPackage {
            entries: vec![entry],
            paths: Vec::new(),
        },
    );
    assert_eq!(paths(&snapshot), ["@scope/name", "@scope/name#read"]);
}

#[test]
fn what_other_modules_can_add_is_a_gap() {
    let snapshot = module(
        "export * from 'react';\nexport { gone } from './p.js';\nexport * from './missing.js';\n",
    );
    let gaps: Vec<(GapReason, &str)> = snapshot.distributions[0]
        .gaps
        .iter()
        .map(|g| (g.reason, g.detail.as_str()))
        .collect();
    assert_eq!(
        gaps,
        [
            (GapReason::ExternalNames, "./missing.js"),
            (GapReason::ExternalNames, "react"),
            (GapReason::UnresolvedExport, "gone"),
        ]
    );
}

#[test]
fn modules_that_export_each_other_are_followed_once() {
    let files: Vec<(String, String)> = (0..40)
        .map(|n| {
            let stars: String = (0..40)
                .map(|m| format!("export * from './m{m}.js';\n"))
                .collect();
            (
                format!("m{n}.ts"),
                format!("{stars}export const c{n}: number = 1;\n"),
            )
        })
        .collect();
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let snapshot = snap(&files, TypeScriptPackage::new("p", "m0.ts"));
    assert_eq!(paths(&snapshot).len(), 41);
}

#[test]
fn an_enum_member_far_from_an_initializer_has_its_value() {
    let members: String = (0..200).map(|n| format!("M{n}, ")).collect();
    let twice: String = (1..60)
        .map(|n| format!("T{n} = T{0} | T{0}, ", n - 1))
        .collect();
    let snapshot = module(&format!(
        "export enum E {{ {members} }}\nexport enum F {{ T0 = 1, {twice} }}\n"
    ));
    assert_eq!(slot(&snapshot, "p#E.M199", "value"), "199");
    assert_eq!(slot(&snapshot, "p#F.T20", "value"), "1");
}

#[test]
fn a_destructured_export_and_a_global_block_are_stated() {
    let snapshot = module(
        "const o = { a: 1, b: [2] };\nexport const { a, b: [c] } = o;\ndeclare global { interface G {} }\n",
    );
    assert_eq!(paths(&snapshot), ["p", "p#a", "p#c"]);
    assert_eq!(slot(&snapshot, "p#a", "type"), "?");
    assert_eq!(
        snapshot.distributions[0].gaps[0].reason,
        GapReason::GlobalDeclaration
    );
}

/// The signature contract sorts them by key type.
#[test]
fn index_signatures_have_one_order() {
    let one = module("export interface I { [k: string]: unknown; [i: number]: string }\n");
    let other = module("export interface I { [i: number]: string; [k: string]: unknown }\n");
    assert_eq!(slots(&one, "p#I"), slots(&other, "p#I"));
    assert_eq!(
        slots(&one, "p#I")["index-signatures[0].parameters[0].type"],
        "number"
    );
}

/// The paths that give a consumer a type and no value.
fn type_only(files: &[(&str, &str)]) -> Vec<String> {
    let snapshot = snap(files, TypeScriptPackage::new("p", "p.ts"));
    let mut out: Vec<String> = snapshot.distributions[0]
        .members
        .iter()
        .flat_map(|m| &m.signatures)
        .flat_map(|s| &s.slots)
        .filter(|s| s.path.root() == "type-only")
        .map(|s| s.path.to_string())
        .collect();
    out.sort();
    out
}

#[test]
fn a_value_that_is_exported_as_a_type_says_so() {
    let class = ("a.ts", "export class A {}\nexport interface I {}\n");
    let at = |text: &str| type_only(&[("p.ts", text), class]);
    let marked = ["type-only[import:p#A]"];
    for text in [
        "export type { A, I } from './a.js';",
        "export { type A, type I } from './a.js';",
        "export type * from './a.js';",
        "import type { A } from './a.js';\nexport { A };",
        "import { type A } from './a.js';\nexport { A };",
        "import { A } from './a.js';\nexport type { A };",
    ] {
        assert_eq!(at(text), marked, "{text}");
    }
    for text in [
        "export { A, I } from './a.js';",
        "export * from './a.js';",
        "export type * from './a.js';\nexport * from './a.js';",
        "import { A } from './a.js';\nexport { A };",
        "export type { I } from './a.js';",
    ] {
        assert!(at(text).is_empty(), "{text}");
    }
    assert_eq!(
        at("export type * as ns from './a.js';"),
        ["type-only[import:p#ns]"]
    );
    // What a module of the package marks holds for one that re-exports it.
    let through = [
        ("p.ts", "export * from './b.js';\n"),
        ("b.ts", "export type { A } from './a.js';\n"),
        class,
    ];
    assert_eq!(type_only(&through), marked);
    // One way with a value is enough.
    let both = [
        ("p.ts", "export * from './b.js';\nexport * from './c.js';\n"),
        ("b.ts", "export type * from './a.js';\n"),
        ("c.ts", "export * from './a.js';\n"),
        class,
    ];
    assert!(type_only(&both).is_empty());
    // Whether a dependency's name has a value is not in the source.
    let external = [("p.ts", "export type { X } from 'dep';\n")];
    assert_eq!(type_only(&external), ["type-only[import:p#X]"]);
}

/// The grammar reads the `type` of `export type *` as an error.
#[test]
fn a_type_only_star_is_no_parse_error() {
    let gaps = |text: &str| {
        let files = [("p.ts", text), ("a.ts", "export interface I {}\n")];
        let snapshot = snap(&files, TypeScriptPackage::new("p", "p.ts"));
        let gaps = snapshot.distributions[0].gaps.iter();
        gaps.map(|gap| gap.reason).collect::<Vec<_>>()
    };
    assert_eq!(gaps("export type * from './a.js';\n"), []);
    assert_eq!(gaps("export type * as ns from './a.js';\n"), []);
    for broken in [
        "export typo * from './a.js';\n",
        "export type * from './a.js';\nexport class {{ }\n",
    ] {
        assert_eq!(gaps(broken), [GapReason::ParseError], "{broken}");
    }
}
