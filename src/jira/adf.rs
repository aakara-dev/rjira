//! Atlassian Document Format: Cloud v3 returns descriptions and comments as
//! ADF JSON and expects it for new comments.

use serde_json::{Value, json};

/// Plain text to an ADF doc: blank lines separate paragraphs, single newlines
/// become hard breaks.
pub fn from_text(text: &str) -> Value {
    let paragraphs: Vec<Value> = text
        .trim()
        .split("\n\n")
        .filter(|p| !p.trim().is_empty())
        .map(|p| {
            let mut content = Vec::new();
            for (i, line) in p.lines().enumerate() {
                if i > 0 {
                    content.push(json!({"type": "hardBreak"}));
                }
                if !line.is_empty() {
                    content.push(json!({"type": "text", "text": line}));
                }
            }
            json!({"type": "paragraph", "content": content})
        })
        .collect();
    json!({"type": "doc", "version": 1, "content": paragraphs})
}

/// ADF to readable text lines (markdown-like). Plain strings pass through, so
/// Data Center (v2) wiki-markup bodies render as written.
pub fn to_lines(v: &Value) -> Vec<String> {
    if let Some(s) = v.as_str() {
        return s.lines().map(str::to_owned).collect();
    }
    let mut out = Vec::new();
    block(v, "", &mut out);
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    out
}

fn children(v: &Value) -> &[Value] {
    v["content"].as_array().map_or(&[], Vec::as_slice)
}

fn block(v: &Value, indent: &str, out: &mut Vec<String>) {
    match v["type"].as_str().unwrap_or("") {
        "doc" => children(v).iter().for_each(|c| block(c, indent, out)),
        "paragraph" => {
            for l in inline_all(children(v)).lines() {
                out.push(format!("{indent}{l}"));
            }
            out.push(String::new());
        }
        "heading" => {
            let level = v["attrs"]["level"].as_u64().unwrap_or(1).clamp(1, 6) as usize;
            out.push(format!(
                "{indent}{} {}",
                "#".repeat(level),
                inline_all(children(v))
            ));
            out.push(String::new());
        }
        "bulletList" | "orderedList" => {
            let ordered = v["type"] == "orderedList";
            let start = v["attrs"]["order"].as_u64().unwrap_or(1);
            for (i, item) in children(v).iter().enumerate() {
                let marker = if ordered {
                    format!("{}. ", start + i as u64)
                } else {
                    "- ".into()
                };
                let mut sub = Vec::new();
                children(item).iter().for_each(|c| block(c, "", &mut sub));
                sub.retain(|l| !l.trim().is_empty());
                for (j, l) in sub.iter().enumerate() {
                    let lead = if j == 0 {
                        marker.clone()
                    } else {
                        " ".repeat(marker.len())
                    };
                    out.push(format!("{indent}{lead}{l}"));
                }
            }
            out.push(String::new());
        }
        "codeBlock" => {
            out.push(format!(
                "{indent}```{}",
                v["attrs"]["language"].as_str().unwrap_or("")
            ));
            for l in inline_all(children(v)).lines() {
                out.push(format!("{indent}{l}"));
            }
            out.push(format!("{indent}```"));
            out.push(String::new());
        }
        "blockquote" | "panel" => {
            let mut sub = Vec::new();
            children(v).iter().for_each(|c| block(c, "", &mut sub));
            sub.iter()
                .filter(|l| !l.trim().is_empty())
                .for_each(|l| out.push(format!("{indent}│ {l}")));
            out.push(String::new());
        }
        "rule" => {
            out.push(format!("{indent}───"));
            out.push(String::new());
        }
        "table" => {
            for row in children(v) {
                let cells: Vec<String> = children(row)
                    .iter()
                    .map(|cell| {
                        let mut sub = Vec::new();
                        children(cell).iter().for_each(|c| block(c, "", &mut sub));
                        sub.into_iter()
                            .filter(|l| !l.trim().is_empty())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect();
                out.push(format!("{indent}| {} |", cells.join(" | ")));
            }
            out.push(String::new());
        }
        "mediaSingle" | "mediaGroup" => {
            out.push(format!("{indent}[attachment]"));
            out.push(String::new());
        }
        // Unknown block: render whatever inline text it holds.
        _ => {
            let t = inline(v);
            if !t.is_empty() {
                out.push(format!("{indent}{t}"));
            }
        }
    }
}

fn inline_all(nodes: &[Value]) -> String {
    nodes.iter().map(inline).collect()
}

fn inline(v: &Value) -> String {
    match v["type"].as_str().unwrap_or("") {
        "text" => {
            let text = v["text"].as_str().unwrap_or("");
            let marks = v["marks"].as_array().map_or(&[][..], Vec::as_slice);
            if marks.iter().any(|m| m["type"] == "code") {
                return format!("`{text}`");
            }
            match marks
                .iter()
                .find(|m| m["type"] == "link")
                .and_then(|m| m["attrs"]["href"].as_str())
            {
                Some(href) if href != text => format!("{text} <{href}>"),
                _ => text.to_owned(),
            }
        }
        "hardBreak" => "\n".into(),
        "mention" => {
            let t = v["attrs"]["text"].as_str().unwrap_or("someone");
            if t.starts_with('@') {
                t.to_owned()
            } else {
                format!("@{t}")
            }
        }
        "emoji" => v["attrs"]["text"]
            .as_str()
            .or(v["attrs"]["shortName"].as_str())
            .unwrap_or("")
            .to_owned(),
        "inlineCard" | "blockCard" => v["attrs"]["url"].as_str().unwrap_or("").to_owned(),
        "status" => format!("[{}]", v["attrs"]["text"].as_str().unwrap_or("")),
        "date" => v["attrs"]["timestamp"].as_str().unwrap_or("").to_owned(),
        _ => inline_all(children(v)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trips_through_adf() {
        let doc = from_text("first line\nsecond\n\nnext para");
        assert_eq!(to_lines(&doc), ["first line", "second", "", "next para"]);
    }

    #[test]
    fn renders_common_nodes() {
        let doc = json!({"type":"doc","content":[
            {"type":"heading","attrs":{"level":2},"content":[{"type":"text","text":"Plan"}]},
            {"type":"paragraph","content":[
                {"type":"text","text":"ping "},
                {"type":"mention","attrs":{"text":"@Ada"}},
                {"type":"text","text":" see "},
                {"type":"text","text":"docs","marks":[{"type":"link","attrs":{"href":"https://x.dev"}}]},
                {"type":"text","text":" and "},
                {"type":"text","text":"run()","marks":[{"type":"code"}]}]},
            {"type":"bulletList","content":[
                {"type":"listItem","content":[{"type":"paragraph","content":[{"type":"text","text":"one"}]}]},
                {"type":"listItem","content":[{"type":"paragraph","content":[{"type":"text","text":"two"}]}]}]},
            {"type":"codeBlock","attrs":{"language":"sql"},"content":[{"type":"text","text":"select 1"}]}
        ]});
        assert_eq!(
            to_lines(&doc),
            [
                "## Plan",
                "",
                "ping @Ada see docs <https://x.dev> and `run()`",
                "",
                "- one",
                "- two",
                "",
                "```sql",
                "select 1",
                "```"
            ]
        );
    }

    #[test]
    fn plain_string_body_passes_through() {
        assert_eq!(to_lines(&json!("a\nb")), ["a", "b"]);
    }
}
