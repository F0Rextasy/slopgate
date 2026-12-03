use tree_sitter::{Node, Tree};

use crate::config::Severity;
use crate::parser::{walk_ast, walk_ast_touching, Lang};
use crate::rules::{enabled, is_suppressed, trim_snippet, FileScanCtx, Finding};

/// Precomputed byte/line index built from a single AST pass for fast, accurate
/// gating of line-based rules (never firing on string literals or wrong contexts).
#[derive(Debug, Default)]
pub struct SourceIndex {
    line_starts: Vec<usize>,
    comment_ranges: Vec<(usize, usize)>,
    string_ranges: Vec<(usize, usize)>,
    rust_attr_ranges: Vec<(usize, usize)>,
    rust_cfg_test_lines: Vec<(usize, usize)>,
    py_abstractmethod_lines: Vec<(usize, usize)>,
}

impl SourceIndex {
    pub fn build(lang: Lang, tree: &Tree, source: &str) -> Self {
        let mut idx = SourceIndex::default();
        idx.line_starts.push(0);
        for (i, b) in source.bytes().enumerate() {
            if b == b'\n' {
                idx.line_starts.push(i + 1);
            }
        }

        let src_bytes = source.as_bytes();
        walk_ast(tree.root_node(), &mut |node| {
            let kind = node.kind();
            let start = node.start_byte();
            let end = node.end_byte();

            if kind.contains("comment") {
                idx.comment_ranges.push((start, end));
            } else if is_string_node_kind(kind) {
                idx.string_ranges.push((start, end));
            }

            if lang == Lang::Rust && (kind == "attribute_item" || kind == "inner_attribute_item") {
                idx.rust_attr_ranges.push((start, end));
                let text = node.utf8_text(src_bytes).unwrap_or("");
                let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                if compact.contains("cfg(test)") {
                    if let Some(next) = next_non_attr_sibling(node) {
                        if matches!(next.kind(), "mod_item" | "function_item") {
                            let s = next.start_position().row + 1;
                            let e = next.end_position().row + 1;
                            idx.rust_cfg_test_lines.push((s, e));
                        }
                    }
                }
            }

            if lang == Lang::Python && kind == "decorated_definition" {
                for i in 0..node.named_child_count() {
                    if let Some(child) = node.named_child(i) {
                        if child.kind() == "decorator" {
                            let text = child.utf8_text(src_bytes).unwrap_or("");
                            if text.contains("abstractmethod") {
                                let s = node.start_position().row + 1;
                                let e = node.end_position().row + 1;
                                idx.py_abstractmethod_lines.push((s, e));
                                break;
                            }
                        }
                    }
                }
            }
        });

        idx.comment_ranges.sort_unstable_by_key(|r| r.0);
        idx.string_ranges.sort_unstable_by_key(|r| r.0);
        idx.rust_attr_ranges.sort_unstable_by_key(|r| r.0);
        idx
    }

    pub fn line_byte_offset(&self, line_no: usize) -> Option<usize> {
        if line_no == 0 || line_no > self.line_starts.len() {
            return None;
        }
        Some(self.line_starts[line_no - 1])
    }

    pub fn is_in_comment(&self, byte_pos: usize) -> bool {
        contains_byte(&self.comment_ranges, byte_pos)
    }

    pub fn is_in_string(&self, byte_pos: usize) -> bool {
        contains_byte(&self.string_ranges, byte_pos)
    }

    pub fn is_in_rust_attr(&self, byte_pos: usize) -> bool {
        contains_byte(&self.rust_attr_ranges, byte_pos)
    }

    pub fn is_in_rust_cfg_test(&self, line_no: usize) -> bool {
        self.rust_cfg_test_lines
            .iter()
            .any(|&(s, e)| line_no >= s && line_no <= e)
    }

    pub fn is_in_py_abstractmethod(&self, line_no: usize) -> bool {
        self.py_abstractmethod_lines
            .iter()
            .any(|&(s, e)| line_no >= s && line_no <= e)
    }
}

fn contains_byte(ranges: &[(usize, usize)], pos: usize) -> bool {
    let idx = ranges.partition_point(|r| r.0 <= pos);
    if idx == 0 {
        return false;
    }
    // Check preceding ranges (handles nested template strings / spans)
    for &(s, e) in ranges[..idx].iter().rev() {
        if pos >= s && pos < e {
            return true;
        }
        if pos >= e && s + 1024 < pos {
            break;
        }
    }
    false
}

fn is_string_node_kind(kind: &str) -> bool {
    matches!(
        kind,
        "string"
            | "string_literal"
            | "interpreted_string_literal"
            | "raw_string_literal"
            | "byte_string_literal"
            | "raw_byte_string_literal"
            | "template_string"
            | "char_literal"
            | "rune_literal"
            | "concatenated_string"
    )
}

fn next_non_attr_sibling<'a>(mut node: Node<'a>) -> Option<Node<'a>> {
    while let Some(next) = node.next_named_sibling() {
        let k = next.kind();
        if k != "attribute_item" && !k.contains("comment") {
            return Some(next);
        }
        node = next;
    }
    None
}

/// Run AST rules (`empty-catch`, `hollow-test`, and `thin-wrapper`) with subtree pruning over `sorted_added_lines`.
pub(crate) fn run_ast_rules(
    ctx: &FileScanCtx<'_>,
    tree: &Tree,
    source: &str,
    sorted_added_lines: &[usize],
    source_idx: &SourceIndex,
    out: &mut Vec<Finding>,
) {
    let fc = ctx.fc;
    let lang = ctx.lang;
    let in_test = ctx.in_test_file;
    let suppressions = ctx.suppressions;
    let cfg = ctx.cfg;
    let empty_catch_sev = enabled(cfg, "empty-catch", Severity::Error);
    let hollow_test_sev = enabled(cfg, "hollow-test", Severity::Error);
    let thin_wrapper_sev = if in_test {
        None
    } else {
        enabled(cfg, "thin-wrapper", Severity::Warn)
    };

    if empty_catch_sev.is_none() && hollow_test_sev.is_none() && thin_wrapper_sev.is_none() {
        return;
    }

    let src_bytes = source.as_bytes();
    walk_ast_touching(tree.root_node(), sorted_added_lines, &mut |node| {
        let start_line = node.start_position().row + 1;

        if let Some(sev) = empty_catch_sev {
            if !is_suppressed(suppressions, start_line, "empty-catch")
                && is_empty_catch(lang, node, src_bytes)
            {
                let snippet = node
                    .utf8_text(src_bytes)
                    .unwrap_or("")
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim();
                out.push(Finding {
                    file: fc.path.clone(),
                    line: start_line,
                    rule_id: "empty-catch".into(),
                    severity: sev,
                    message:
                        "Empty catch/except/Err(_)/if err != nil block or swallowed error silently hides failures."
                            .into(),
                    snippet: trim_snippet(snippet),
                });
            }
        }

        if let Some(sev) = hollow_test_sev {
            let check_line = hollow_test_trigger_line(lang, node, src_bytes);
            if let Some(attr_or_fn_line) = check_line {
                let newly_added = sorted_added_lines.binary_search(&start_line).is_ok()
                    || sorted_added_lines.binary_search(&attr_or_fn_line).is_ok();
                if newly_added
                    && !is_suppressed(suppressions, start_line, "hollow-test")
                    && !is_suppressed(suppressions, attr_or_fn_line, "hollow-test")
                    && is_hollow_test(lang, in_test, node, src_bytes)
                {
                    let snippet = node
                        .utf8_text(src_bytes)
                        .unwrap_or("")
                        .lines()
                        .next()
                        .unwrap_or("")
                        .trim();
                    out.push(Finding {
                        file: fc.path.clone(),
                        line: start_line,
                        rule_id: "hollow-test".into(),
                        severity: sev,
                        message:
                            "Newly added test function contains zero assertions, expects, or verification calls."
                                .into(),
                        snippet: trim_snippet(snippet),
                    });
                }
            }
        }

        if let Some(sev) = thin_wrapper_sev {
            if sorted_added_lines.binary_search(&start_line).is_ok()
                && !source_idx.is_in_rust_cfg_test(start_line)
                && !is_suppressed(suppressions, start_line, "thin-wrapper")
                && is_thin_wrapper(lang, node, src_bytes)
            {
                let snippet = node
                    .utf8_text(src_bytes)
                    .unwrap_or("")
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim();
                out.push(Finding {
                    file: fc.path.clone(),
                    line: start_line,
                    rule_id: "thin-wrapper".into(),
                    severity: sev,
                    message:
                        "Single-statement pass-through wrapper adds indirection without logic."
                            .into(),
                    snippet: trim_snippet(snippet),
                });
            }
        }
    });
}

pub fn is_empty_catch(lang: Lang, node: Node<'_>, src: &[u8]) -> bool {
    match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
            if node.kind() == "catch_clause" {
                for i in 0..node.child_count() {
                    if let Some(child) = node.child(i) {
                        if child.kind() == "statement_block" {
                            return count_non_comment_named(child) == 0;
                        }
                    }
                }
                return false;
            }
            // Also catch Promise `.catch(() => {})` / `.catch(function() {})`
            if node.kind() == "call_expression" {
                let Some(callee) = node.child_by_field_name("function") else {
                    return false;
                };
                if callee.kind() != "member_expression" {
                    return false;
                }
                let Some(prop) = callee.child_by_field_name("property") else {
                    return false;
                };
                if prop.utf8_text(src).unwrap_or("") != "catch" {
                    return false;
                }
                let Some(args) = node.child_by_field_name("arguments") else {
                    return false;
                };
                let arg_nodes = non_comment_named_children(args);
                if let Some(first_arg) = arg_nodes.first() {
                    if matches!(
                        first_arg.kind(),
                        "arrow_function" | "function_expression" | "function"
                    ) {
                        if let Some(body) = first_arg.child_by_field_name("body") {
                            if body.kind() == "statement_block" {
                                return count_non_comment_named(body) == 0;
                            }
                        }
                    }
                }
            }
            false
        }
        Lang::Python => {
            if !matches!(node.kind(), "except_clause" | "except_group_clause") {
                return false;
            }
            // First check if body is empty / pass / ...
            let mut body_is_empty = false;
            let mut type_parts: Vec<&str> = Vec::new();
            for i in 0..node.named_child_count() {
                if let Some(child) = node.named_child(i) {
                    if child.kind() == "block" {
                        let stmts = non_comment_named_children(child);
                        body_is_empty = stmts.is_empty()
                            || stmts.iter().all(|s| {
                                s.kind() == "pass_statement"
                                    || s.kind() == "ellipsis"
                                    || (s.kind() == "expression_statement"
                                        && s.utf8_text(src).unwrap_or("").trim() == "...")
                            });
                    } else if !child.kind().contains("comment") {
                        type_parts.push(child.utf8_text(src).unwrap_or(""));
                    }
                }
            }
            if !body_is_empty {
                return false;
            }
            // Bare `except: pass` has no type parts -> flag it.
            if type_parts.is_empty() {
                return true;
            }
            // Narrow specific exceptions (e.g. `except FileNotFoundError: pass`) are allowed;
            // broad catches (`Exception`, `BaseException`) are flagged.
            type_parts.iter().any(|part| {
                part.split(|c: char| !c.is_alphanumeric() && c != '_')
                    .any(|tok| matches!(tok, "Exception" | "BaseException"))
            })
        }
        Lang::Rust => {
            if node.kind() != "match_arm" {
                return false;
            }
            let Some(pattern) = node.child_by_field_name("pattern") else {
                return false;
            };
            // Allow guarded match arms (`Err(e) if ... => {}`)
            for i in 0..pattern.named_child_count() {
                if let Some(c) = pattern.named_child(i) {
                    if c.kind().contains("guard") {
                        return false;
                    }
                }
            }
            let pat_text = pattern.utf8_text(src).unwrap_or("").trim();
            if pat_text.contains(" if ") {
                return false;
            }
            let Some(rest) = pat_text.strip_prefix("Err(") else {
                return false;
            };
            let Some(inner) = rest.strip_suffix(')') else {
                return false;
            };
            let inner = inner.trim();
            if !is_rust_broad_err_binding(inner) {
                return false;
            }

            let Some(value) = node.child_by_field_name("value") else {
                return false;
            };
            if value.kind() == "block" {
                return count_non_comment_named(value) == 0;
            }
            if value.kind() == "unit_expression" {
                return true;
            }
            false
        }
        Lang::Go => {
            if node.kind() == "if_statement" {
                let Some(cond) = node.child_by_field_name("condition") else {
                    return false;
                };
                if !is_go_err_not_nil_cond(cond, src) {
                    return false;
                }
                let Some(consequence) = node.child_by_field_name("consequence") else {
                    return false;
                };
                return is_go_block_empty(consequence);
            }
            // Swallowed error return: `_ = fn(...)` (single blank identifier assigned a call)
            if node.kind() == "assignment_statement" {
                let op = node
                    .child_by_field_name("operator")
                    .and_then(|o| o.utf8_text(src).ok())
                    .unwrap_or("");
                if op != "=" {
                    return false;
                }
                let Some(left) = node.child_by_field_name("left") else {
                    return false;
                };
                let Some(right) = node.child_by_field_name("right") else {
                    return false;
                };
                let lhs_exprs = non_comment_named_children(left);
                let rhs_exprs = non_comment_named_children(right);
                if lhs_exprs.len() == 1
                    && rhs_exprs.len() == 1
                    && lhs_exprs[0].kind() == "identifier"
                    && lhs_exprs[0].utf8_text(src).unwrap_or("").trim() == "_"
                    && rhs_exprs[0].kind() == "call_expression"
                {
                    return true;
                }
            }
            false
        }
        Lang::Config | Lang::Unknown => false,
    }
}

fn is_go_err_not_nil_cond(cond: Node<'_>, src: &[u8]) -> bool {
    if cond.kind() != "binary_expression" {
        return false;
    }
    let op = cond
        .child_by_field_name("operator")
        .and_then(|o| o.utf8_text(src).ok())
        .unwrap_or("");
    if op != "!=" {
        return false;
    }
    let (Some(left), Some(right)) = (
        cond.child_by_field_name("left"),
        cond.child_by_field_name("right"),
    ) else {
        return false;
    };
    let lt = left.utf8_text(src).unwrap_or("").trim();
    let rt = right.utf8_text(src).unwrap_or("").trim();
    (is_go_err_ident(lt) && rt == "nil") || (lt == "nil" && is_go_err_ident(rt))
}

fn is_go_err_ident(ident: &str) -> bool {
    ident == "err" || ident.ends_with("Err") || ident.ends_with("_err")
}

fn is_go_block_empty(block: Node<'_>) -> bool {
    let children = non_comment_named_children(block);
    if children.is_empty() {
        return true;
    }
    if children.len() == 1 && children[0].kind() == "statement_list" {
        return count_non_comment_named(children[0]) == 0;
    }
    false
}

fn go_block_statements<'a>(block: Node<'a>) -> Vec<Node<'a>> {
    let children = non_comment_named_children(block);
    if children.len() == 1 && children[0].kind() == "statement_list" {
        return non_comment_named_children(children[0]);
    }
    children
}

/// Returns true for broad/wildcard Rust `Err(...)` bindings (`_`, `..`, `_e`, `e`, `err`),
/// and false for specific error variants like `MyError::NotFound` or `io::ErrorKind::NotFound`.
fn is_rust_broad_err_binding(inner: &str) -> bool {
    let cleaned = inner
        .trim()
        .strip_prefix("ref ")
        .unwrap_or(inner.trim())
        .strip_prefix("mut ")
        .unwrap_or(inner.trim())
        .trim();
    if cleaned == "_" || cleaned == ".." {
        return true;
    }
    if cleaned.is_empty()
        || cleaned.contains("::")
        || cleaned.contains('(')
        || cleaned.contains('{')
    {
        return false;
    }
    // Single lowercase or underscore-prefixed identifier (e.g. `e`, `_e`, `err`)
    let mut chars = cleaned.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn is_thin_wrapper(lang: Lang, node: Node<'_>, src: &[u8]) -> bool {
    match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
            if node.kind() == "function_declaration" {
                let Some(params_node) = node.child_by_field_name("parameters") else {
                    return false;
                };
                let params = extract_js_params(params_node, src);
                if params.is_empty() {
                    return false;
                }
                let Some(body) = child_by_kind(node, "statement_block") else {
                    return false;
                };
                let stmts = non_comment_named_children(body);
                if stmts.len() != 1 || stmts[0].kind() != "return_statement" {
                    return false;
                }
                let ret_exprs = non_comment_named_children(stmts[0]);
                if ret_exprs.len() != 1 || ret_exprs[0].kind() != "call_expression" {
                    return false;
                }
                return js_call_matches_params(ret_exprs[0], &params, src);
            }
            // Named arrow functions: `const wrap = (a, b) => inner(a, b);`
            if node.kind() == "arrow_function" {
                if node.parent().map(|p| p.kind()) != Some("variable_declarator") {
                    return false;
                }
                let params = if let Some(p_node) = node.child_by_field_name("parameters") {
                    extract_js_params(p_node, src)
                } else if let Some(p_node) = node.child_by_field_name("parameter") {
                    let t = p_node.utf8_text(src).unwrap_or("").trim();
                    if is_simple_ident(t) {
                        vec![t.to_string()]
                    } else {
                        vec![]
                    }
                } else {
                    vec![]
                };
                if params.is_empty() {
                    return false;
                }
                let Some(body) = node.child_by_field_name("body") else {
                    return false;
                };
                if body.kind() == "call_expression" {
                    return js_call_matches_params(body, &params, src);
                }
                if body.kind() == "statement_block" {
                    let stmts = non_comment_named_children(body);
                    if stmts.len() != 1 || stmts[0].kind() != "return_statement" {
                        return false;
                    }
                    let ret_exprs = non_comment_named_children(stmts[0]);
                    if ret_exprs.len() == 1 && ret_exprs[0].kind() == "call_expression" {
                        return js_call_matches_params(ret_exprs[0], &params, src);
                    }
                }
            }
            false
        }
        Lang::Python => {
            if node.kind() != "function_definition" {
                return false;
            }
            let Some(params_node) = node.child_by_field_name("parameters") else {
                return false;
            };
            let params = extract_py_params(params_node, src);
            if params.is_empty() {
                return false;
            }
            let Some(body) = child_by_kind(node, "block") else {
                return false;
            };
            let stmts = non_comment_named_children(body);
            if stmts.len() != 1 || stmts[0].kind() != "return_statement" {
                return false;
            }
            let ret_exprs = non_comment_named_children(stmts[0]);
            if ret_exprs.len() != 1 || ret_exprs[0].kind() != "call" {
                return false;
            }
            py_call_matches_params(ret_exprs[0], &params, src)
        }
        Lang::Rust => {
            if node.kind() != "function_item" {
                return false;
            }
            // Skip trait implementations (`impl Trait for Type`)
            if is_inside_rust_trait_impl(node) || has_rust_skip_attr(node, src) {
                return false;
            }
            let Some(params_node) = node.child_by_field_name("parameters") else {
                return false;
            };
            let params = extract_rust_params(params_node, src);
            if params.is_empty() {
                return false;
            }
            let Some(body) = child_by_kind(node, "block") else {
                return false;
            };
            let stmts = non_comment_named_children(body);
            if stmts.len() != 1 {
                return false;
            }
            let call_node = if stmts[0].kind() == "call_expression" {
                stmts[0]
            } else if stmts[0].kind() == "return_expression" {
                let inner = non_comment_named_children(stmts[0]);
                if inner.len() == 1 && inner[0].kind() == "call_expression" {
                    inner[0]
                } else {
                    return false;
                }
            } else {
                return false;
            };
            rust_call_matches_params(call_node, &params, src)
        }
        Lang::Go => {
            // Only flag free `function_declaration` (skip `method_declaration` since Go interfaces are implicit).
            if node.kind() != "function_declaration" {
                return false;
            }
            let Some(params_node) = node.child_by_field_name("parameters") else {
                return false;
            };
            let params = extract_go_params(params_node, src);
            if params.is_empty() {
                return false;
            }
            let Some(body) = node.child_by_field_name("body") else {
                return false;
            };
            let stmts = go_block_statements(body);
            if stmts.len() != 1 {
                return false;
            }
            let call_node = if stmts[0].kind() == "return_statement" {
                let exprs = non_comment_named_children(stmts[0]);
                if exprs.len() != 1 {
                    return false;
                }
                let inner = if exprs[0].kind() == "expression_list" {
                    non_comment_named_children(exprs[0])
                } else {
                    exprs
                };
                if inner.len() == 1 && inner[0].kind() == "call_expression" {
                    inner[0]
                } else {
                    return false;
                }
            } else if stmts[0].kind() == "call_expression" {
                stmts[0]
            } else {
                return false;
            };
            go_call_matches_params(call_node, &params, src)
        }
        Lang::Config | Lang::Unknown => false,
    }
}

fn is_inside_rust_trait_impl(node: Node<'_>) -> bool {
    let mut cur = node.parent();
    while let Some(p) = cur {
        if p.kind() == "impl_item" {
            return p.child_by_field_name("trait").is_some();
        }
        cur = p.parent();
    }
    false
}

fn has_rust_skip_attr(node: Node<'_>, src: &[u8]) -> bool {
    let mut cur = node.prev_named_sibling();
    while let Some(prev) = cur {
        if prev.kind() == "attribute_item" {
            let txt = prev.utf8_text(src).unwrap_or("");
            if txt.contains("test") || txt.contains("inline") {
                return true;
            }
            cur = prev.prev_named_sibling();
        } else if prev.kind().contains("comment") {
            cur = prev.prev_named_sibling();
        } else {
            break;
        }
    }
    false
}

fn extract_js_params(params_node: Node<'_>, src: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for child in non_comment_named_children(params_node) {
        let name = match child.kind() {
            "identifier" => child.utf8_text(src).unwrap_or("").trim().to_string(),
            "required_parameter" | "optional_parameter" => child
                .child_by_field_name("pattern")
                .and_then(|p| p.utf8_text(src).ok())
                .unwrap_or("")
                .trim()
                .to_string(),
            _ => return Vec::new(), // Destructuring / rest / default -> not a trivial pass-through
        };
        if !is_simple_ident(&name) {
            return Vec::new();
        }
        out.push(name);
    }
    out
}

fn js_call_matches_params(call: Node<'_>, params: &[String], src: &[u8]) -> bool {
    let Some(args_node) = call.child_by_field_name("arguments") else {
        return false;
    };
    let args = non_comment_named_children(args_node);
    if args.len() != params.len() {
        return false;
    }
    args.iter().zip(params.iter()).all(|(arg, param)| {
        arg.kind() == "identifier" && arg.utf8_text(src).unwrap_or("").trim() == param
    })
}

fn extract_py_params(params_node: Node<'_>, src: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for child in non_comment_named_children(params_node) {
        let name = match child.kind() {
            "identifier" => child.utf8_text(src).unwrap_or("").trim().to_string(),
            "typed_parameter" => child
                .named_child(0)
                .and_then(|n| n.utf8_text(src).ok())
                .unwrap_or("")
                .trim()
                .to_string(),
            _ => return Vec::new(),
        };
        if name == "self" || name == "cls" {
            continue;
        }
        if !is_simple_ident(&name) {
            return Vec::new();
        }
        out.push(name);
    }
    out
}

fn py_call_matches_params(call: Node<'_>, params: &[String], src: &[u8]) -> bool {
    let Some(args_node) = call.child_by_field_name("arguments") else {
        return false;
    };
    let args = non_comment_named_children(args_node);
    if args.len() != params.len() {
        return false;
    }
    args.iter().zip(params.iter()).all(|(arg, param)| {
        arg.kind() == "identifier" && arg.utf8_text(src).unwrap_or("").trim() == param
    })
}

fn extract_rust_params(params_node: Node<'_>, src: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for child in non_comment_named_children(params_node) {
        if child.kind() == "self_parameter" {
            continue;
        }
        if child.kind() != "parameter" {
            return Vec::new();
        }
        let Some(pat) = child.child_by_field_name("pattern") else {
            return Vec::new();
        };
        let name = pat
            .utf8_text(src)
            .unwrap_or("")
            .trim()
            .strip_prefix("mut ")
            .unwrap_or(pat.utf8_text(src).unwrap_or("").trim())
            .trim()
            .to_string();
        if !is_simple_ident(&name) {
            return Vec::new();
        }
        out.push(name);
    }
    out
}

fn rust_call_matches_params(call: Node<'_>, params: &[String], src: &[u8]) -> bool {
    let Some(args_node) = call.child_by_field_name("arguments") else {
        return false;
    };
    let args = non_comment_named_children(args_node);
    if args.len() != params.len() {
        return false;
    }
    args.iter().zip(params.iter()).all(|(arg, param)| {
        arg.kind() == "identifier" && arg.utf8_text(src).unwrap_or("").trim() == param
    })
}

fn extract_go_params(params_node: Node<'_>, src: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for child in non_comment_named_children(params_node) {
        if child.kind() != "parameter_declaration" {
            return Vec::new();
        }
        let mut cursor = child.walk();
        let names: Vec<Node<'_>> = child.children_by_field_name("name", &mut cursor).collect();
        if names.is_empty() {
            return Vec::new();
        }
        for name_node in names {
            let name = name_node.utf8_text(src).unwrap_or("").trim().to_string();
            if !is_simple_ident(&name) {
                return Vec::new();
            }
            out.push(name);
        }
    }
    out
}

fn go_call_matches_params(call: Node<'_>, params: &[String], src: &[u8]) -> bool {
    let Some(args_node) = call.child_by_field_name("arguments") else {
        return false;
    };
    let args = non_comment_named_children(args_node);
    if args.len() != params.len() {
        return false;
    }
    args.iter().zip(params.iter()).all(|(arg, param)| {
        arg.kind() == "identifier" && arg.utf8_text(src).unwrap_or("").trim() == param
    })
}

/// Returns `Some(header_line)` if `node` is a candidate test function across TS/JS/Python/Rust/Go.
/// `header_line` is the attribute/decorator/definition start line for added-line & suppression matching.
fn hollow_test_trigger_line(lang: Lang, node: Node<'_>, src: &[u8]) -> Option<usize> {
    let start_line = node.start_position().row + 1;
    match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
            if node.kind() == "call_expression" {
                Some(start_line)
            } else {
                None
            }
        }
        Lang::Python => {
            if node.kind() == "function_definition" {
                if let Some(parent) = node.parent() {
                    if parent.kind() == "decorated_definition" {
                        return Some(parent.start_position().row + 1);
                    }
                }
                Some(start_line)
            } else {
                None
            }
        }
        Lang::Rust => {
            if node.kind() == "function_item" {
                rust_test_attr_line(node, src)
            } else {
                None
            }
        }
        Lang::Go => {
            if node.kind() == "function_declaration" {
                Some(start_line)
            } else {
                None
            }
        }
        Lang::Config | Lang::Unknown => None,
    }
}

/// Returns `true` if `node` is a test function across TS/JS/Python/Rust/Go that contains ZERO
/// assertions, expects, panics, or verification helper calls (`assert*`/`expect*`/`check*`/`verify*`).
pub fn is_hollow_test(lang: Lang, in_test_file: bool, node: Node<'_>, src: &[u8]) -> bool {
    match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
            if !in_test_file || node.kind() != "call_expression" {
                return false;
            }
            let Some(callee) = node.child_by_field_name("function") else {
                return false;
            };
            if !is_js_test_callee(callee, src) {
                return false;
            }
            let Some(args_node) = node.child_by_field_name("arguments") else {
                return false;
            };
            let args = non_comment_named_children(args_node);
            // Find callback argument (`it('name', () => { ... })`)
            let callback = args.iter().find(|a| {
                matches!(
                    a.kind(),
                    "arrow_function" | "function_expression" | "function"
                )
            });
            let Some(cb) = callback else {
                return false;
            };
            let Some(body) = cb.child_by_field_name("body") else {
                return false;
            };
            !js_body_has_assertion(body, src)
        }
        Lang::Python => {
            if !in_test_file || node.kind() != "function_definition" {
                return false;
            }
            let Some(name_node) = node.child_by_field_name("name") else {
                return false;
            };
            let name = name_node.utf8_text(src).unwrap_or("").trim();
            if !name.starts_with("test_") {
                return false;
            }
            if python_has_skip_or_fixture_decorator(node, src) {
                return false;
            }
            let Some(body) = child_by_kind(node, "block") else {
                return false;
            };
            !py_body_has_assertion(body, src)
        }
        Lang::Rust => {
            if node.kind() != "function_item" {
                return false;
            }
            if rust_test_attr_line(node, src).is_none() {
                return false;
            }
            if rust_has_should_panic_or_ignore_attr(node, src) {
                return false;
            }
            let Some(body) = child_by_kind(node, "block") else {
                return false;
            };
            let returns_result = node
                .child_by_field_name("return_type")
                .and_then(|rt| rt.utf8_text(src).ok())
                .is_some_and(|t| t.contains("Result"));
            !rust_body_has_assertion(body, returns_result, src)
        }
        Lang::Go => {
            if !in_test_file || node.kind() != "function_declaration" {
                return false;
            }
            let Some(name_node) = node.child_by_field_name("name") else {
                return false;
            };
            let name = name_node.utf8_text(src).unwrap_or("").trim();
            if !name.starts_with("Test") || name.len() <= 4 || name == "TestMain" {
                return false;
            }
            let Some(params_node) = node.child_by_field_name("parameters") else {
                return false;
            };
            let params_text = params_node.utf8_text(src).unwrap_or("");
            if !params_text.contains("testing.T") {
                return false;
            }
            let Some(body) = node.child_by_field_name("body") else {
                return false;
            };
            !go_body_has_assertion(body, src)
        }
        Lang::Config | Lang::Unknown => false,
    }
}

fn is_js_test_callee(callee: Node<'_>, src: &[u8]) -> bool {
    match callee.kind() {
        "identifier" => matches!(callee.utf8_text(src).unwrap_or(""), "it" | "test"),
        "member_expression" => {
            let obj = callee
                .child_by_field_name("object")
                .and_then(|o| o.utf8_text(src).ok())
                .unwrap_or("");
            let prop = callee
                .child_by_field_name("property")
                .and_then(|p| p.utf8_text(src).ok())
                .unwrap_or("");
            // Skip `it.skip` / `test.todo` (already handled by `test-weakening`).
            matches!(obj, "it" | "test") && matches!(prop, "only" | "concurrent" | "sequential")
        }
        _ => false,
    }
}

fn is_assertion_helper_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("assert")
        || lower.starts_with("expect")
        || lower.starts_with("check")
        || lower.starts_with("verify")
        || lower.starts_with("require")
        || lower.starts_with("should")
        || matches!(
            lower.as_str(),
            "fail"
                | "strictequal"
                | "deepstrictequal"
                | "deepequal"
                | "notequal"
                | "notstrictequal"
                | "throws"
                | "doesnotthrow"
                | "rejects"
                | "resolves"
                | "raises"
                | "warns"
                | "tothrow"
                | "tobe"
                | "toequal"
        )
}

fn js_body_has_assertion(body: Node<'_>, src: &[u8]) -> bool {
    let mut found = false;
    walk_ast(body, &mut |n| {
        if found {
            return;
        }
        match n.kind() {
            "throw_statement" => {
                found = true;
            }
            "call_expression" => {
                if let Some(callee) = n.child_by_field_name("function") {
                    let name = match callee.kind() {
                        "identifier" => callee.utf8_text(src).unwrap_or(""),
                        "member_expression" => {
                            let obj = callee
                                .child_by_field_name("object")
                                .and_then(|o| o.utf8_text(src).ok())
                                .unwrap_or("");
                            let prop = callee
                                .child_by_field_name("property")
                                .and_then(|p| p.utf8_text(src).ok())
                                .unwrap_or("");
                            if is_assertion_helper_name(obj) || is_assertion_helper_name(prop) {
                                found = true;
                                return;
                            }
                            prop
                        }
                        _ => "",
                    };
                    if is_assertion_helper_name(name) {
                        found = true;
                    }
                }
            }
            "member_expression" => {
                if let Some(prop) = n.child_by_field_name("property") {
                    if prop.utf8_text(src).unwrap_or("") == "should" {
                        found = true;
                    }
                }
            }
            _ => {}
        }
    });
    found
}

fn python_has_skip_or_fixture_decorator(fn_node: Node<'_>, src: &[u8]) -> bool {
    let Some(parent) = fn_node.parent() else {
        return false;
    };
    if parent.kind() != "decorated_definition" {
        return false;
    }
    for i in 0..parent.named_child_count() {
        if let Some(child) = parent.named_child(i) {
            if child.kind() == "decorator" {
                let text = child.utf8_text(src).unwrap_or("");
                if text.contains("skip")
                    || text.contains("fixture")
                    || text.contains("abstractmethod")
                {
                    return true;
                }
            }
        }
    }
    false
}

fn py_body_has_assertion(body: Node<'_>, src: &[u8]) -> bool {
    let mut found = false;
    walk_ast(body, &mut |n| {
        if found {
            return;
        }
        match n.kind() {
            "assert_statement" | "raise_statement" => {
                found = true;
            }
            "call" => {
                if let Some(func) = n.child_by_field_name("function") {
                    let name = match func.kind() {
                        "identifier" => func.utf8_text(src).unwrap_or(""),
                        "attribute" => {
                            let attr = func
                                .child_by_field_name("attribute")
                                .and_then(|a| a.utf8_text(src).ok())
                                .unwrap_or("");
                            if attr == "skip" || attr == "xfail" {
                                found = true;
                                return;
                            }
                            attr
                        }
                        _ => "",
                    };
                    if is_assertion_helper_name(name) {
                        found = true;
                    }
                }
            }
            _ => {}
        }
    });
    found
}

fn rust_test_attr_line(fn_node: Node<'_>, src: &[u8]) -> Option<usize> {
    let mut cur = fn_node.prev_named_sibling();
    while let Some(prev) = cur {
        if prev.kind() == "attribute_item" {
            let txt = prev.utf8_text(src).unwrap_or("");
            let compact: String = txt.chars().filter(|c| !c.is_whitespace()).collect();
            if compact == "#[test]"
                || compact.ends_with("::test]")
                || compact.contains("::test(")
                || compact.starts_with("#[rstest")
                || compact.starts_with("#[test_case")
            {
                return Some(prev.start_position().row + 1);
            }
            cur = prev.prev_named_sibling();
        } else if prev.kind().contains("comment") {
            cur = prev.prev_named_sibling();
        } else {
            break;
        }
    }
    None
}

fn rust_has_should_panic_or_ignore_attr(fn_node: Node<'_>, src: &[u8]) -> bool {
    let mut cur = fn_node.prev_named_sibling();
    while let Some(prev) = cur {
        if prev.kind() == "attribute_item" {
            let txt = prev.utf8_text(src).unwrap_or("");
            let compact: String = txt.chars().filter(|c| !c.is_whitespace()).collect();
            if compact.contains("should_panic")
                || compact == "#[ignore]"
                || compact.starts_with("#[ignore(")
                || compact.starts_with("#[ignore=")
            {
                return true;
            }
            cur = prev.prev_named_sibling();
        } else if prev.kind().contains("comment") {
            cur = prev.prev_named_sibling();
        } else {
            break;
        }
    }
    false
}

fn rust_body_has_assertion(body: Node<'_>, returns_result: bool, src: &[u8]) -> bool {
    let mut found = false;
    walk_ast(body, &mut |n| {
        if found {
            return;
        }
        match n.kind() {
            "macro_invocation" => {
                if let Some(mac) = n.child_by_field_name("macro") {
                    let raw = mac.utf8_text(src).unwrap_or("");
                    let last = raw.rsplit("::").next().unwrap_or(raw);
                    let lower = last.to_ascii_lowercase();
                    if lower.starts_with("assert")
                        || lower.starts_with("debug_assert")
                        || matches!(lower.as_str(), "panic" | "unreachable")
                    {
                        found = true;
                    }
                }
            }
            "call_expression" => {
                if let Some(func) = n.child_by_field_name("function") {
                    let raw = func.utf8_text(src).unwrap_or("");
                    let last = raw
                        .rsplit("::")
                        .next()
                        .unwrap_or(raw)
                        .rsplit('.')
                        .next()
                        .unwrap_or(raw);
                    let lower = last.to_ascii_lowercase();
                    if lower.starts_with("assert")
                        || lower.starts_with("expect")
                        || lower.starts_with("check")
                        || lower.starts_with("verify")
                        || lower.starts_with("require")
                    {
                        found = true;
                    }
                }
            }
            "try_expression" if returns_result => {
                found = true;
            }
            _ => {}
        }
    });
    found
}

fn go_body_has_assertion(body: Node<'_>, src: &[u8]) -> bool {
    let mut found = false;
    walk_ast(body, &mut |n| {
        if found {
            return;
        }
        if n.kind() == "call_expression" {
            let Some(func) = n.child_by_field_name("function") else {
                return;
            };
            match func.kind() {
                "identifier" => {
                    let name = func.utf8_text(src).unwrap_or("");
                    if name == "panic" || is_assertion_helper_name(name) {
                        found = true;
                    }
                }
                "selector_expression" => {
                    let operand = func
                        .child_by_field_name("operand")
                        .and_then(|o| o.utf8_text(src).ok())
                        .unwrap_or("");
                    let field = func
                        .child_by_field_name("field")
                        .and_then(|f| f.utf8_text(src).ok())
                        .unwrap_or("");
                    if matches!(operand, "assert" | "require" | "is")
                        || matches!(
                            field,
                            "Error"
                                | "Errorf"
                                | "Fatal"
                                | "Fatalf"
                                | "Fail"
                                | "FailNow"
                                | "Skip"
                                | "Skipf"
                                | "SkipNow"
                        )
                        || is_assertion_helper_name(field)
                    {
                        found = true;
                    }
                }
                _ => {}
            }
        }
    });
    found
}

fn is_simple_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn child_by_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    for i in 0..node.child_count() {
        if let Some(c) = node.child(i) {
            if c.kind() == kind {
                return Some(c);
            }
        }
    }
    None
}

fn non_comment_named_children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut res = Vec::new();
    for i in 0..node.named_child_count() {
        if let Some(c) = node.named_child(i) {
            if !c.kind().contains("comment") {
                res.push(c);
            }
        }
    }
    res
}

fn count_non_comment_named(node: Node<'_>) -> usize {
    non_comment_named_children(node).len()
}
