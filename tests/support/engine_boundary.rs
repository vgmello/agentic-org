//! Shared integration-test detector for the host and office storage-engine boundary.

use std::{
    fs,
    path::{Path, PathBuf},
};

use proc_macro2::{TokenStream, TokenTree};
use syn::visit::Visit;

pub(crate) const ENGINE_CRATE: &str = "rusqlite";

/// Folders that hold no source of this workspace.
const SKIPPED: [&str; 4] = ["target", "node_modules", ".git", ".agents"];

/// Every file under `root` whose name satisfies `wanted`, sorted.
pub(crate) fn files(root: &Path, wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let mut found = Vec::new();
    if root.is_file() {
        return vec![root.to_owned()];
    }
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).expect("a readable folder") {
            let path = entry.expect("an entry").path();
            let file = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if path.is_dir() {
                if !SKIPPED.contains(&file) {
                    folders.push(path);
                }
                continue;
            }
            if wanted(file) {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// The kinds of SQL statement the scan recognizes.
///
/// The guard's own keywords are written in lower case, one word per literal, so the guard
/// passes its own scan without an exception.
#[derive(Debug, Clone, Copy)]
enum Shape {
    SqlFile,
    Transaction,
    PragmaOrSavepoint,
    InsertInto,
    ReplaceInto,
    DeleteFrom,
    UpdateSet,
    CreateObject,
    DropObject,
    AlterTable,
    AttachDatabase,
    BeginTransaction,
    SelectFrom,
    CapitalStatement,
}

const OBJECTS: [&str; 4] = ["table", "index", "view", "trigger"];

/// The SQL statement shape `text` matches, if any.
///
/// The words are compared without case. A statement is recognized by the keywords that
/// open it (`INSERT INTO`, `DELETE FROM`, `UPDATE <table> SET`, `CREATE TABLE`, ...), so
/// prose such as "delete the folder" or "update the record" does not count. `SELECT`
/// needs a later `FROM` and is either written in capitals, or opens the text and is
/// followed by a clause (`WHERE`, `ORDER`, `GROUP`, `LIMIT`, `JOIN`) or a `*` or `?`:
/// "select a team from the list" is prose (a lower-case `select` may also follow an
/// opening `with` or `explain`). `SELECT` in capitals counts anywhere, with or without
/// `FROM`, and so does a statement opened in capitals by `WITH`, `EXPLAIN`, `RELEASE`,
/// `ROLLBACK`, `ANALYZE` or `REINDEX`. A one-word statement (`COMMIT`, `BEGIN`, ...)
/// counts only in capitals. A lower-case `select a, b from t` with no clause, `*` or `?`
/// is not recognized: it reads like prose. A literal naming a `.sql` file counts, so
/// `include_str!("schema.sql")` outside the adapter is caught too.
fn sql_shape(text: &str) -> Option<Shape> {
    let trimmed = text.trim();
    let extension = Path::new(trimmed).extension().and_then(|it| it.to_str());
    if extension.is_some_and(|it| it.eq_ignore_ascii_case("sql")) {
        return Some(Shape::SqlFile);
    }
    let raw: Vec<&str> = trimmed
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .collect();
    let words: Vec<String> = raw.iter().map(|word| word.to_ascii_lowercase()).collect();
    let at = |index: usize| words.get(index).map(String::as_str).unwrap_or("");
    let capitals = |index: usize| raw[index].chars().all(|c| !c.is_ascii_lowercase());
    let statement = trimmed.trim_end_matches(';').trim();
    if raw.len() == 1
        && capitals(0)
        && statement.len() == raw[0].len()
        && matches!(
            at(0),
            "begin" | "commit" | "rollback" | "end" | "vacuum" | "analyze" | "reindex"
        )
    {
        return Some(Shape::Transaction);
    }
    // A statement opened by a keyword in capitals: `SELECT 1`, `WITH t AS (...)`,
    // `RELEASE sp`, `ROLLBACK TO sp`, `EXPLAIN ...`, `ANALYZE t`, `REINDEX t`.
    if raw.len() >= 2
        && capitals(0)
        && matches!(
            at(0),
            "select" | "with" | "explain" | "analyze" | "reindex" | "release" | "rollback"
        )
    {
        return Some(Shape::CapitalStatement);
    }
    if raw.len() >= 2 && matches!(at(0), "pragma" | "savepoint") {
        return Some(Shape::PragmaOrSavepoint);
    }
    for index in 0..words.len() {
        let next = at(index + 1);
        let shape = match at(index) {
            "insert" if next == "into" => Some(Shape::InsertInto),
            "insert" if next == "or" && at(index + 3) == "into" => Some(Shape::InsertInto),
            "replace" if next == "into" => Some(Shape::ReplaceInto),
            "delete" if next == "from" => Some(Shape::DeleteFrom),
            "update" if !next.is_empty() && at(index + 2) == "set" => Some(Shape::UpdateSet),
            "update" if next == "or" && !at(index + 3).is_empty() && at(index + 4) == "set" => {
                Some(Shape::UpdateSet)
            }
            "create"
                if OBJECTS.contains(&next)
                    || (matches!(next, "unique" | "temp" | "temporary" | "virtual")
                        && OBJECTS.contains(&at(index + 2))) =>
            {
                Some(Shape::CreateObject)
            }
            "drop" if OBJECTS.contains(&next) => Some(Shape::DropObject),
            "alter" if next == "table" => Some(Shape::AlterTable),
            "attach" | "detach" if next == "database" => Some(Shape::AttachDatabase),
            "begin" if matches!(next, "immediate" | "exclusive" | "deferred" | "transaction") => {
                Some(Shape::BeginTransaction)
            }
            "select" if capitals(index) => Some(Shape::SelectFrom),
            "select" if words[index + 1..].iter().any(|word| word == "from") => {
                let clause = words[index + 1..].iter().any(|word| {
                    matches!(
                        word.as_str(),
                        "where" | "order" | "group" | "limit" | "join"
                    )
                }) || trimmed.contains(['*', '?']);
                let opens = index == 0 || matches!(at(0), "with" | "explain");
                (opens && clause).then_some(Shape::SelectFrom)
            }
            _ => None,
        };
        if shape.is_some() {
            return shape;
        }
    }
    None
}

/// One source's violations of the boundary.
#[derive(Default)]
struct Scan {
    violations: Vec<String>,
}

impl Scan {
    fn literal(&mut self, text: &str) {
        if let Some(shape) = sql_shape(text) {
            let shown: String = text.trim().chars().take(60).collect();
            let shown = shown.split_whitespace().collect::<Vec<_>>().join(" ");
            self.violations
                .push(format!("SQL string literal ({shape:?}): {shown:?}"));
        }
    }

    fn engine(&mut self, how: &str) {
        self.violations
            .push(format!("the engine's crate named: {how}"));
    }

    /// A macro's tokens are opaque to `syn`'s visitor: read them as tokens, so that
    /// `format!("SELECT ...")` or `m!(rusqlite::Connection)` are seen too.
    fn tokens(&mut self, tokens: TokenStream) {
        for token in tokens {
            match token {
                TokenTree::Group(group) => self.tokens(group.stream()),
                TokenTree::Ident(ident) if ident == ENGINE_CRATE => {
                    self.engine("in a macro's tokens")
                }
                TokenTree::Literal(literal) => match syn::Lit::new(literal) {
                    syn::Lit::Str(text) => self.literal(&text.value()),
                    syn::Lit::ByteStr(bytes) => {
                        self.literal(&String::from_utf8_lossy(&bytes.value()))
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for Scan {
    // Doc comments are prose about the code, not literals in it.
    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        if attribute.path().is_ident("doc") {
            return;
        }
        // An attribute's argument list is tokens to `syn`, like a macro's. A doc comment
        // behind `cfg_attr` (`doc = "..."`) is prose, as a plain one is.
        if let syn::Meta::List(list) = &attribute.meta {
            let tokens = if attribute.path().is_ident("cfg_attr") {
                without_docs(list.tokens.clone())
            } else {
                list.tokens.clone()
            };
            self.tokens(tokens);
        }
        syn::visit::visit_attribute(self, attribute);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        if path
            .segments
            .iter()
            .any(|segment| segment.ident == ENGINE_CRATE)
        {
            self.engine("in a path");
        }
        syn::visit::visit_path(self, path);
    }

    fn visit_use_path(&mut self, tree: &'ast syn::UsePath) {
        if tree.ident == ENGINE_CRATE {
            self.engine("in a `use`");
        }
        syn::visit::visit_use_path(self, tree);
    }

    fn visit_use_name(&mut self, tree: &'ast syn::UseName) {
        if tree.ident == ENGINE_CRATE {
            self.engine("in a `use`");
        }
    }

    fn visit_use_rename(&mut self, tree: &'ast syn::UseRename) {
        if tree.ident == ENGINE_CRATE {
            self.engine("in a `use`");
        }
    }

    fn visit_item_extern_crate(&mut self, item: &'ast syn::ItemExternCrate) {
        if item.ident == ENGINE_CRATE {
            self.engine("in an `extern crate`");
        }
        syn::visit::visit_item_extern_crate(self, item);
    }

    fn visit_lit_str(&mut self, literal: &'ast syn::LitStr) {
        self.literal(&literal.value());
    }

    fn visit_lit_byte_str(&mut self, literal: &'ast syn::LitByteStr) {
        self.literal(&String::from_utf8_lossy(&literal.value()));
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        syn::visit::visit_macro(self, mac);
        self.tokens(mac.tokens.clone());
    }
}

/// `tokens` without the `doc = <literal>` arguments in it.
fn without_docs(tokens: TokenStream) -> TokenStream {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
    let mut kept = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let doc = matches!(&tokens[index], TokenTree::Ident(ident) if ident == "doc")
            && matches!(tokens.get(index + 1), Some(TokenTree::Punct(p)) if p.as_char() == '=')
            && matches!(tokens.get(index + 2), Some(TokenTree::Literal(_)));
        if doc {
            index += 3;
            continue;
        }
        kept.push(tokens[index].clone());
        index += 1;
    }
    kept.into_iter().collect()
}

/// The violations in one Rust source text; `name` says where it came from.
fn violations(source: &str, name: &str) -> Vec<String> {
    let file = syn::parse_file(source).unwrap_or_else(|error| panic!("{name}: {error}"));
    let mut scan = Scan::default();
    scan.visit_file(&file);
    scan.violations
}

/// Every violation in a guarded crate, as `path: violation`, and the number of Rust files read.
pub(crate) fn crate_violations(manifest: &Path, allowed: &[&str]) -> (Vec<String>, usize) {
    let mut found = Vec::new();
    let mut scanned = 0;
    for file in files(manifest, |_| true) {
        let relative = file.strip_prefix(manifest).expect("under the crate");
        let relative = relative.to_str().expect("a UTF-8 path").replace('\\', "/");
        if allowed.contains(&relative.as_str()) {
            continue;
        }
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if name.to_ascii_lowercase().ends_with(".sql") {
            found.push(format!("{relative}: an SQL file outside the adapter"));
            continue;
        }
        if !name.ends_with(".rs") {
            continue;
        }
        scanned += 1;
        let text = fs::read_to_string(&file).expect("a source file");
        for violation in violations(&text, &relative) {
            found.push(format!("{relative}: {violation}"));
        }
    }
    (found, scanned)
}

fn fixture(manifest: &Path, name: &str) -> String {
    let path = manifest.join("tests/engine_boundary").join(name);
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

pub(crate) fn assert_adapter_detected(adapter: &Path) {
    let mut named = 0;
    let mut statements = 0;
    for file in files(adapter, |name| name.ends_with(".rs")) {
        let text = fs::read_to_string(&file).expect("a source file");
        for violation in violations(&text, &file.display().to_string()) {
            if violation.starts_with("SQL string literal") {
                statements += 1;
            } else {
                named += 1;
            }
        }
    }
    assert!(named > 0, "no use of the engine was seen in the adapter");
    assert!(statements > 0, "no SQL was seen in the adapter");
}

pub(crate) fn assert_fixture_violations(manifest: &Path) {
    let source = fixture(manifest, "violations.rs.txt");
    let file =
        syn::parse_file(&source).unwrap_or_else(|error| panic!("violations.rs.txt: {error}"));
    let mut checked = 0;
    for item in file.items {
        let syn::Item::Fn(function) = item else {
            continue;
        };
        let mut scan = Scan::default();
        scan.visit_item_fn(&function);
        assert!(
            !scan.violations.is_empty(),
            "the fixture's `{}` was not reported",
            function.sig.ident
        );
        checked += 1;
    }
    assert!(checked >= 20, "only {checked} fixture cases were read");
}

pub(crate) fn assert_clean_fixture(manifest: &Path) {
    let found = violations(&fixture(manifest, "clean.rs.txt"), "clean.rs.txt");
    assert!(
        found.is_empty(),
        "prose was taken for a violation: {found:#?}"
    );
}
