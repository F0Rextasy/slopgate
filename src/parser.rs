use std::cell::RefCell;
use std::path::Path;

use tree_sitter::{Node, Parser, Tree};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    TypeScript,
    Tsx,
    JavaScript,
    Python,
    Rust,
    Go,
    Config,
    Unknown,
}

impl Lang {
    pub fn from_path(path: &str) -> Self {
        let p = Path::new(path);
        let file_name = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if file_name == "package.json" || file_name == "cargo.toml" {
            return Lang::Config;
        }
        match p
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "ts" | "mts" | "cts" => Lang::TypeScript,
            "tsx" => Lang::Tsx,
            "js" | "jsx" | "mjs" | "cjs" => Lang::JavaScript,
            "py" | "pyi" => Lang::Python,
            "rs" => Lang::Rust,
            "go" => Lang::Go,
            _ => Lang::Unknown,
        }
    }

    pub fn is_ast_supported(self) -> bool {
        matches!(
            self,
            Lang::TypeScript | Lang::Tsx | Lang::JavaScript | Lang::Python | Lang::Rust | Lang::Go
        )
    }
}

thread_local! {
    static THREAD_PARSER: RefCell<Parser> = RefCell::new(Parser::new());
}

pub fn parse_tree(lang: Lang, source: &str) -> Option<Tree> {
    let language: tree_sitter::Language = match lang {
        Lang::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        Lang::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
        Lang::Python => tree_sitter_python::LANGUAGE.into(),
        Lang::Rust => tree_sitter_rust::LANGUAGE.into(),
        Lang::Go => tree_sitter_go::LANGUAGE.into(),
        Lang::Config | Lang::Unknown => return None,
    };
    THREAD_PARSER.with(|cell| {
        let mut parser = cell.borrow_mut();
        parser.set_language(&language).ok()?;
        parser.parse(source, None)
    })
}

/// Depth-first traversal over all AST nodes.
pub fn walk_ast<'a, F: FnMut(Node<'a>)>(root: Node<'a>, f: &mut F) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        f(node);
        let count = node.child_count();
        for idx in (0..count).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
}

/// Depth-first traversal that prunes subtrees not intersecting `sorted_lines` (1-based).
pub fn walk_ast_touching<'a, F: FnMut(Node<'a>)>(
    root: Node<'a>,
    sorted_lines: &[usize],
    f: &mut F,
) {
    if sorted_lines.is_empty() {
        return;
    }
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let start_line = node.start_position().row + 1;
        let end_line = node.end_position().row + 1;
        if !range_intersects(start_line, end_line, sorted_lines) {
            continue;
        }
        f(node);
        let count = node.child_count();
        for idx in (0..count).rev() {
            if let Some(child) = node.child(idx) {
                stack.push(child);
            }
        }
    }
}

#[inline]
pub fn range_intersects(start_line: usize, end_line: usize, sorted_lines: &[usize]) -> bool {
    let idx = sorted_lines.partition_point(|&l| l < start_line);
    idx < sorted_lines.len() && sorted_lines[idx] <= end_line
}

/// Returns true if a file path looks like a test file across TS/JS/Python/Rust/Go.
pub fn is_test_file(path: &str) -> bool {
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    let lower = lower.trim_start_matches("./");
    lower.contains("/tests/")
        || lower.starts_with("tests/")
        || lower.contains("/test/")
        || lower.starts_with("test/")
        || lower.contains("/__tests__/")
        || lower.starts_with("__tests__/")
        || lower.ends_with(".test.ts")
        || lower.ends_with(".test.tsx")
        || lower.ends_with(".test.mts")
        || lower.ends_with(".test.cts")
        || lower.ends_with(".test.js")
        || lower.ends_with(".test.jsx")
        || lower.ends_with(".test.mjs")
        || lower.ends_with(".test.cjs")
        || lower.ends_with(".spec.ts")
        || lower.ends_with(".spec.tsx")
        || lower.ends_with(".spec.mts")
        || lower.ends_with(".spec.cts")
        || lower.ends_with(".spec.js")
        || lower.ends_with(".spec.jsx")
        || lower.ends_with(".spec.mjs")
        || lower.ends_with(".spec.cjs")
        || lower.ends_with("_test.rs")
        || lower.ends_with("_test.py")
        || lower.ends_with("_test.go")
        || lower.rsplit('/').next().is_some_and(|name| {
            name == "conftest.py" || (name.starts_with("test_") && name.ends_with(".py"))
        })
}
