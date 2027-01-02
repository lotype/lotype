//! The carets and selections (text, whole blocks, and table cells) of the
//! other peers, painted over the rows in each peer's color.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, Entity, Font, Hsla, IntoElement, Pixels, Point, ShapedLine, Subscription,
    Task, TextAlign, TextRun, Window, canvas, fill, point, prelude::*, px, rgb, size, white,
};
use lotype_ai::AiSession;
use lotype_core::{BlockId, Collaborator, PRESENCE_TIMEOUT, Presence, Selection, SyncMessage};

use super::EditorView;
use crate::text_el::Affinity;

/// A name tag shows this much of a name, which is the peer's to choose.
const NAME_CHARS: usize = 24;
const TAG_FONT_SIZE: Pixels = px(11.);
const TAG_HEIGHT: Pixels = px(16.);
const TAG_PAD_X: Pixels = px(3.);
const EDGE_WIDTH: Pixels = px(2.);
const TEXT_OPACITY: f32 = 0.25;
const AREA_OPACITY: f32 = 0.18;

/// Screen bounds recorded during prepaint for laid-out rows and table cells.
#[derive(Clone, Default)]
pub(super) struct Boxes(Rc<RefCell<HashMap<BlockId, Bounds<Pixels>>>>);

impl Boxes {
    pub(super) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    pub(super) fn get(&self, block: BlockId) -> Option<Bounds<Pixels>> {
        self.0.borrow().get(&block).copied()
    }

    pub(super) fn track(&self, block: BlockId) -> impl IntoElement {
        let map = Rc::clone(&self.0);
        canvas(
            move |bounds, _, _| {
                map.borrow_mut().insert(block, bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

/// Painted highlight regions for a collaborator's selection in the last frame.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone, PartialEq)]
pub struct PeerHighlight {
    /// Collaborator peer identifier.
    pub peer: u64,
    /// Sanitized label shown on the peer's name tag (up to 24 visible characters).
    pub label: String,
    /// Translucent selection fill rectangles (text runs, block rows, or table cells).
    pub fills: Vec<Bounds<Pixels>>,
    /// Solid accent rectangles (caret, 2px block left edges, or 2px cell-range frame).
    pub accents: Vec<Bounds<Pixels>>,
    /// Anchor rectangle from which the peer's name tag is positioned, if any.
    pub tag_anchor: Option<Bounds<Pixels>>,
    /// Computed top-left screen position of the peer's name tag within the
    /// visible scroll viewport, or `None` when the label is empty or the
    /// selection lies completely outside the visible viewport.
    pub tag_origin: Option<Point<Pixels>>,
}

/// Publishes one person's presence, including when their AI starts or stops editing.
pub(super) struct PresencePublisher {
    name: String,
    color: u32,
    send: Box<dyn Fn(SyncMessage)>,
    last: Vec<u8>,
    _watch: Subscription,
    _heartbeat: Task<()>,
}

enum PeerOverlayKind {
    Text {
        rects: Vec<Bounds<Pixels>>,
        caret: Option<Bounds<Pixels>>,
    },
    Blocks {
        rects: Vec<Bounds<Pixels>>,
        edges: Vec<Bounds<Pixels>>,
    },
    Cells {
        rects: Vec<Bounds<Pixels>>,
        frame: Vec<Bounds<Pixels>>,
        outline: Bounds<Pixels>,
    },
}

struct PeerOverlay {
    #[cfg(any(test, feature = "test-support"))]
    peer: u64,
    label: String,
    color: u32,
    kind: PeerOverlayKind,
}

impl EditorView {
    /// Where a laid-out block row or table cell sat on screen in the last frame.
    pub fn block_bounds(&self, block: BlockId) -> Option<Bounds<Pixels>> {
        self.boxes.get(block)
    }

    /// Draws the caret and the selected text, blocks, or table cells of each
    /// peer in `presence`, in the peer's color and under its name. The
    /// application keeps a clone, which it feeds what the peers send, and
    /// redraws the view with `cx.notify()` when it has, and when a peer it
    /// has not heard of for `PRESENCE_TIMEOUT` is to go.
    pub fn with_presence(mut self, presence: Presence) -> Self {
        self.presence = Some(presence);
        self
    }

    /// Replaces or clears the active peer [`Presence`] displayed by this view.
    pub fn set_presence(&mut self, presence: Option<Presence>, cx: &mut Context<Self>) {
        self.presence = presence;
        cx.notify();
    }

    /// Sends this editor's human and AI presence over the application's transport.
    ///
    /// Supply a callback that queues messages in order for one connection.
    /// This replaces manual presence publication for that connection. Use
    /// [`Self::with_presence`] separately to display messages received from peers.
    pub fn with_presence_publisher(
        mut self,
        name: impl Into<String>,
        color: u32,
        send: impl Fn(SyncMessage) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        self.set_presence_publisher(name, color, send, cx);
        self
    }

    /// Installs or replaces the presence publisher after the view has been created.
    pub fn set_presence_publisher(
        &mut self,
        name: impl Into<String>,
        color: u32,
        send: impl Fn(SyncMessage) + 'static,
        cx: &mut Context<Self>,
    ) {
        let watch = cx.observe_self(|view, _| view.publish_presence(false));
        let heartbeat = cx.spawn(async move |view, cx| {
            let mut refresh = false;
            loop {
                if view
                    .update(cx, |view, _| view.publish_presence(refresh))
                    .is_err()
                {
                    return;
                }
                cx.background_executor().timer(PRESENCE_TIMEOUT / 3).await;
                refresh = true;
            }
        });
        if self.presence_publisher.is_none() {
            cx.on_release(|view, _| {
                if let Some(publisher) = &view.presence_publisher {
                    (publisher.send)(SyncMessage::Presence(Presence::leave(
                        view.editor().document(),
                    )));
                }
            })
            .detach();
        }
        self.presence_publisher = Some(PresencePublisher {
            name: name.into(),
            color,
            send: Box::new(send),
            last: Vec::new(),
            _watch: watch,
            _heartbeat: heartbeat,
        });
    }

    /// Stops publishing presence and sends a leave packet for the active document.
    pub fn clear_presence_publisher(&mut self) {
        if let Some(publisher) = self.presence_publisher.take() {
            (publisher.send)(SyncMessage::Presence(Presence::leave(
                self.editor().document(),
            )));
        }
    }

    /// Queues the new state when it changes, or periodically to keep it alive.
    fn publish_presence(&mut self, refresh: bool) {
        let Some(publisher) = &self.presence_publisher else {
            return;
        };
        let editor = self.editor();
        let block = self.ai.session.as_ref().and_then(AiSession::active_anchor);
        let bytes = Presence::publish_with_ai(
            editor.document(),
            &publisher.name,
            publisher.color,
            editor.selection(),
            block,
        );
        if refresh || bytes != publisher.last {
            let publisher = self.presence_publisher.as_mut().expect("publisher is set");
            publisher.last = bytes.clone();
            (publisher.send)(SyncMessage::Presence(bytes));
        }
    }

    /// Returns the painted collaborator highlights for the active `Presence`
    /// state in the last frame, for tests verifying peer text, block, and cell
    /// selection rendering.
    #[cfg(any(test, feature = "test-support"))]
    pub fn peer_highlights(&self) -> Vec<PeerHighlight> {
        let peers = self
            .presence
            .as_ref()
            .map(|presence| presence.collaborators(self.editor.document()))
            .unwrap_or_default();
        let viewport = self.visible_viewport(None);
        self.collect_peer_overlays(&peers)
            .into_iter()
            .map(|overlay| {
                let tag_origin = (!overlay.label.is_empty())
                    .then(|| tag_origin(&overlay.kind, px(48.), viewport))
                    .flatten();
                let (fills, accents, tag_anchor) = match overlay.kind {
                    PeerOverlayKind::Text { rects, caret } => {
                        let accents = caret.into_iter().collect();
                        (rects, accents, caret)
                    }
                    PeerOverlayKind::Blocks { rects, edges } => {
                        let first = rects.first().copied();
                        (rects, edges, first)
                    }
                    PeerOverlayKind::Cells {
                        rects,
                        frame,
                        outline,
                    } => (rects, frame, Some(outline)),
                };
                PeerHighlight {
                    peer: overlay.peer,
                    label: overlay.label,
                    fills,
                    accents,
                    tag_anchor,
                    tag_origin,
                }
            })
            .collect()
    }

    fn collect_peer_overlays(&self, peers: &[Collaborator]) -> Vec<PeerOverlay> {
        // Text being composed is laid out in place of the document's, so
        // offsets into that block's text are not where they are drawn.
        let composing = self
            .composition
            .as_ref()
            .and(self.shown())
            .map(|shown| shown.block);

        peers
            .iter()
            .filter_map(|peer| {
                let selection = peer.selection.as_ref()?;
                let kind = match selection {
                    Selection::Text { anchor, head } => {
                        if [anchor.block, head.block]
                            .iter()
                            .any(|b| Some(*b) == composing)
                        {
                            return None;
                        }
                        let anchor = self.map_peer_pos(*anchor);
                        let head = self.map_peer_pos(*head);
                        let rects = self.rectangles_between(anchor, head);
                        // Not the side of a soft wrap the local caret is on.
                        let caret = self
                            .layouts
                            .get(&head.block)
                            .and_then(|l| l.caret(head.offset, Affinity::default()));
                        if rects.is_empty() && caret.is_none() {
                            return None;
                        }
                        PeerOverlayKind::Text { rects, caret }
                    }
                    Selection::Blocks(blocks) => {
                        let rects = self.peer_block_rects(blocks);
                        if rects.is_empty() {
                            return None;
                        }
                        let edges = rects
                            .iter()
                            .map(|rect| {
                                Bounds::new(
                                    rect.origin,
                                    size(EDGE_WIDTH.min(rect.size.width), rect.size.height),
                                )
                            })
                            .collect();
                        PeerOverlayKind::Blocks { rects, edges }
                    }
                    Selection::Cells { anchor, head } => {
                        let rects = self.peer_cell_rects(*anchor, *head);
                        let outline = union_bounds(&rects)?;
                        PeerOverlayKind::Cells {
                            rects,
                            frame: frame_edges(outline),
                            outline,
                        }
                    }
                    _ => return None,
                };
                Some(PeerOverlay {
                    #[cfg(any(test, feature = "test-support"))]
                    peer: peer.peer,
                    label: sanitize_name(&peer.name),
                    color: peer.color,
                    kind,
                })
            })
            .collect()
    }

    fn peer_block_rects(&self, blocks: &[BlockId]) -> Vec<Bounds<Pixels>> {
        if blocks.is_empty() {
            return Vec::new();
        }
        let chosen: HashSet<BlockId> = blocks.iter().copied().collect();
        let mut stack: Vec<Option<usize>> = Vec::new();
        let mut rects = Vec::new();
        for row in self.shape.rows().iter() {
            stack.truncate(row.depth);
            let inherited = stack.last().copied().flatten();
            let sel_depth = inherited.or_else(|| chosen.contains(&row.block).then_some(row.depth));
            stack.push(sel_depth);
            let Some(depth) = sel_depth else {
                continue;
            };
            let Some(bounds) = self.boxes.get(row.block) else {
                continue;
            };
            let left = (bounds.left() + px(super::canvas::indent_at(depth, self.spacing.indent)))
                .min(bounds.right());
            let width = (bounds.right() - left).max(Pixels::ZERO);
            rects.push(Bounds::new(
                point(left, bounds.top()),
                size(width, bounds.size.height),
            ));
        }
        rects
    }

    fn peer_cell_rects(&self, anchor: BlockId, head: BlockId) -> Vec<Bounds<Pixels>> {
        let Ok(cells) = self.editor.document().cells_between(anchor, head) else {
            return Vec::new();
        };
        cells
            .into_iter()
            .filter_map(|cell| self.boxes.get(cell))
            .collect()
    }

    /// The un-scrolled on-screen viewport clip rect of `#lotype-editor`.
    fn visible_viewport(&self, fallback: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
        let scroll = self.scroll.bounds();
        if scroll.size.width > Pixels::ZERO && scroll.size.height > Pixels::ZERO {
            scroll
        } else {
            fallback.unwrap_or_else(|| {
                Bounds::new(
                    point(Pixels::ZERO, Pixels::ZERO),
                    size(px(10_000.), px(10_000.)),
                )
            })
        }
    }
}

fn sanitize_name(name: &str) -> String {
    // A single line is shaped, so strip control characters and cap length.
    name.chars()
        .filter(|c| !c.is_control())
        .take(NAME_CHARS)
        .collect()
}

fn union_bounds(rects: &[Bounds<Pixels>]) -> Option<Bounds<Pixels>> {
    let first = *rects.first()?;
    let (mut left, mut top, mut right, mut bottom) =
        (first.left(), first.top(), first.right(), first.bottom());
    for rect in &rects[1..] {
        left = left.min(rect.left());
        top = top.min(rect.top());
        right = right.max(rect.right());
        bottom = bottom.max(rect.bottom());
    }
    Some(Bounds::new(
        point(left, top),
        size(
            (right - left).max(Pixels::ZERO),
            (bottom - top).max(Pixels::ZERO),
        ),
    ))
}

fn frame_edges(outline: Bounds<Pixels>) -> Vec<Bounds<Pixels>> {
    let (w, h) = (outline.size.width, outline.size.height);
    let top_h = EDGE_WIDTH.min(h);
    let bottom_h = EDGE_WIDTH.min((h - top_h).max(Pixels::ZERO));
    let mid_h = (h - top_h - bottom_h).max(Pixels::ZERO);
    let left_w = EDGE_WIDTH.min(w);
    let right_w = EDGE_WIDTH.min((w - left_w).max(Pixels::ZERO));

    let mut edges = Vec::with_capacity(4);
    if w > Pixels::ZERO && top_h > Pixels::ZERO {
        edges.push(Bounds::new(outline.origin, size(w, top_h)));
    }
    if w > Pixels::ZERO && bottom_h > Pixels::ZERO {
        edges.push(Bounds::new(
            point(outline.left(), outline.bottom() - bottom_h),
            size(w, bottom_h),
        ));
    }
    if left_w > Pixels::ZERO && mid_h > Pixels::ZERO {
        edges.push(Bounds::new(
            point(outline.left(), outline.top() + top_h),
            size(left_w, mid_h),
        ));
    }
    if right_w > Pixels::ZERO && mid_h > Pixels::ZERO {
        edges.push(Bounds::new(
            point(outline.right() - right_w, outline.top() + top_h),
            size(right_w, mid_h),
        ));
    }
    edges
}

fn shape_tag(label: &str, font: &Font, window: &Window) -> Option<(ShapedLine, Pixels)> {
    if label.is_empty() {
        return None;
    }
    let run = TextRun {
        len: label.len(),
        font: font.clone(),
        color: white(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line =
        window
            .text_system()
            .shape_line(label.to_owned().into(), TAG_FONT_SIZE, &[run], None);
    let width = line.width + TAG_PAD_X * 2.;
    Some((line, width))
}

fn paint_tag(
    line: &ShapedLine,
    tag_width: Pixels,
    origin: Point<Pixels>,
    color: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let tag = Bounds::new(origin, size(tag_width, TAG_HEIGHT));
    window.paint_quad(fill(tag, color));
    let text = origin + point(TAG_PAD_X, Pixels::ZERO);
    line.paint(text, TAG_HEIGHT, TextAlign::Left, None, window, cx)
        .ok();
}

fn intersects_vertical(bounds: Bounds<Pixels>, viewport: Bounds<Pixels>) -> bool {
    bounds.bottom() > viewport.top() && bounds.top() < viewport.bottom()
}

/// Computes the screen origin for a peer's name tag inside the un-scrolled
/// `viewport`, returning `None` when the selection is completely off-screen so
/// pre-rendered rows above or below the viewport never leak orphan badges.
fn tag_origin(
    kind: &PeerOverlayKind,
    tag_width: Pixels,
    viewport: Bounds<Pixels>,
) -> Option<Point<Pixels>> {
    match kind {
        PeerOverlayKind::Text { caret, .. } => {
            let caret = (*caret)?;
            if !intersects_vertical(caret, viewport) {
                return None;
            }
            let y = if caret.top() - TAG_HEIGHT >= viewport.top() {
                caret.top() - TAG_HEIGHT
            } else {
                caret.bottom()
            };
            Some(point(caret.left(), y))
        }
        PeerOverlayKind::Blocks { rects, .. } => {
            let idx = rects
                .iter()
                .position(|rect| intersects_vertical(*rect, viewport))?;
            let first = rects[idx];
            if first.top() - TAG_HEIGHT >= viewport.top() {
                return Some(point(first.left(), first.top() - TAG_HEIGHT));
            }
            let mut group_bottom = first.bottom();
            for next in &rects[idx + 1..] {
                if (next.top() - group_bottom).abs() <= px(1.) {
                    group_bottom = group_bottom.max(next.bottom());
                } else {
                    break;
                }
            }
            let max_y = (group_bottom - TAG_HEIGHT).max(first.top());
            let y = first.top().max(viewport.top()).min(max_y);
            let x = (first.right() - tag_width).max(first.left());
            Some(point(x, y))
        }
        PeerOverlayKind::Cells { outline, .. } => {
            if !intersects_vertical(*outline, viewport) {
                return None;
            }
            if outline.top() - TAG_HEIGHT >= viewport.top() {
                Some(point(outline.left(), outline.top() - TAG_HEIGHT))
            } else if outline.bottom() + TAG_HEIGHT <= viewport.bottom() {
                Some(point(outline.left(), outline.bottom()))
            } else {
                let max_y = (outline.bottom() - TAG_HEIGHT).max(outline.top());
                let y = outline.top().max(viewport.top()).min(max_y);
                let x = (outline.right() - tag_width).max(outline.left());
                Some(point(x, y))
            }
        }
    }
}

/// Paints the peers after the text, like the caret, and before the local caret.
pub(super) fn cursors(view: Entity<EditorView>, peers: Vec<Collaborator>) -> impl IntoElement {
    let paint = move |canvas_bounds: Bounds<Pixels>, _: (), window: &mut Window, cx: &mut App| {
        let (overlays, viewport) = {
            let editor = view.read(cx);
            (
                editor.collect_peer_overlays(&peers),
                editor.visible_viewport(Some(canvas_bounds)),
            )
        };
        if overlays.is_empty() {
            return;
        }
        let font = window.text_style().font();
        for overlay in overlays {
            let color = Hsla::from(rgb(overlay.color));
            let tag = shape_tag(&overlay.label, &font, window);
            let origin = tag
                .as_ref()
                .and_then(|(_, width)| tag_origin(&overlay.kind, *width, viewport));
            match overlay.kind {
                PeerOverlayKind::Text { rects, caret } => {
                    for bounds in rects {
                        window.paint_quad(fill(bounds, color.opacity(TEXT_OPACITY)));
                    }
                    if let Some(caret) = caret {
                        window.paint_quad(fill(caret, color));
                    }
                }
                PeerOverlayKind::Blocks { rects, edges } => {
                    for bounds in rects {
                        window.paint_quad(fill(bounds, color.opacity(AREA_OPACITY)));
                    }
                    for edge in edges {
                        window.paint_quad(fill(edge, color));
                    }
                }
                PeerOverlayKind::Cells { rects, frame, .. } => {
                    for bounds in rects {
                        window.paint_quad(fill(bounds, color.opacity(AREA_OPACITY)));
                    }
                    for edge in frame {
                        window.paint_quad(fill(edge, color));
                    }
                }
            }
            if let (Some((line, tag_width)), Some(origin)) = (tag, origin) {
                paint_tag(&line, tag_width, origin, color, window, cx);
            }
        }
    };
    canvas(|_, _, _| (), paint).absolute().size_full()
}
