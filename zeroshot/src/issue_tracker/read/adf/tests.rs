use serde_json::{Value, json};

use super::to_markdown;

fn text(value: &str) -> Value {
    json!({"type": "text", "text": value})
}

fn marked(value: &str, marks: Value) -> Value {
    json!({"type": "text", "text": value, "marks": marks})
}

fn node(kind: &str, content: Vec<Value>) -> Value {
    json!({"type": kind, "content": content})
}

fn with_attrs(kind: &str, attrs: Value, content: Vec<Value>) -> Value {
    json!({"type": kind, "attrs": attrs, "content": content})
}

fn p(value: &str) -> Value {
    node("paragraph", vec![text(value)])
}

fn render(content: Vec<Value>) -> String {
    to_markdown(&json!({"type": "doc", "version": 1, "content": content}))
}

#[test]
fn renders_each_node_kind_as_plain_markdown() {
    let task = |state: &str, value: &str| {
        with_attrs("taskItem", json!({"state": state}), vec![text(value)])
    };
    let cases: Vec<(Vec<Value>, &str)> = vec![
        (
            vec![p("user_service.py uses [1] and *args")],
            "user_service.py uses [1] and *args",
        ),
        (
            vec![node(
                "paragraph",
                vec![
                    marked("b", json!([{"type": "strong"}])),
                    marked("i", json!([{"type": "em"}])),
                    marked("s", json!([{"type": "strike"}])),
                    marked("a`b", json!([{"type": "code"}])),
                    marked(
                        "x",
                        json!([{"type": "link", "attrs": {"href": "https://e.com"}}, {"type": "underline"}]),
                    ),
                ],
            )],
            "**b***i*~~s~~``a`b``[x](https://e.com)",
        ),
        (
            vec![node(
                "paragraph",
                vec![
                    text("a"),
                    json!({"type": "hardBreak"}),
                    with_attrs("mention", json!({"id": "1", "text": "@Dana"}), vec![]),
                    with_attrs("mention", json!({"id": "557058:f00"}), vec![]),
                    with_attrs("emoji", json!({"shortName": ":ok:"}), vec![]),
                    with_attrs("status", json!({"text": "DONE"}), vec![]),
                    with_attrs("date", json!({"timestamp": "1764806400000"}), vec![]),
                    with_attrs("date", json!({"timestamp": "soon"}), vec![]),
                    with_attrs("inlineCard", json!({"url": "https://e.com/1"}), vec![]),
                    with_attrs("mediaInline", json!({"alt": "log.txt"}), vec![]),
                    json!({"type": "placeholder"}),
                ],
            )],
            "a\n@Dana@557058:f00:ok:[DONE]2025-12-04soonhttps://e.com/1[attachment: log.txt]",
        ),
        (
            vec![with_attrs(
                "heading",
                json!({"level": 9}),
                vec![text("Deep")],
            )],
            "###### Deep",
        ),
        (
            vec![with_attrs(
                "codeBlock",
                json!({"language": "js"}),
                vec![text("a ``` b\n")],
            )],
            "````js\na ``` b\n````",
        ),
        (
            vec![node("blockquote", vec![p("a"), p("b")])],
            "> a\n>\n> b",
        ),
        (
            vec![with_attrs(
                "panel",
                json!({"panelType": "warning"}),
                vec![p("Careful")],
            )],
            "> **warning:**\n> Careful",
        ),
        (
            vec![with_attrs(
                "expand",
                json!({"title": "More"}),
                vec![p("Hidden")],
            )],
            "**More**\n\nHidden",
        ),
        (vec![json!({"type": "rule"})], "---"),
        (
            vec![node(
                "mediaSingle",
                vec![with_attrs("media", json!({"id": "abc"}), vec![])],
            )],
            "[attachment: abc]",
        ),
        (
            vec![with_attrs(
                "blockCard",
                json!({"url": "https://e.com/2"}),
                vec![],
            )],
            "https://e.com/2",
        ),
        (
            vec![node(
                "table",
                vec![
                    node(
                        "tableRow",
                        vec![
                            node("tableHeader", vec![p("A")]),
                            node("tableHeader", vec![p("B")]),
                        ],
                    ),
                    node("tableRow", vec![node("tableCell", vec![p("x|y"), p("z")])]),
                ],
            )],
            "| A | B |\n| --- | --- |\n| x\\|y<br><br>z |  |",
        ),
        (
            vec![node("layoutSection", vec![p("kept")])],
            "kept\n\n[unsupported: layoutSection]",
        ),
        (
            vec![node("paragraph", vec![node("sparkle!", vec![text("t")])])],
            "t [unsupported: sparkle]",
        ),
    ];
    for (content, expected) in cases {
        assert_eq!(render(content.clone()), expected, "{content:?}");
    }
    let lists = vec![
        node(
            "bulletList",
            vec![
                node(
                    "listItem",
                    vec![
                        p("one"),
                        node("bulletList", vec![node("listItem", vec![p("nested")])]),
                    ],
                ),
                node("listItem", vec![p("two")]),
            ],
        ),
        with_attrs(
            "orderedList",
            json!({"order": 9}),
            vec![
                node("listItem", vec![p("nine")]),
                node("listItem", vec![p("ten")]),
            ],
        ),
        node(
            "taskList",
            vec![
                task("DONE", "done"),
                task("TODO", "open"),
                node("taskList", vec![task("TODO", "sub")]),
            ],
        ),
    ];
    assert_eq!(
        render(lists),
        "- one\n\n  - nested\n- two\n\n9. nine\n10. ten\n\n- [x] done\n- [ ] open\n  - [ ] sub"
    );
}

#[test]
fn tolerates_any_json() {
    for (document, expected) in [
        (Value::Null, ""),
        (json!("plain"), "plain"),
        (json!(42), "[unsupported: unknown]"),
        (json!([]), "[unsupported: unknown]"),
        (json!({"type": "doc", "content": "nope"}), ""),
        (
            json!({"type": "doc", "content": [{"type": "paragraph", "content": [{"type": "text"}]}]}),
            "",
        ),
        (
            json!({"type": "doc", "content": [{"type": "heading", "attrs": {"level": "x"}, "content": [{"type": "text", "text": "h"}]}]}),
            "# h",
        ),
        (
            json!({"type": "doc", "content": [{"type": "text", "text": "loose"}]}),
            "loose",
        ),
    ] {
        assert_eq!(to_markdown(&document), expected, "{document}");
    }
}

const REALISTIC_DOCUMENT: &str = r#"{
  "type": "doc",
  "version": 1,
  "content": [
    {"type": "heading", "attrs": {"level": 2}, "content": [{"type": "text", "text": "Login fails after upgrade"}]},
    {"type": "paragraph", "content": [
      {"type": "text", "text": "Since "},
      {"type": "text", "text": "v2.3", "marks": [{"type": "strong"}]},
      {"type": "text", "text": ", calling "},
      {"type": "text", "text": "auth.login()", "marks": [{"type": "code"}]},
      {"type": "text", "text": " returns 500. See "},
      {"type": "text", "text": "the runbook", "marks": [{"type": "link", "attrs": {"href": "https://example.com/runbook"}}]},
      {"type": "text", "text": "."}
    ]},
    {"type": "bulletList", "content": [
      {"type": "listItem", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Affects SSO users"}]}]},
      {"type": "listItem", "content": [{"type": "paragraph", "content": [
        {"type": "text", "text": "Reported by "},
        {"type": "mention", "attrs": {"id": "557058:f00", "text": "@Dana Lee", "accessLevel": ""}}
      ]}]}
    ]},
    {"type": "orderedList", "attrs": {"order": 1}, "content": [
      {"type": "listItem", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Open the login page"}]}]},
      {"type": "listItem", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Submit valid credentials"}]}]}
    ]},
    {"type": "codeBlock", "attrs": {"language": "js"}, "content": [
      {"type": "text", "text": "await auth.login(user, pass);\n// TypeError: token_type is undefined"}
    ]},
    {"type": "blockquote", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Worked fine on 2.2."}]}]},
    {"type": "panel", "attrs": {"panelType": "info"}, "content": [
      {"type": "paragraph", "content": [{"type": "text", "text": "Workaround: clear cookies."}]}
    ]},
    {"type": "expand", "attrs": {"title": "Server log"}, "content": [
      {"type": "paragraph", "content": [
        {"type": "text", "text": "Tracked in "},
        {"type": "inlineCard", "attrs": {"url": "https://example.atlassian.net/browse/OPS-12"}}
      ]}
    ]},
    {"type": "table", "attrs": {"isNumberColumnEnabled": false, "layout": "default"}, "content": [
      {"type": "tableRow", "content": [
        {"type": "tableHeader", "attrs": {}, "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Browser", "marks": [{"type": "strong"}]}]}]},
        {"type": "tableHeader", "attrs": {}, "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Result"}]}]}
      ]},
      {"type": "tableRow", "content": [
        {"type": "tableCell", "attrs": {}, "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Chrome"}]}]},
        {"type": "tableCell", "attrs": {}, "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Fails"}]}]}
      ]}
    ]},
    {"type": "rule"},
    {"type": "paragraph", "content": [
      {"type": "text", "text": "Thanks "},
      {"type": "mention", "attrs": {"id": "557058:f00", "text": "@Dana Lee"}},
      {"type": "text", "text": "!"}
    ]}
  ]
}"#;

#[test]
fn renders_a_realistic_issue_description() {
    let document: Value = serde_json::from_str(REALISTIC_DOCUMENT).expect("fixture is valid JSON");
    let expected = [
        "## Login fails after upgrade",
        "",
        "Since **v2.3**, calling `auth.login()` returns 500. See [the runbook](https://example.com/runbook).",
        "",
        "- Affects SSO users",
        "- Reported by @Dana Lee",
        "",
        "1. Open the login page",
        "2. Submit valid credentials",
        "",
        "```js",
        "await auth.login(user, pass);",
        "// TypeError: token_type is undefined",
        "```",
        "",
        "> Worked fine on 2.2.",
        "",
        "> **info:**",
        "> Workaround: clear cookies.",
        "",
        "**Server log**",
        "",
        "Tracked in https://example.atlassian.net/browse/OPS-12",
        "",
        "| **Browser** | Result |",
        "| --- | --- |",
        "| Chrome | Fails |",
        "",
        "---",
        "",
        "Thanks @Dana Lee!",
    ]
    .join("\n");
    assert_eq!(to_markdown(&document), expected);
}
