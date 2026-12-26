//! The standard library's names, as far as signatures use them.
//!
//! The standard library's source is not in an analysis, and one item has several
//! paths: `core::option::Option` and `std::option::Option` are one type. This
//! table gives the path at the item's definition for the items whose public path
//! is another one, and the crate that defines each public module.

/// Public path below the crate, then the path at the definition.
const MOVED: &[(&str, &str)] = &[
    ("cmp::Reverse", "core::cmp::Reverse"),
    (
        "collections::BTreeMap",
        "alloc::collections::btree::map::BTreeMap",
    ),
    (
        "collections::btree_map::BTreeMap",
        "alloc::collections::btree::map::BTreeMap",
    ),
    (
        "collections::BTreeSet",
        "alloc::collections::btree::set::BTreeSet",
    ),
    (
        "collections::btree_set::BTreeSet",
        "alloc::collections::btree::set::BTreeSet",
    ),
    (
        "collections::BinaryHeap",
        "alloc::collections::binary_heap::BinaryHeap",
    ),
    (
        "collections::LinkedList",
        "alloc::collections::linked_list::LinkedList",
    ),
    (
        "collections::VecDeque",
        "alloc::collections::vec_deque::VecDeque",
    ),
    (
        "collections::HashMap",
        "std::collections::hash::map::HashMap",
    ),
    (
        "collections::hash_map::HashMap",
        "std::collections::hash::map::HashMap",
    ),
    (
        "collections::HashSet",
        "std::collections::hash::set::HashSet",
    ),
    (
        "collections::hash_set::HashSet",
        "std::collections::hash::set::HashSet",
    ),
    (
        "collections::hash_map::RandomState",
        "std::hash::random::RandomState",
    ),
    (
        "collections::hash_map::DefaultHasher",
        "std::hash::random::DefaultHasher",
    ),
    ("hash::RandomState", "std::hash::random::RandomState"),
    ("hash::DefaultHasher", "std::hash::random::DefaultHasher"),
    ("borrow::Cow", "alloc::borrow::Cow"),
    ("borrow::ToOwned", "alloc::borrow::ToOwned"),
    ("error::Error", "core::error::Error"),
    ("ffi::CStr", "core::ffi::c_str::CStr"),
    ("ffi::CString", "alloc::ffi::c_str::CString"),
    ("ffi::OsStr", "std::ffi::os_str::OsStr"),
    ("ffi::OsString", "std::ffi::os_str::OsString"),
    ("future::Future", "core::future::future::Future"),
    (
        "future::IntoFuture",
        "core::future::into_future::IntoFuture",
    ),
    ("io::Error", "std::io::error::Error"),
    ("io::ErrorKind", "std::io::error::ErrorKind"),
    ("io::Result", "std::io::error::Result"),
    (
        "iter::DoubleEndedIterator",
        "core::iter::traits::double_ended::DoubleEndedIterator",
    ),
    (
        "iter::ExactSizeIterator",
        "core::iter::traits::exact_size::ExactSizeIterator",
    ),
    ("iter::Extend", "core::iter::traits::collect::Extend"),
    (
        "iter::FromIterator",
        "core::iter::traits::collect::FromIterator",
    ),
    (
        "iter::FusedIterator",
        "core::iter::traits::marker::FusedIterator",
    ),
    (
        "iter::IntoIterator",
        "core::iter::traits::collect::IntoIterator",
    ),
    ("iter::Iterator", "core::iter::traits::iterator::Iterator"),
    ("iter::Product", "core::iter::traits::accum::Product"),
    ("iter::Sum", "core::iter::traits::accum::Sum"),
    ("net::IpAddr", "core::net::ip_addr::IpAddr"),
    ("net::Ipv4Addr", "core::net::ip_addr::Ipv4Addr"),
    ("net::Ipv6Addr", "core::net::ip_addr::Ipv6Addr"),
    ("net::SocketAddr", "core::net::socket_addr::SocketAddr"),
    ("net::TcpListener", "std::net::tcp::TcpListener"),
    ("net::TcpStream", "std::net::tcp::TcpStream"),
    (
        "num::ParseFloatError",
        "core::num::dec2flt::ParseFloatError",
    ),
    ("num::ParseIntError", "core::num::error::ParseIntError"),
    ("num::TryFromIntError", "core::num::error::TryFromIntError"),
    ("num::NonZero", "core::num::nonzero::NonZero"),
    ("num::NonZeroU8", "core::num::nonzero::NonZeroU8"),
    ("num::NonZeroU16", "core::num::nonzero::NonZeroU16"),
    ("num::NonZeroU32", "core::num::nonzero::NonZeroU32"),
    ("num::NonZeroU64", "core::num::nonzero::NonZeroU64"),
    ("num::NonZeroUsize", "core::num::nonzero::NonZeroUsize"),
    ("ops::Add", "core::ops::arith::Add"),
    ("ops::AddAssign", "core::ops::arith::AddAssign"),
    ("ops::Sub", "core::ops::arith::Sub"),
    ("ops::SubAssign", "core::ops::arith::SubAssign"),
    ("ops::Mul", "core::ops::arith::Mul"),
    ("ops::MulAssign", "core::ops::arith::MulAssign"),
    ("ops::Div", "core::ops::arith::Div"),
    ("ops::DivAssign", "core::ops::arith::DivAssign"),
    ("ops::Rem", "core::ops::arith::Rem"),
    ("ops::RemAssign", "core::ops::arith::RemAssign"),
    ("ops::Neg", "core::ops::arith::Neg"),
    ("ops::Not", "core::ops::bit::Not"),
    ("ops::BitAnd", "core::ops::bit::BitAnd"),
    ("ops::BitAndAssign", "core::ops::bit::BitAndAssign"),
    ("ops::BitOr", "core::ops::bit::BitOr"),
    ("ops::BitOrAssign", "core::ops::bit::BitOrAssign"),
    ("ops::BitXor", "core::ops::bit::BitXor"),
    ("ops::BitXorAssign", "core::ops::bit::BitXorAssign"),
    ("ops::Shl", "core::ops::bit::Shl"),
    ("ops::ShlAssign", "core::ops::bit::ShlAssign"),
    ("ops::Shr", "core::ops::bit::Shr"),
    ("ops::ShrAssign", "core::ops::bit::ShrAssign"),
    ("ops::AsyncFn", "core::ops::async_function::AsyncFn"),
    ("ops::AsyncFnMut", "core::ops::async_function::AsyncFnMut"),
    ("ops::AsyncFnOnce", "core::ops::async_function::AsyncFnOnce"),
    ("ops::Bound", "core::ops::range::Bound"),
    ("ops::ControlFlow", "core::ops::control_flow::ControlFlow"),
    ("ops::Deref", "core::ops::deref::Deref"),
    ("ops::DerefMut", "core::ops::deref::DerefMut"),
    ("ops::Drop", "core::ops::drop::Drop"),
    ("ops::Fn", "core::ops::function::Fn"),
    ("ops::FnMut", "core::ops::function::FnMut"),
    ("ops::FnOnce", "core::ops::function::FnOnce"),
    ("ops::Index", "core::ops::index::Index"),
    ("ops::IndexMut", "core::ops::index::IndexMut"),
    ("ops::Range", "core::ops::range::Range"),
    ("ops::RangeBounds", "core::ops::range::RangeBounds"),
    ("ops::RangeFrom", "core::ops::range::RangeFrom"),
    ("ops::RangeFull", "core::ops::range::RangeFull"),
    ("ops::RangeInclusive", "core::ops::range::RangeInclusive"),
    ("ops::RangeTo", "core::ops::range::RangeTo"),
    (
        "ops::RangeToInclusive",
        "core::ops::range::RangeToInclusive",
    ),
    ("process::Command", "std::process::Command"),
    ("ptr::NonNull", "core::ptr::non_null::NonNull"),
    ("rc::Rc", "alloc::rc::Rc"),
    ("rc::Weak", "alloc::rc::Weak"),
    ("slice::Iter", "core::slice::iter::Iter"),
    ("slice::IterMut", "core::slice::iter::IterMut"),
    ("str::FromStr", "core::str::traits::FromStr"),
    ("str::Chars", "core::str::iter::Chars"),
    ("str::Utf8Error", "core::str::error::Utf8Error"),
    ("sync::Arc", "alloc::sync::Arc"),
    ("sync::Weak", "alloc::sync::Weak"),
    ("sync::Barrier", "std::sync::barrier::Barrier"),
    ("sync::Condvar", "std::sync::poison::condvar::Condvar"),
    ("sync::LazyLock", "std::sync::lazy_lock::LazyLock"),
    ("sync::Mutex", "std::sync::poison::mutex::Mutex"),
    ("sync::MutexGuard", "std::sync::poison::mutex::MutexGuard"),
    ("sync::Once", "std::sync::poison::once::Once"),
    ("sync::OnceLock", "std::sync::once_lock::OnceLock"),
    ("sync::PoisonError", "std::sync::poison::PoisonError"),
    ("sync::RwLock", "std::sync::poison::rwlock::RwLock"),
    (
        "sync::RwLockReadGuard",
        "std::sync::poison::rwlock::RwLockReadGuard",
    ),
    (
        "sync::RwLockWriteGuard",
        "std::sync::poison::rwlock::RwLockWriteGuard",
    ),
    ("task::Context", "core::task::wake::Context"),
    ("task::Poll", "core::task::poll::Poll"),
    ("task::Waker", "core::task::wake::Waker"),
    ("vec::IntoIter", "alloc::vec::into_iter::IntoIter"),
];

/// The crate that defines the items of a public module, for the items [`MOVED`]
/// does not list.
const MODULES: &[(&str, &str)] = &[
    ("alloc", "core"),
    ("any", "core"),
    ("array", "core"),
    ("ascii", "core"),
    ("borrow", "core"),
    ("boxed", "alloc"),
    ("cell", "core"),
    ("char", "core"),
    ("clone", "core"),
    ("cmp", "core"),
    ("convert", "core"),
    ("default", "core"),
    ("fmt", "core"),
    ("future", "core"),
    ("hash", "core"),
    ("hint", "core"),
    ("iter", "core"),
    ("marker", "core"),
    ("mem", "core"),
    ("num", "core"),
    ("ops", "core"),
    ("option", "core"),
    ("panic", "core"),
    ("pin", "core"),
    ("ptr", "core"),
    ("rc", "alloc"),
    ("result", "core"),
    ("slice", "core"),
    ("str", "core"),
    ("string", "alloc"),
    ("sync::atomic", "core"),
    ("task", "core"),
    ("time::Duration", "core"),
    ("vec", "alloc"),
];

/// The other public modules of `std`, whose items it defines.
const STD_MODULES: &[&str] = &["backtrace", "env", "fs", "os", "path", "thread"];

/// The preludes' types and traits, by their public path. Each entry has the
/// edition that added it.
const PRELUDE: &[(&str, u16)] = &[
    ("borrow::ToOwned", 2015),
    ("boxed::Box", 2015),
    ("clone::Clone", 2015),
    ("cmp::Eq", 2015),
    ("cmp::Ord", 2015),
    ("cmp::PartialEq", 2015),
    ("cmp::PartialOrd", 2015),
    ("convert::AsMut", 2015),
    ("convert::AsRef", 2015),
    ("convert::From", 2015),
    ("convert::Into", 2015),
    ("convert::TryFrom", 2021),
    ("convert::TryInto", 2021),
    ("default::Default", 2015),
    ("future::Future", 2024),
    ("future::IntoFuture", 2024),
    ("iter::DoubleEndedIterator", 2015),
    ("iter::ExactSizeIterator", 2015),
    ("iter::Extend", 2015),
    ("iter::FromIterator", 2021),
    ("iter::IntoIterator", 2015),
    ("iter::Iterator", 2015),
    ("marker::Copy", 2015),
    ("marker::Send", 2015),
    ("marker::Sized", 2015),
    ("marker::Sync", 2015),
    ("marker::Unpin", 2015),
    ("ops::AsyncFn", 2015),
    ("ops::AsyncFnMut", 2015),
    ("ops::AsyncFnOnce", 2015),
    ("ops::Drop", 2015),
    ("ops::Fn", 2015),
    ("ops::FnMut", 2015),
    ("ops::FnOnce", 2015),
    ("option::Option", 2015),
    ("result::Result", 2015),
    ("string::String", 2015),
    ("string::ToString", 2015),
    ("vec::Vec", 2015),
];

/// The standard traits' associated types, for a projection that names no trait.
const ASSOCIATED: &[(&str, &str)] = &[
    ("Item", "core::iter::traits::iterator::Iterator"),
    ("Item", "core::iter::traits::collect::IntoIterator"),
    ("IntoIter", "core::iter::traits::collect::IntoIterator"),
    ("Target", "core::ops::deref::Deref"),
    ("Err", "core::str::traits::FromStr"),
    ("Error", "core::convert::TryFrom"),
    ("Error", "core::convert::TryInto"),
    ("Owned", "alloc::borrow::ToOwned"),
    ("Hasher", "core::hash::BuildHasher"),
    ("Output", "core::future::future::Future"),
    ("IntoFuture", "core::future::into_future::IntoFuture"),
    ("Output", "core::ops::arith::Add"),
    ("Output", "core::ops::arith::Sub"),
    ("Output", "core::ops::arith::Mul"),
    ("Output", "core::ops::arith::Div"),
    ("Output", "core::ops::arith::Rem"),
    ("Output", "core::ops::arith::Neg"),
    ("Output", "core::ops::bit::Not"),
    ("Output", "core::ops::index::Index"),
    ("Output", "core::ops::function::FnOnce"),
];

pub(super) const CRATES: &[&str] = &["alloc", "core", "std"];

/// The path at the definition of a public path that starts with `core`, `alloc` or
/// `std`, and whether the table is sure of it.
pub(super) fn definition(path: &[String]) -> (String, bool) {
    let below = path[1..].join("::");
    if below.is_empty() {
        return (path[0].clone(), true);
    }
    // `std::prelude::v1::Option` and `core::prelude::rust_2024::Option`.
    if let Some(name) = below
        .strip_prefix("prelude::")
        .and_then(|rest| rest.split_once("::"))
        .map(|(_, name)| name)
    {
        if let Some(path) = prelude(name, u16::MAX) {
            return (path, true);
        }
    }
    if let Some((_, moved)) = MOVED.iter().find(|(public, _)| *public == below) {
        return ((*moved).to_owned(), true);
    }
    if MOVED.iter().any(|(_, moved)| *moved == path.join("::")) {
        return (path.join("::"), true);
    }
    // An item of a listed type, such as `std::option::Option::Some`.
    if let Some((public, moved)) = MOVED.iter().find(|(public, _)| {
        below
            .strip_prefix(public)
            .is_some_and(|r| r.starts_with("::"))
    }) {
        return (format!("{moved}{}", &below[public.len()..]), true);
    }
    for (module, owner) in MODULES {
        if below == *module || below.starts_with(&format!("{module}::")) {
            // A submodule's items can be defined deeper than their public path.
            return (format!("{owner}::{below}"), true);
        }
    }
    (format!("std::{below}"), path[0] == "std")
}

/// Whether a path is the one definition of a type or a trait that the tables know.
pub(super) fn is_definition(path: &str) -> bool {
    // An alias has the definition of another type.
    if path == "std::io::error::Result" || path.starts_with("core::num::nonzero::NonZeroU") {
        return false;
    }
    MOVED.iter().any(|(_, moved)| *moved == path)
        || PRELUDE.iter().any(|(public, _)| standard(public) == path)
        || DEFINITIONS.contains(&path)
}

/// Definitions at their public path that no prelude has.
const DEFINITIONS: &[&str] = &[
    "alloc::borrow::Cow",
    "core::any::Any",
    "core::any::TypeId",
    "core::cell::Cell",
    "core::cell::OnceCell",
    "core::cell::Ref",
    "core::cell::RefCell",
    "core::cell::RefMut",
    "core::cell::UnsafeCell",
    "core::cmp::Ordering",
    "core::convert::Infallible",
    "core::fmt::Arguments",
    "core::fmt::Debug",
    "core::fmt::Display",
    "core::fmt::Error",
    "core::fmt::Formatter",
    "core::fmt::Write",
    "core::hash::BuildHasher",
    "core::hash::Hash",
    "core::hash::Hasher",
    "core::marker::PhantomData",
    "core::marker::PhantomPinned",
    "core::mem::ManuallyDrop",
    "core::mem::MaybeUninit",
    "core::num::Wrapping",
    "core::pin::Pin",
    "core::time::Duration",
    "std::fs::File",
    "std::fs::Metadata",
    "std::io::BufRead",
    "std::io::Read",
    "std::io::Seek",
    "std::io::Write",
    "std::path::Path",
    "std::path::PathBuf",
    "std::thread::JoinHandle",
    "std::time::Instant",
    "std::time::SystemTime",
];

/// Whether the table lists an item by this public path.
pub(super) fn is_listed(path: &[String]) -> bool {
    let below = path[1..].join("::");
    if let Some((_, name)) = below
        .strip_prefix("prelude::")
        .and_then(|rest| rest.split_once("::"))
    {
        return prelude(name, u16::MAX).is_some();
    }
    // A module, such as the `fmt` that `pub use std::*` adds, is listed by its items.
    let is_module = |public: &str| {
        public
            .strip_prefix(&below)
            .is_some_and(|rest| rest.starts_with("::"))
    };
    if STD_MODULES.contains(&below.as_str()) {
        return true;
    }
    let listed = |public: &str| public == below || is_module(public);
    MOVED.iter().any(|(public, _)| listed(public))
        || PRELUDE.iter().any(|(public, _)| listed(public))
        || MODULES.iter().any(|(public, _)| listed(public))
}

/// The definition of a prelude name in an edition.
pub(super) fn prelude(name: &str, edition: u16) -> Option<String> {
    PRELUDE
        .iter()
        .find(|(path, since)| *since <= edition && path.rsplit("::").next() == Some(name))
        .map(|(path, _)| standard(path))
}

/// The definition of the trait that a standard derive implements.
pub(super) fn derive(name: &str) -> Option<String> {
    let path = match name {
        "Clone" => "clone::Clone",
        "Copy" => "marker::Copy",
        "Debug" => "fmt::Debug",
        "Default" => "default::Default",
        "Eq" => "cmp::Eq",
        "Hash" => "hash::Hash",
        "Ord" => "cmp::Ord",
        "PartialEq" => "cmp::PartialEq",
        "PartialOrd" => "cmp::PartialOrd",
        _ => return None,
    };
    Some(standard(path))
}

/// The standard traits that have their associated types from a supertrait.
const SUPERTRAITS: &[(&str, &str)] = &[
    (
        "core::iter::traits::double_ended::DoubleEndedIterator",
        "core::iter::traits::iterator::Iterator",
    ),
    (
        "core::iter::traits::exact_size::ExactSizeIterator",
        "core::iter::traits::iterator::Iterator",
    ),
    (
        "core::iter::traits::marker::FusedIterator",
        "core::iter::traits::iterator::Iterator",
    ),
    ("core::ops::deref::DerefMut", "core::ops::deref::Deref"),
    ("core::ops::function::Fn", "core::ops::function::FnOnce"),
    ("core::ops::function::FnMut", "core::ops::function::FnOnce"),
    ("core::ops::index::IndexMut", "core::ops::index::Index"),
];

/// The standard trait that gives a bound an associated type of a name.
pub(super) fn associated(bound: &str, name: &str) -> Option<&'static str> {
    let declaring = SUPERTRAITS
        .iter()
        .find(|(trait_, _)| *trait_ == bound)
        .map_or(bound, |(_, parent)| parent);
    ASSOCIATED
        .iter()
        .find(|(associated, owner)| *associated == name && *owner == declaring)
        .map(|(_, owner)| *owner)
}

fn standard(below: &str) -> String {
    let path: Vec<String> = std::iter::once("std")
        .chain(below.split("::"))
        .map(str::to_owned)
        .collect();
    definition(&path).0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(path: &str) -> String {
        definition(&path.split("::").map(str::to_owned).collect::<Vec<_>>()).0
    }

    #[test]
    fn two_public_paths_of_one_item_have_one_definition() {
        assert_eq!(of("std::option::Option"), of("core::option::Option"));
        assert_eq!(
            of("std::collections::HashMap"),
            of("std::collections::hash_map::HashMap")
        );
        assert_eq!(of("std::vec::Vec"), "alloc::vec::Vec");
        assert_eq!(
            of("core::prelude::rust_2024::Option"),
            "core::option::Option"
        );
        assert_eq!(of("std::path::Path"), "std::path::Path");
    }

    #[test]
    fn a_prelude_name_depends_on_the_edition() {
        assert_eq!(prelude("TryFrom", 2018), None);
        assert_eq!(
            prelude("TryFrom", 2021).as_deref(),
            Some("core::convert::TryFrom")
        );
        assert_eq!(prelude("Debug", 2024), None);
    }
}
