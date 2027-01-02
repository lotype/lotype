use super::{convert_html, html_to_markdown};

#[test]
fn converts_headings_paragraphs_and_inline_marks() {
    let html = r#"
        <h2>Title &amp; Subtitle</h2>
        <p>Hello <strong>bold </strong><em>italic</em> <s>gone</s> and <code>a`b</code>.</p>
    "#;
    let (md, rich) = convert_html(html);
    assert!(rich);
    assert_eq!(
        md,
        "## Title & Subtitle\n\nHello **bold** *italic* ~~gone~~ and ``a`b``."
    );
}

#[test]
fn converts_links_images_and_ignores_data_uris() {
    let html = r#"
        <p><a href="https://lotype.dev">Lotype</a> and <a href="https://example.com/a (b)">Doc</a></p>
        <p><img src="https://example.com/x.png" alt="pic"><img src="data:image/png;base64,AAAA" alt="skip"></p>
    "#;
    assert_eq!(
        html_to_markdown(html),
        "[Lotype](https://lotype.dev) and [Doc](<https://example.com/a (b)>)\n\n![pic](https://example.com/x.png)"
    );
}

#[test]
fn converts_nested_and_task_lists() {
    let html = r#"
        <ul>
            <li>One<ul><li>Nested</li></ul></li>
            <li><input type="checkbox" checked>Done</li>
            <li><input type="checkbox">Todo</li>
        </ul>
        <ol start="3">
            <li>Third</li>
            <li>Fourth</li>
        </ol>
    "#;
    assert_eq!(
        html_to_markdown(html),
        "- One\n  - Nested\n- [x] Done\n- [ ] Todo\n\n3. Third\n4. Fourth"
    );
}

#[test]
fn converts_code_blocks_blockquotes_hr_and_tables() {
    let html = r#"
        <pre><code class="language-rust">fn main() {
    println!("hi");
}
</code></pre>
        <blockquote><p>Line 1</p><p>Line 2</p></blockquote>
        <hr>
        <table>
            <thead><tr><th>A</th><th>B | C</th></tr></thead>
            <tbody><tr><td>1</td><td>2</td></tr></tbody>
        </table>
    "#;
    assert_eq!(
        html_to_markdown(html),
        "```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\n> Line 1\n>\n> Line 2\n\n---\n\n| A | B \\| C |\n| --- | --- |\n| 1 | 2 |"
    );
}

#[test]
fn strips_metadata_and_handles_google_docs_wrapper() {
    let html = r#"
        <!--StartFragment-->
        <head><title>Ignored</title><style>p { color: red; }</style></head>
        <script>alert(1)</script>
        <b style="font-weight:normal;" id="docs-internal-guid-1">
            <p><span style="font-weight:700">Bold</span> and <span style="font-style:italic">Em</span></p>
        </b>
        <!--EndFragment-->
    "#;
    let (md, rich) = convert_html(html);
    assert!(rich);
    assert_eq!(md, "**Bold** and *Em*");
}

#[test]
fn decodes_named_and_numeric_entities() {
    let html = "<p>A &mdash; B &#65; &#x1F600; &lt;tag&gt;&nbsp;ok</p>";
    let (md, rich) = convert_html(html);
    assert!(!rich);
    assert_eq!(md, "A — B A 😀 <tag> ok");
}

#[test]
fn marks_plain_code_editor_span_wrapper_as_not_rich() {
    let html = r#"<div style="color:#fff"><span>fn</span> <span>main() {}</span></div>"#;
    let (md, rich) = convert_html(html);
    assert!(!rich);
    assert_eq!(md, "fn main() {}");
}

#[test]
fn closes_unclosed_tags_at_ancestor_boundary() {
    assert_eq!(
        html_to_markdown("<ul><li><p>one</li><li>two</li></ul>"),
        "- one\n- two"
    );
    assert_eq!(html_to_markdown("<p><span>one</p><p>two</p>"), "one\n\ntwo");
    assert_eq!(
        html_to_markdown("<table><tr><td><p>a</td><td>b</td></tr></table>"),
        "| a | b |\n| --- | --- |"
    );
    assert_eq!(html_to_markdown("<ul><li>one</ul>"), "- one");
}

#[test]
fn blocks_uppercase_dangerous_schemes_and_sanitizes_links() {
    let html = concat!(
        r#"<p><a href="JAVASCRIPT:alert(1)">bad</a> "#,
        r#"<img src="DATA:image/png;base64,AAAA" alt="skip"> "#,
        r#"<a href="java&#x09;script:alert(1)">tab</a> "#,
        r#"<a href="https://example.com/a>b">angle</a> "#,
        r#"<a href="https://example.com">[x]</a></p>"#,
    );
    assert_eq!(
        html_to_markdown(html),
        "bad tab [angle](<https://example.com/a%3Eb>) [\\[x\\]](https://example.com)"
    );
}
