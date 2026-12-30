//! Schema manifest exchange and HTTP upgrade negotiation constants for
//! backward-compatible collaboration handshakes (Option C).

use std::collections::{HashMap, HashSet};

use loro::{ExpandType, StyleConfig, StyleConfigMap};

use crate::{Content, Document, Error, Expand, Result, Role, Schema};

/// HTTP header carrying the client's sync protocol version during WebSocket upgrade.
pub const SYNC_PROTOCOL_HEADER: &str = "x-lotype-protocol";

/// Current sync protocol version advertised during WebSocket upgrade.
pub const SYNC_PROTOCOL_VERSION: u16 = 1;

/// HTTP header listing comma-separated optional sync capabilities during upgrade.
pub const SYNC_CAPABILITIES_HEADER: &str = "x-lotype-capabilities";

/// Capability token enabling [`SchemaManifest`] frames (tag [`SYNC_MANIFEST_TAG`])
/// after WebSocket upgrade without modifying `SyncMessage`.
pub const SYNC_CAP_SCHEMA_MANIFEST: &str = "schema-manifest";

/// Binary WebSocket frame tag for a [`SchemaManifest`] message when
/// [`SYNC_CAP_SCHEMA_MANIFEST`] has been negotiated during upgrade.
pub const SYNC_MANIFEST_TAG: u8 = 4;

/// Maximum encoded byte length of a [`SchemaManifest`] payload.
pub const MAX_MANIFEST_BYTES: usize = 16 * 1024;

/// Maximum number of entries per manifest section.
const MAX_ENTRIES: usize = 512;

/// Maximum UTF-8 byte length of a single identifier in a manifest.
const MAX_NAME_BYTES: usize = 128;

/// Serializable description of a mark's typing expansion behavior.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkManifest {
    /// Mark name.
    pub name: String,
    /// Expansion rule applied when text is typed adjacent to the mark.
    pub expand: Expand,
}

/// Serializable description of a block type's content and editing role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockManifest {
    /// Block type name.
    pub name: String,
    /// Whether the block carries inline text.
    pub content: Content,
    /// High-level editing behavior for the block.
    pub role: Role,
}

/// Compact description of a peer's document schema exchanged after a
/// capability-negotiated WebSocket upgrade.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaManifest {
    /// Sync protocol version spoken by the peer.
    pub protocol_version: u16,
    /// Marks known to the peer and their expansion rules.
    pub marks: Vec<MarkManifest>,
    /// Block types known to the peer.
    pub blocks: Vec<BlockManifest>,
    /// Inline atom type names known to the peer.
    pub inlines: Vec<String>,
}

/// Elements present in a peer's [`SchemaManifest`] that are missing from a local schema.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SchemaDiff {
    /// Unknown mark names.
    pub unknown_marks: Vec<String>,
    /// Unknown block type names.
    pub unknown_blocks: Vec<String>,
    /// Unknown inline atom names.
    pub unknown_inlines: Vec<String>,
}

impl SchemaDiff {
    /// Returns `true` when the peer's manifest introduces no unknown elements.
    pub fn is_empty(&self) -> bool {
        self.unknown_marks.is_empty()
            && self.unknown_blocks.is_empty()
            && self.unknown_inlines.is_empty()
    }
}

impl SchemaManifest {
    /// Builds a deterministic manifest for `schema` using [`SYNC_PROTOCOL_VERSION`].
    pub fn from_schema(schema: &Schema) -> Self {
        let mut marks: Vec<_> = schema
            .mark_specs()
            .map(|spec| MarkManifest {
                name: spec.name().to_owned(),
                expand: spec.expand(),
            })
            .collect();
        marks.sort_by(|a, b| a.name.cmp(&b.name));

        let mut blocks: Vec<_> = schema
            .block_specs()
            .map(|spec| BlockManifest {
                name: spec.name().to_owned(),
                content: spec.content(),
                role: spec.role(),
            })
            .collect();
        blocks.sort_by(|a, b| a.name.cmp(&b.name));

        let mut inlines: Vec<_> = schema
            .inline_specs()
            .map(|spec| spec.name().to_owned())
            .collect();
        inlines.sort();

        Self {
            protocol_version: SYNC_PROTOCOL_VERSION,
            marks,
            blocks,
            inlines,
        }
    }

    /// Computes which marks, blocks, and inline atoms in `self` are absent from `local`.
    pub fn diff_against(&self, local: &Schema) -> SchemaDiff {
        let mut unknown_marks: Vec<_> = self
            .marks
            .iter()
            .filter(|m| local.mark_spec(&m.name).is_none())
            .map(|m| m.name.clone())
            .collect();
        unknown_marks.sort();
        unknown_marks.dedup();

        let mut unknown_blocks: Vec<_> = self
            .blocks
            .iter()
            .filter(|b| local.block_spec(&b.name).is_none())
            .map(|b| b.name.clone())
            .collect();
        unknown_blocks.sort();
        unknown_blocks.dedup();

        let mut unknown_inlines: Vec<_> = self
            .inlines
            .iter()
            .filter(|name| local.inline_spec(name).is_none())
            .cloned()
            .collect();
        unknown_inlines.sort();
        unknown_inlines.dedup();

        SchemaDiff {
            unknown_marks,
            unknown_blocks,
            unknown_inlines,
        }
    }

    /// Encodes the manifest payload bytes (without [`SYNC_MANIFEST_TAG`]).
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        out.extend(self.protocol_version.to_le_bytes());
        put_count(&mut out, self.marks.len())?;
        for mark in &self.marks {
            put_name(&mut out, &mark.name)?;
            out.push(encode_expand(mark.expand));
        }
        put_count(&mut out, self.blocks.len())?;
        for block in &self.blocks {
            put_name(&mut out, &block.name)?;
            out.push(encode_content(block.content));
            out.push(encode_role(block.role));
        }
        put_count(&mut out, self.inlines.len())?;
        for inline in &self.inlines {
            put_name(&mut out, inline)?;
        }
        if out.len() > MAX_MANIFEST_BYTES {
            return Err(invalid("schema manifest exceeds maximum size"));
        }
        Ok(out)
    }

    /// Decodes a manifest payload produced by [`Self::encode`].
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(invalid("schema manifest exceeds maximum size"));
        }
        let mut r = Reader(bytes);
        let protocol_version = r.u16()?;

        let mark_count = r.count()?;
        let mut marks = Vec::with_capacity(mark_count);
        for _ in 0..mark_count {
            let name = r.name()?;
            let expand = decode_expand(r.u8()?)?;
            marks.push(MarkManifest { name, expand });
        }

        let block_count = r.count()?;
        let mut blocks = Vec::with_capacity(block_count);
        for _ in 0..block_count {
            let name = r.name()?;
            let content = decode_content(r.u8()?)?;
            let role = decode_role(r.u8()?)?;
            blocks.push(BlockManifest {
                name,
                content,
                role,
            });
        }

        let inline_count = r.count()?;
        let mut inlines = Vec::with_capacity(inline_count);
        for _ in 0..inline_count {
            inlines.push(r.name()?);
        }

        if !r.0.is_empty() {
            return Err(invalid("trailing bytes in schema manifest"));
        }

        Ok(Self {
            protocol_version,
            marks,
            blocks,
            inlines,
        })
    }

    /// Encodes the manifest as a WebSocket binary frame prefixed with [`SYNC_MANIFEST_TAG`].
    pub fn encode_frame(&self) -> Result<Vec<u8>> {
        let payload = self.encode()?;
        let mut frame = Vec::with_capacity(payload.len() + 1);
        frame.push(SYNC_MANIFEST_TAG);
        frame.extend(payload);
        Ok(frame)
    }

    /// Decodes a WebSocket binary frame if it starts with [`SYNC_MANIFEST_TAG`].
    ///
    /// Returns `Ok(None)` for frames belonging to other message tags.
    pub fn decode_frame(bytes: &[u8]) -> Result<Option<Self>> {
        match bytes.split_first() {
            Some((&SYNC_MANIFEST_TAG, payload)) => Self::decode(payload).map(Some),
            _ => Ok(None),
        }
    }

    /// Merges marks, blocks, and inline atom names from `other` into `self`
    /// without overriding earlier entries.
    ///
    /// Returns `true` if any new entry was added.
    pub fn merge(&mut self, other: &SchemaManifest) -> bool {
        let mut changed = self.merge_marks(other) > 0;

        let mut seen_blocks: HashSet<String> = self.blocks.iter().map(|b| b.name.clone()).collect();
        let mut blocks_changed = false;
        for block in &other.blocks {
            if seen_blocks.insert(block.name.clone()) {
                self.blocks.push(block.clone());
                blocks_changed = true;
            }
        }
        if blocks_changed {
            self.blocks.sort_by(|a, b| a.name.cmp(&b.name));
            changed = true;
        }

        let mut seen_inlines: HashSet<String> = self.inlines.iter().cloned().collect();
        let prev_inlines = self.inlines.len();
        for inline in &other.inlines {
            if seen_inlines.insert(inline.clone()) {
                self.inlines.push(inline.clone());
            }
        }
        if self.inlines.len() > prev_inlines {
            self.inlines.sort();
            changed = true;
        }
        changed
    }

    /// Merges multiple manifests' mark expansion rules without dropping earlier entries.
    pub fn merge_marks(&mut self, other: &SchemaManifest) -> usize {
        let mut seen: HashSet<String> = self.marks.iter().map(|m| m.name.clone()).collect();
        let mut added = 0;
        for mark in &other.marks {
            if seen.insert(mark.name.clone()) {
                self.marks.push(mark.clone());
                added += 1;
            }
        }
        if added > 0 {
            self.marks.sort_by(|a, b| a.name.cmp(&b.name));
        }
        added
    }
}

/// Checks whether a comma-separated capability header value contains `cap`.
pub fn header_has_capability(header_value: &str, cap: &str) -> bool {
    header_value
        .split(',')
        .any(|token| token.trim().eq_ignore_ascii_case(cap))
}

impl Document {
    /// Returns the manifest describing this document's local schema.
    pub fn schema_manifest(&self) -> SchemaManifest {
        SchemaManifest::from_schema(self.schema())
    }

    /// Compares a peer's manifest against this document's local schema.
    pub fn schema_diff(&self, manifest: &SchemaManifest) -> SchemaDiff {
        manifest.diff_against(self.schema())
    }

    /// Registers expansion rules for foreign marks announced in `manifest`
    /// without overriding any mark defined in the local schema.
    ///
    /// Returns the number of foreign marks newly learned or updated.
    pub fn merge_foreign_marks(&mut self, manifest: &SchemaManifest) -> usize {
        let mut changed = 0;
        for mark in &manifest.marks {
            if self.schema().mark_spec(&mark.name).is_some() {
                continue;
            }
            if self.foreign_marks.insert(mark.name.clone(), mark.expand) != Some(mark.expand) {
                changed += 1;
            }
        }
        if changed > 0 {
            let config = combined_style_config(self.schema(), &self.foreign_marks);
            self.doc.config_text_style(config);
        }
        changed
    }

    /// Mirrors `foreign` mark expansion rules onto a forked draft document.
    pub(crate) fn sync_foreign_marks(&mut self, foreign: &HashMap<String, Expand>) {
        if self.foreign_marks == *foreign {
            return;
        }
        self.foreign_marks = foreign.clone();
        let config = combined_style_config(self.schema(), &self.foreign_marks);
        self.doc.config_text_style(config);
    }
}

fn combined_style_config(schema: &Schema, foreign: &HashMap<String, Expand>) -> StyleConfigMap {
    let mut config = schema.style_config();
    for (name, expand) in foreign {
        if schema.mark_spec(name).is_some() {
            continue;
        }
        let expand = match expand {
            Expand::Before => ExpandType::Before,
            Expand::After => ExpandType::After,
            Expand::Both => ExpandType::Both,
            Expand::None => ExpandType::None,
        };
        config.insert(name.as_str().into(), StyleConfig { expand });
    }
    config
}

fn invalid(msg: &'static str) -> Error {
    Error::InvalidUpdate(msg.into())
}

fn put_count(out: &mut Vec<u8>, count: usize) -> Result<()> {
    if count > MAX_ENTRIES {
        return Err(invalid("schema manifest has too many entries"));
    }
    let val = u16::try_from(count).map_err(|_| invalid("schema manifest has too many entries"))?;
    out.extend(val.to_le_bytes());
    Ok(())
}

fn put_name(out: &mut Vec<u8>, name: &str) -> Result<()> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_NAME_BYTES {
        return Err(invalid("invalid identifier length in schema manifest"));
    }
    let len = u16::try_from(bytes.len())
        .map_err(|_| invalid("identifier too long in schema manifest"))?;
    out.extend(len.to_le_bytes());
    out.extend(bytes);
    Ok(())
}

fn encode_expand(expand: Expand) -> u8 {
    match expand {
        Expand::Before => 0,
        Expand::After => 1,
        Expand::Both => 2,
        Expand::None => 3,
    }
}

fn decode_expand(byte: u8) -> Result<Expand> {
    match byte {
        0 => Ok(Expand::Before),
        1 => Ok(Expand::After),
        2 => Ok(Expand::Both),
        3 => Ok(Expand::None),
        _ => Err(invalid("unknown expand rule in schema manifest")),
    }
}

fn encode_content(content: Content) -> u8 {
    match content {
        Content::Inline => 0,
        Content::None => 1,
    }
}

fn decode_content(byte: u8) -> Result<Content> {
    match byte {
        0 => Ok(Content::Inline),
        1 => Ok(Content::None),
        _ => Err(invalid("unknown block content in schema manifest")),
    }
}

fn encode_role(role: Role) -> u8 {
    match role {
        Role::Text => 0,
        Role::ListItem => 1,
        Role::Toggle => 2,
        Role::Wrapper => 3,
        Role::Code => 4,
    }
}

fn decode_role(byte: u8) -> Result<Role> {
    match byte {
        0 => Ok(Role::Text),
        1 => Ok(Role::ListItem),
        2 => Ok(Role::Toggle),
        3 => Ok(Role::Wrapper),
        4 => Ok(Role::Code),
        _ => Err(invalid("unknown block role in schema manifest")),
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn u8(&mut self) -> Result<u8> {
        let (&byte, rest) = self
            .0
            .split_first()
            .ok_or_else(|| invalid("truncated schema manifest"))?;
        self.0 = rest;
        Ok(byte)
    }

    fn u16(&mut self) -> Result<u16> {
        let (chunk, rest) = self
            .0
            .split_first_chunk::<2>()
            .ok_or_else(|| invalid("truncated schema manifest"))?;
        self.0 = rest;
        Ok(u16::from_le_bytes(*chunk))
    }

    fn count(&mut self) -> Result<usize> {
        let count = usize::from(self.u16()?);
        if count > MAX_ENTRIES {
            return Err(invalid("schema manifest has too many entries"));
        }
        Ok(count)
    }

    fn name(&mut self) -> Result<String> {
        let len = usize::from(self.u16()?);
        if len == 0 || len > MAX_NAME_BYTES {
            return Err(invalid("invalid identifier length in schema manifest"));
        }
        let (chunk, rest) = self
            .0
            .split_at_checked(len)
            .ok_or_else(|| invalid("truncated schema manifest"))?;
        self.0 = rest;
        std::str::from_utf8(chunk)
            .map(str::to_owned)
            .map_err(|_| invalid("invalid utf-8 in schema manifest"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Atom, BlockSpec, Editor, InlineSpec, MarkSpec, Pos, Selection, blocks, p};

    #[test]
    fn round_trip_manifest_frame() {
        let plain: fn(&Atom) -> String = |_| String::new();
        let schema = Schema::builtin()
            .block(BlockSpec::new("diagram", Content::Inline).with_role(Role::Code))
            .mark(MarkSpec::new("highlight", Expand::Both).with_value())
            .inline(InlineSpec::new("page_link", plain));
        let manifest = SchemaManifest::from_schema(&schema);
        let frame = manifest.encode_frame().unwrap();
        assert_eq!(frame[0], SYNC_MANIFEST_TAG);
        let decoded = SchemaManifest::decode_frame(&frame).unwrap().unwrap();
        assert_eq!(decoded, manifest);
        assert!(SchemaManifest::decode_frame(&[0, 1, 2]).unwrap().is_none());
    }

    #[test]
    fn rejects_invalid_and_trailing_bytes() {
        let manifest = SchemaManifest::from_schema(&Schema::builtin());
        let mut bytes = manifest.encode().unwrap();
        bytes.push(0);
        assert!(SchemaManifest::decode(&bytes).is_err());
        assert!(SchemaManifest::decode(&[]).is_err());
        assert!(SchemaManifest::decode(&vec![0; MAX_MANIFEST_BYTES + 1]).is_err());
    }

    #[test]
    fn merge_foreign_marks_updates_expand_without_overriding_local() {
        let (mut doc, _) = crate::test_support::build(blocks![p!["ab"]]);
        let block = doc.blocks()[0];
        let peer_schema = Schema::builtin()
            .mark(MarkSpec::new("highlight", Expand::After).with_value())
            .mark(MarkSpec::new("bold", Expand::None))
            .block(BlockSpec::new("diagram", Content::Inline).with_role(Role::Code));
        let peer_manifest = SchemaManifest::from_schema(&peer_schema);

        let diff = doc.schema_diff(&peer_manifest);
        assert_eq!(diff.unknown_marks, ["highlight"]);
        assert_eq!(diff.unknown_blocks, ["diagram"]);

        // First mark the text with a foreign mark through raw Loro before learning its expand rule.
        doc.raw_text(block)
            .unwrap()
            .mark(0..2, "highlight", "yellow")
            .unwrap();
        doc.commit();

        assert_eq!(doc.merge_foreign_marks(&peer_manifest), 1);
        // Re-merging the same manifest is a no-op.
        assert_eq!(doc.merge_foreign_marks(&peer_manifest), 0);
        // Local mark `bold` keeps its local Expand::After rule.
        assert_eq!(
            doc.schema().mark_spec("bold").unwrap().expand(),
            Expand::After
        );

        let mut editor = Editor::new(doc);
        editor
            .set_selection(Some(Selection::caret(Pos::new(block, 2))))
            .unwrap();
        editor.insert_text("c").unwrap();
        let spans = editor.document().spans(block).unwrap();
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].text, "abc");
        assert_eq!(spans[0].marks.get("highlight"), Some(&"yellow".into()));
    }

    #[test]
    fn capability_header_matching() {
        assert!(header_has_capability(
            "schema-manifest",
            SYNC_CAP_SCHEMA_MANIFEST
        ));
        assert!(header_has_capability(
            "foo, Schema-Manifest , bar",
            SYNC_CAP_SCHEMA_MANIFEST
        ));
        assert!(!header_has_capability("foo, bar", SYNC_CAP_SCHEMA_MANIFEST));
    }
}
