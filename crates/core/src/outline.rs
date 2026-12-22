//! Language-aware outlines. A parse error in one declaration does not hide later items.
use super::*;
use tree_sitter::{Language, Node, Parser};

fn grammar(ext: &str) -> Option<Language> {
    Some(
        match ext {
            "rs" => tree_sitter_rust::LANGUAGE,
            "py" | "pyi" => tree_sitter_python::LANGUAGE,
            "go" => tree_sitter_go::LANGUAGE,
            "ts" | "mts" | "cts" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
            "tsx" => tree_sitter_typescript::LANGUAGE_TSX,
            "js" | "mjs" | "cjs" | "jsx" => tree_sitter_javascript::LANGUAGE,
            _ => return None,
        }
        .into(),
    )
}
pub(crate) fn outline(path: &Path, source: &str, max: u64) -> Result<String> {
    let mut out = String::new();
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    if let Some(language) = grammar(ext) {
        let mut parser = Parser::new();
        parser.set_language(&language)?;
        let tree = parser.parse(source, None).context("Parser stopped")?;
        let mut nodes = vec![(tree.root_node(), 0)];
        while let Some((n, depth)) = nodes.pop() {
            if depth >= max || out.len() > 48000 {
                continue;
            }
            let body = n.child_by_field_name("body");
            let kind = n.kind();
            let arrow = n
                .child_by_field_name("value")
                .filter(|v| matches!(v.kind(), "arrow_function" | "function_expression"));
            let symbol = matches!(
                kind,
                "function_definition"
                    | "class_definition"
                    | "function_declaration"
                    | "function_signature"
                    | "method_definition"
                    | "class_declaration"
                    | "interface_declaration"
                    | "type_alias_declaration"
                    | "method_signature"
                    | "enum_declaration"
                    | "abstract_class_declaration"
                    | "method_declaration"
                    | "type_spec"
                    | "struct_item"
                    | "enum_item"
                    | "impl_item"
                    | "function_item"
                    | "function_signature_item"
                    | "type_item"
                    | "trait_item"
                    | "mod_item"
                    | "const_item"
                    | "static_item"
                    | "macro_definition"
            ) || arrow.is_some();
            if symbol {
                let block = arrow.and_then(|v| v.child_by_field_name("body")).or(body);
                let end = block.map_or(n.end_byte(), |v| v.start_byte());
                let sig = source[n.start_byte()..end]
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                out += &format!(
                    "{:>4} │ {}{}\n",
                    n.start_position().row + 1,
                    "  ".repeat(depth as usize),
                    clip(&sig, 420)
                );
                if matches!(ext, "py" | "pyi")
                    && let Some(doc) = block
                        .and_then(|b| b.named_child(0))
                        .and_then(|v| v.named_child(0))
                        .filter(|v| v.kind() == "string")
                {
                    let doc = fragment(doc, source)
                        .trim_matches(['\'', '"', '\n'])
                        .lines()
                        .next()
                        .unwrap_or("");
                    out += &format!(
                        "     │ {}{}\n",
                        "  ".repeat(depth as usize + 1),
                        clip(doc, 160)
                    );
                }
            }
            if matches!(
                kind,
                "string" | "comment" | "line_comment" | "block_comment"
            ) {
                continue;
            }
            for i in (0..n.named_child_count()).rev() {
                if let Some(child) = n.named_child(i as u32) {
                    nodes.push((child, depth + u64::from(symbol)))
                }
            }
        }
    } else {
        let pattern = regex::Regex::new(
            r"^\s*(?:#{1,6}\s+|(?:pub\s+|static\s+|public\s+|private\s+)*(?:class|fn|def|function|interface|struct|enum|type|trait|func|module|impl)\s+)",
        )?;
        let mut fenced = false;
        for (i, line) in source.lines().enumerate() {
            if line.starts_with("~~~") || line.starts_with("\u{60}\u{60}\u{60}") {
                fenced = !fenced
            }
            if !fenced
                && pattern.is_match(line)
                && line.chars().take_while(|&c| c == '#').count() <= max as usize
            {
                out += &format!("{:>4} │ {line}\n", i + 1)
            }
        }
    }
    Ok(out)
}
fn fragment<'a>(n: Node<'_>, src: &'a str) -> &'a str {
    &src[n.byte_range()]
}
pub fn pdf(path: &Path, selection: Option<&str>) -> Result<String> {
    let pages = pdf_extract::extract_text_by_pages(path).map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(!pages.is_empty(), "PDF has no extractable text");
    let mut selected = std::collections::BTreeSet::new();
    if let Some(spec) = selection {
        for range in spec.split(',').map(str::trim) {
            let (a, b) = range.split_once('-').unwrap_or((range, range));
            let (start, end) = (a.trim().parse::<usize>()?, b.trim().parse::<usize>()?);
            ensure!(
                start > 0 && start <= end && end <= pages.len(),
                "Invalid page range"
            );
            selected.extend(start..=end);
        }
    } else {
        ensure!(
            pages.len() <= 10,
            "{} pages. Specify pages, for example 1-5",
            pages.len()
        );
        selected.extend(1..=pages.len());
    }
    Ok(selected
        .into_iter()
        .map(|i| format!("Page {i}\n{}\n", pages[i - 1]))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_symbols() {
        let code = "class Test:\n    def run(self,\n            arg):\n        \"\"\"Short help.\"\"\"\n        pass\n";
        let o = outline(Path::new("a.py"), code, 2).unwrap();
        assert!(
            o.contains("def run(self, arg)") && o.contains("Short help.") && !o.contains("pass")
        );
        assert!(!outline(Path::new("a.py"), code, 1).unwrap().contains("run"));
        for (name, code) in [
            ("a.ts", "export const run = (arg: number) => arg + 1;"),
            ("a.rs", "impl Test { fn run(&self) {} }"),
            ("a.go", "package p\nfunc run() {}"),
            ("a.js", "class Test {run() {}}"),
        ] {
            assert!(
                outline(Path::new(name), code, 2).unwrap().contains("run"),
                "{name}"
            );
        }
    }
}
