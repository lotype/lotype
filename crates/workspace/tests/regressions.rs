use lotype_core::Schema;
use lotype_workspace::{PageId, Workspace, markdown_io, wikilink};

fn test_schema() -> Schema {
    wikilink::extend_schema(Schema::builtin())
}

#[tokio::test]
async fn search_applies_tag_filter_before_limit_and_splits_punctuation_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let ws_path = dir.path().join("Search.lotypews");
    let mut ws = Workspace::open_or_create(&ws_path, test_schema())
        .await
        .unwrap();

    let (tagged, _) = ws
        .create_page(None, "Tagged Rust", Some("Deep rust systems notes."))
        .await
        .unwrap();
    ws.set_tags(&tagged.id, vec!["target".into()])
        .await
        .unwrap();

    for i in 0..5 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        ws.create_page(
            None,
            format!("Rust Note {i}"),
            Some("Rust rust rust systems notes."),
        )
        .await
        .unwrap();
    }

    let fts_hits = ws.search("rust", Some("target"), 2).unwrap();
    assert_eq!(fts_hits.len(), 1);
    assert_eq!(fts_hits[0].page_id, tagged.id);

    let recent_hits = ws.search("", Some("target"), 2).unwrap();
    assert_eq!(recent_hits.len(), 1);
    assert_eq!(recent_hits[0].page_id, tagged.id);

    let (punct, _) = ws
        .create_page(
            None,
            "Paths",
            Some("Inspect crates/workspace and std::io for release v0.1."),
        )
        .await
        .unwrap();
    for query in ["crates/workspace", "std::io", "v0.1"] {
        let hits = ws.search(query, None, 5).unwrap();
        assert!(
            hits.iter().any(|h| h.page_id == punct.id),
            "expected query {query:?} to match page"
        );
    }
}

#[tokio::test]
async fn non_ascii_page_id_short_and_duplicate_id_rejected_and_frontmatter_edge_cases() {
    assert_eq!(PageId::new("日本語123456789").short(), "日本語12345");

    let dir = tempfile::tempdir().unwrap();
    let ws_path = dir.path().join("Ids.lotypews");
    let mut ws = Workspace::open_or_create(&ws_path, test_schema())
        .await
        .unwrap();
    let dup_id = PageId::generate();
    ws.create_page_with_id(dup_id.clone(), None, "First", Some("one"))
        .await
        .unwrap();
    let err = ws
        .create_page_with_id(dup_id, None, "Duplicate", Some("two"))
        .await;
    assert!(err.is_err(), "expected duplicate page id to fail");
    assert_eq!(ws.manifest().all_pages().len(), 1);

    let meta = ws.manifest().all_pages().into_iter().next().unwrap();
    let mut tricky = meta;
    tricky.title = "Line1\nLine2 \"quoted\" \\path\\".to_owned();
    tricky.icon = Some("✨\t\"star\"".to_owned());
    tricky.tags = vec!["q1, 2026".to_owned(), "a\\b".to_owned()];
    tricky.favorite = true;

    let rendered = format!("{}Body text", markdown_io::format_frontmatter(&tricky));
    let (parsed, body) = markdown_io::parse_frontmatter(&rendered);
    assert_eq!(parsed.title.as_deref(), Some(tricky.title.as_str()));
    assert_eq!(parsed.icon.as_deref(), tricky.icon.as_deref());
    assert_eq!(parsed.tags, tricky.tags);
    assert!(parsed.favorite);
    assert_eq!(body, "Body text");

    let (empty_fm, empty_body) = markdown_io::parse_frontmatter("---\n---\nBody");
    assert_eq!(empty_fm, markdown_io::ParsedFrontmatter::default());
    assert_eq!(empty_body, "Body");

    let (eof_fm, eof_body) = markdown_io::parse_frontmatter("---\ntitle: \"EOF\"\n---");
    assert_eq!(eof_fm.title.as_deref(), Some("EOF"));
    assert_eq!(eof_body, "");
}

#[tokio::test]
async fn metadata_updates_refresh_mirrored_frontmatter_and_failed_import_leaves_no_orphan() {
    let dir = tempfile::tempdir().unwrap();
    let ws_path = dir.path().join("Mirror.lotypews");
    let mut ws = Workspace::open_or_create(&ws_path, test_schema())
        .await
        .unwrap();
    ws.set_auto_mirror_enabled(true).unwrap();

    let (page, _) = ws
        .create_page(None, "Alpha", Some("Hello mirror"))
        .await
        .unwrap();
    ws.set_icon(&page.id, Some("📘")).await.unwrap();
    ws.set_tags(&page.id, vec!["docs".into(), "q1, 2026".into()])
        .await
        .unwrap();
    ws.set_favorite(&page.id, true).await.unwrap();

    let vault = ws.bundle().markdown_dir();
    let mirrored_path = vault.join(markdown_io::mirror_filename(
        &ws.manifest().page(&page.id).unwrap(),
    ));
    let raw = std::fs::read_to_string(&mirrored_path).unwrap();
    let (fm, _) = markdown_io::parse_frontmatter(&raw);
    assert_eq!(fm.icon.as_deref(), Some("📘"));
    assert_eq!(fm.tags, vec!["docs", "q1, 2026"]);
    assert!(fm.favorite);

    // Rename without auto-mirror to simulate a stale old-slug file, then mirror_all_markdown.
    ws.set_auto_mirror_enabled(false).unwrap();
    ws.rename_page(&page.id, "Beta").await.unwrap();
    assert_eq!(ws.mirror_all_markdown().await.unwrap(), 1);
    let md_files: Vec<_> = std::fs::read_dir(&vault)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".md"))
        .collect();
    assert_eq!(
        md_files.len(),
        1,
        "expected stale old-slug file removed: {md_files:?}"
    );

    let empty_ws_path = dir.path().join("EmptySchema.lotypews");
    let mut empty_ws = Workspace::open_or_create(&empty_ws_path, Schema::new())
        .await
        .unwrap();
    let err = empty_ws.create_page(None, "Broken", Some("hello")).await;
    assert!(
        err.is_err(),
        "expected insert_markdown error when schema lacks paragraph"
    );
    assert!(empty_ws.manifest().all_pages().is_empty());
}
