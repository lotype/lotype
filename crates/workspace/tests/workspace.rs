use lotype_core::{Document, Schema, block};
use lotype_workspace::{Workspace, markdown_io, wikilink};

fn test_schema() -> Schema {
    wikilink::extend_schema(Schema::builtin())
}

#[tokio::test]
async fn workspace_lifecycle_wikilinks_backlinks_search_and_mirror() {
    let dir = tempfile::tempdir().unwrap();
    let ws_path = dir.path().join("Notes.lotypews");
    let mut ws = Workspace::open_or_create(&ws_path, test_schema())
        .await
        .unwrap();
    ws.set_auto_mirror_enabled(true).unwrap();

    let (target, _) = ws
        .create_page(
            None,
            "Rust Architecture",
            Some("# Rust Architecture\n\nFast native apps."),
        )
        .await
        .unwrap();
    ws.set_tags(
        &target.id,
        vec!["#rust".into(), "design".into(), "rust".into()],
    )
    .await
    .unwrap();
    ws.set_favorite(&target.id, true).await.unwrap();

    let (source, mut src_doc) = ws
        .create_page(Some(&target.id), "Meeting Notes", None)
        .await
        .unwrap();
    let p = src_doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    src_doc.insert_text(p, 0, "Discussed ").unwrap();
    let atom = wikilink::make_atom(target.id.as_str(), "Rust Architecture");
    src_doc
        .insert_spans(p, 10, &[lotype_core::Span::atom(atom, Default::default())])
        .unwrap();
    ws.save_page_snapshot(&source.id, &src_doc).await.unwrap();

    // Backlink indexed on target.
    let links = ws.backlinks_to(&target.id).unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].source_page_id, source.id);
    assert_eq!(links[0].source_title, "Meeting Notes");

    // FTS5 search + tag filter.
    let hits = ws.search("native", Some("rust"), 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page_id, target.id);
    assert_eq!(hits[0].tags, vec!["rust", "design"]);

    // Rename target without rewriting source document; mirrored Markdown resolves new title!
    ws.rename_page(&target.id, "Native Rust").await.unwrap();
    let src_after = ws.load_page(&source.id).await.unwrap();
    let rendered = markdown_io::render_page_markdown(
        &ws.manifest().page(&source.id).unwrap(),
        &src_after,
        ws.manifest(),
    );
    assert!(rendered.contains("[[Native Rust]]"), "got: {rendered}");
    assert!(rendered.contains("title: \"Meeting Notes\""));

    // Trash + restore lifecycle.
    ws.trash_page(&source.id).await.unwrap();
    assert!(ws.backlinks_to(&target.id).unwrap().is_empty());
    assert_eq!(ws.manifest().trash().len(), 1);

    ws.restore_page(&source.id).await.unwrap();
    assert_eq!(ws.backlinks_to(&target.id).unwrap().len(), 1);
    assert!(ws.manifest().trash().is_empty());

    // Reopen from disk and confirm manifest + FTS5 survived.
    drop(ws);
    let reopened = Workspace::open_existing(&ws_path, test_schema())
        .await
        .unwrap();
    assert_eq!(reopened.manifest().favorites().len(), 1);
    assert_eq!(reopened.manifest().favorites()[0].title, "Native Rust");
    assert_eq!(reopened.search("Discussed", None, 10).unwrap().len(), 1);
}

#[tokio::test]
async fn import_markdown_with_frontmatter_and_welcome_seed() {
    let dir = tempfile::tempdir().unwrap();
    let ws_path = dir.path().join("Seed.lotypews");
    let mut ws = Workspace::open_or_create(&ws_path, test_schema())
        .await
        .unwrap();
    let welcome = ws.seed_welcome_if_empty().await.unwrap().unwrap();
    assert_eq!(welcome.title, "Welcome to Lotype");
    assert!(ws.seed_welcome_if_empty().await.unwrap().is_none());

    let md_file = dir.path().join("sample.md");
    std::fs::write(
        &md_file,
        "---\ntitle: \"Imported Note\"\nicon: \"📝\"\ntags: [\"alpha\", \"beta\"]\nfavorite: true\n---\n\nHello **world**!\n",
    )
    .unwrap();
    let imported = ws.import_markdown_file(&md_file, None).await.unwrap();
    assert_eq!(imported.title, "Imported Note");
    assert_eq!(imported.icon.as_deref(), Some("📝"));
    assert_eq!(imported.tags, vec!["alpha", "beta"]);
    assert!(imported.favorite);

    let doc: Document = ws.load_page(&imported.id).await.unwrap();
    assert!(doc.to_markdown().contains("Hello **world**!"));
}

#[tokio::test]
async fn trash_descendants_restore_orphan_and_permanent_delete_persists() {
    let dir = tempfile::tempdir().unwrap();
    let ws_path = dir.path().join("TrashTest.lotypews");
    let mut ws = Workspace::open_or_create(&ws_path, test_schema())
        .await
        .unwrap();

    let (parent, _) = ws
        .create_page(None, "Parent Page", Some("Parent unique body"))
        .await
        .unwrap();
    let (child, _) = ws
        .create_page(Some(&parent.id), "Child Page", Some("Child unique body"))
        .await
        .unwrap();

    // Trashing parent also hides child from FTS5 search.
    let affected = ws.trash_page(&parent.id).await.unwrap();
    assert_eq!(affected.len(), 2);
    assert!(ws.search("Child unique", None, 10).unwrap().is_empty());

    // Restoring child while parent stays trashed promotes child to root.
    ws.restore_page(&child.id).await.unwrap();
    let active_roots: Vec<_> = ws.active_tree().into_iter().map(|n| n.meta.id).collect();
    assert_eq!(active_roots, vec![child.id.clone()]);
    assert_eq!(ws.search("Child unique", None, 10).unwrap().len(), 1);

    // Permanently deleting parent must NOT resurrect on reopen.
    ws.delete_permanently(&parent.id).await.unwrap();
    drop(ws);

    let reopened = Workspace::open_existing(&ws_path, test_schema())
        .await
        .unwrap();
    assert!(reopened.manifest().page(&parent.id).is_none());
    assert!(reopened.manifest().trash().is_empty());
    assert_eq!(reopened.active_tree().len(), 1);
    assert_eq!(reopened.active_tree()[0].meta.id, child.id);
}

#[tokio::test]
async fn trash_and_restore_survive_multiple_reopens_and_sqlite_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let ws_a = dir.path().join("WorkspaceA");
    let ws_b = dir.path().join("WorkspaceB");

    // Create Workspace A with 3 pages (multiple manifest updates -> forces SQLite merge on reopen).
    let (p1, p2, p3) = {
        let mut ws = Workspace::open_or_create(&ws_a, test_schema())
            .await
            .unwrap();
        let (a, _) = ws.create_page(None, "Alpha", Some("alpha")).await.unwrap();
        let (b, _) = ws.create_page(None, "Beta", Some("beta")).await.unwrap();
        let (c, _) = ws.create_page(None, "Gamma", Some("gamma")).await.unwrap();
        (a.id, b.id, c.id)
    };

    // Switch to Workspace B and back to A.
    {
        let mut b = Workspace::open_or_create(&ws_b, test_schema())
            .await
            .unwrap();
        b.create_page(None, "Other", Some("other")).await.unwrap();
    }

    // Reopen A, trash Alpha and Beta, close.
    {
        let mut ws = Workspace::open_existing(&ws_a, test_schema())
            .await
            .unwrap();
        ws.trash_page(&p1).await.unwrap();
        ws.trash_page(&p2).await.unwrap();
        assert_eq!(ws.manifest().trash().len(), 2);
        assert_eq!(ws.active_tree().len(), 1);
    }

    // Reopen A: Alpha & Beta must still be in Trash, Gamma active.
    {
        let mut ws = Workspace::open_existing(&ws_a, test_schema())
            .await
            .unwrap();
        let trash_ids: Vec<_> = ws.manifest().trash().into_iter().map(|m| m.id).collect();
        assert_eq!(trash_ids.len(), 2, "expected 2 trashed, got {trash_ids:?}");
        assert!(trash_ids.contains(&p1));
        assert!(trash_ids.contains(&p2));
        assert_eq!(ws.active_tree().len(), 1);
        assert_eq!(ws.active_tree()[0].meta.id, p3);

        // Restore Alpha, permanently delete Beta.
        ws.restore_page(&p1).await.unwrap();
        ws.delete_permanently(&p2).await.unwrap();
    }

    // Reopen A again: Trash must be EMPTY, Alpha & Gamma active, Beta gone.
    {
        let ws = Workspace::open_existing(&ws_a, test_schema())
            .await
            .unwrap();
        assert!(
            ws.manifest().trash().is_empty(),
            "expected empty trash, got {:?}",
            ws.manifest().trash()
        );
        let active_ids: Vec<_> = ws.active_tree().into_iter().map(|n| n.meta.id).collect();
        assert_eq!(active_ids.len(), 2, "expected 2 active, got {active_ids:?}");
        assert!(active_ids.contains(&p1));
        assert!(active_ids.contains(&p3));
        assert!(ws.manifest().page(&p2).is_none());
    }
}

#[tokio::test]
async fn table_cells_are_indexed_for_fts_and_wikilink_backlinks() {
    let dir = tempfile::tempdir().unwrap();
    let ws_path = dir.path().join("Tables.lotypews");
    let mut ws = Workspace::open_or_create(&ws_path, test_schema())
        .await
        .unwrap();
    ws.seed_welcome_if_empty().await.unwrap();

    // "Shortcuts & Tips" body is a Markdown table.
    let cmd_hits = ws.search("Command Palette", None, 10).unwrap();
    assert!(
        cmd_hits.iter().any(|h| h.title == "Shortcuts & Tips"),
        "expected table content match for Command Palette, got {cmd_hits:?}"
    );
    let bl_hits = ws.search("Backlinks", None, 10).unwrap();
    assert!(
        bl_hits.iter().any(|h| h.title == "Shortcuts & Tips"),
        "expected table content match for Backlinks, got {bl_hits:?}"
    );

    let (target, _) = ws
        .create_page(None, "Target Spec", Some("Target body"))
        .await
        .unwrap();
    let (source, mut src_doc) = ws
        .create_page(
            None,
            "Index Page",
            Some("| Item | Link |\n| --- | --- |\n| Spec | See |\n"),
        )
        .await
        .unwrap();
    let table_id = src_doc
        .blocks()
        .into_iter()
        .find(|id| src_doc.block_type(*id).ok().as_deref() == Some(block::TABLE))
        .expect("table block");
    let rows = src_doc.children(Some(table_id)).unwrap();
    let cols = src_doc.columns(table_id).unwrap();
    let cell = src_doc.cell(rows[1], cols[1]).unwrap();
    let len = src_doc.plain_text(cell).unwrap().len();
    let atom = wikilink::make_atom(target.id.as_str(), "Target Spec");
    src_doc
        .insert_spans(
            cell,
            len,
            &[lotype_core::Span::atom(atom, Default::default())],
        )
        .unwrap();
    ws.save_page_snapshot(&source.id, &src_doc).await.unwrap();

    let backlinks = ws.backlinks_to(&target.id).unwrap();
    assert_eq!(backlinks.len(), 1);
    assert_eq!(backlinks[0].source_page_id, source.id);
    assert!(backlinks[0].snippet.contains("See"));
}

#[tokio::test]
async fn asset_bundle_rejects_traversal_drive_prefix_unsanitized_ext_and_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let ws_path = dir.path().join("Assets.lotypews");
    let ws = Workspace::open_or_create(&ws_path, test_schema())
        .await
        .unwrap();
    let bundle = ws.bundle();

    // Traversal and Windows drive-prefix references are rejected.
    assert!(
        bundle
            .resolve_asset("lotype://asset/../workspace.db")
            .is_none()
    );
    assert!(
        bundle
            .resolve_asset("lotype://asset/C:secret.png")
            .is_none()
    );

    // Unsanitized extensions are stripped.
    let uri = bundle.store_asset_bytes(b"hello", Some("../evil")).unwrap();
    let name = uri
        .strip_prefix("lotype://asset/")
        .expect("missing asset uri prefix");
    assert!(
        !name.contains('.') && !name.contains('/'),
        "expected stripped extension, got {name}"
    );
    assert!(bundle.resolve_asset(&uri).is_some());

    #[cfg(unix)]
    {
        use sha2::{Digest, Sha256};

        let outside = dir.path().join("outside.txt");
        std::fs::write(&outside, b"host secret").unwrap();
        let link_path = bundle.assets_dir().join("escape.txt");
        std::os::unix::fs::symlink(&outside, &link_path).unwrap();
        assert!(bundle.resolve_asset("lotype://asset/escape.txt").is_none());

        let payload = b"dangling payload";
        let digest = Sha256::digest(payload);
        let hash = hex::encode(&digest[..16]);
        let dangling_target = dir.path().join("never-create.txt");
        let dangling_link = bundle.assets_dir().join(format!("{hash}.txt"));
        std::os::unix::fs::symlink(&dangling_target, &dangling_link).unwrap();
        let err = bundle.store_asset_bytes(payload, Some("txt")).unwrap_err();
        assert!(
            matches!(err, lotype_workspace::WorkspaceError::InvalidBundle(_)),
            "expected InvalidBundle, got {err:?}"
        );
        assert!(!dangling_target.exists());
    }
}

#[tokio::test]
async fn repeated_save_page_snapshot_keeps_single_sqlite_row() {
    let dir = tempfile::tempdir().unwrap();
    let ws_path = dir.path().join("Compact.lotypews");
    let mut ws = Workspace::open_or_create(&ws_path, test_schema())
        .await
        .unwrap();
    let (page, mut doc) = ws
        .create_page(None, "Scratch", Some("start"))
        .await
        .unwrap();
    let p = doc.blocks()[0];
    for i in 1..=20 {
        let len = doc.plain_text(p).unwrap().len();
        doc.insert_text(p, len, &format!(" {i}")).unwrap();
        ws.save_page_snapshot(&page.id, &doc).await.unwrap();
    }

    let conn = rusqlite::Connection::open(ws.bundle().db_path()).unwrap();
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM lotype_updates WHERE doc = ?1",
            [page.id.doc_id().as_str()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1, "expected compacted single snapshot row");
    drop(conn);
    drop(ws);

    let reopened = Workspace::open_existing(&ws_path, test_schema())
        .await
        .unwrap();
    let loaded = reopened.load_page(&page.id).await.unwrap();
    assert!(loaded.to_markdown().contains("19 20"));
}

#[tokio::test]
async fn preassigned_wikilink_page_id_keeps_backlinks_across_renames() {
    use lotype_workspace::PageId;

    let dir = tempfile::tempdir().unwrap();
    let ws_path = dir.path().join("Links.lotypews");
    let mut ws = Workspace::open_or_create(&ws_path, test_schema())
        .await
        .unwrap();
    let (source, mut src_doc) = ws.create_page(None, "Source", None).await.unwrap();
    let target_id = PageId::generate();
    let p = src_doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    let atom = wikilink::make_atom(target_id.as_str(), "Future Page");
    src_doc
        .insert_spans(p, 0, &[lotype_core::Span::atom(atom, Default::default())])
        .unwrap();
    ws.save_page_snapshot(&source.id, &src_doc).await.unwrap();

    let created = ws
        .resolve_or_create_page(Some(&target_id), "Future Page")
        .await
        .unwrap();
    assert_eq!(created.id, target_id);
    assert_eq!(ws.backlinks_to(&target_id).unwrap().len(), 1);

    ws.rename_page(&target_id, "Renamed Page").await.unwrap();
    let resolved = ws
        .resolve_or_create_page(Some(&target_id), "Future Page")
        .await
        .unwrap();
    assert_eq!(resolved.id, target_id);
    assert_eq!(resolved.title, "Renamed Page");
    assert_eq!(ws.manifest().all_pages().len(), 2);
}
