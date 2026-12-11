//! Parser for tmux window layout strings as reported by `%layout-change` and
//! `#{window_layout}`, e.g. `b25f,80x24,0,0{40x24,0,0,1,39x24,41,0,2}`.
//!
//! Grammar (after the 4-hex-digit checksum and a comma):
//! ```text
//! cell  := W 'x' H ',' X ',' Y ( ',' PANE | '{' cells '}' | '[' cells ']' )
//! cells := cell ( ',' cell )*
//! ```
//! `{…}` children are arranged left-to-right, `[…]` top-to-bottom.

use crate::ids::PaneId;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Split {
    /// Children side by side (`{…}`), separated by vertical borders.
    LeftRight,
    /// Children stacked (`[…]`), separated by horizontal borders.
    TopBottom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutNode {
    pub width: u16,
    pub height: u16,
    pub x: u16,
    pub y: u16,
    pub kind: NodeKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKind {
    Pane(PaneId),
    Split(Split, Vec<LayoutNode>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub checksum: u16,
    pub root: LayoutNode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutParseError {
    pub pos: usize,
    pub msg: &'static str,
}

impl fmt::Display for LayoutParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "layout parse error at {}: {}", self.pos, self.msg)
    }
}

impl std::error::Error for LayoutParseError {}

impl Layout {
    pub fn parse(s: &str) -> Result<Self, LayoutParseError> {
        let mut p = Parser { s: s.as_bytes(), pos: 0 };
        let checksum = p.hex4()?;
        p.expect(b',')?;
        let root = p.cell()?;
        if p.pos != p.s.len() {
            return Err(p.err("trailing characters"));
        }
        Ok(Layout { checksum, root })
    }

    /// All panes in layout order (left-to-right / top-to-bottom, depth first).
    pub fn panes(&self) -> Vec<(PaneId, &LayoutNode)> {
        let mut out = Vec::new();
        collect(&self.root, &mut out);
        out
    }
}

/// A draggable border between two neighbouring cells of a split.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divider {
    pub split: Split,
    /// Cell coordinate of the border line (x for `LeftRight`, y for `TopBottom`).
    pub pos: u16,
    /// Extent along the other axis (start cell and length).
    pub span_start: u16,
    pub span_len: u16,
    /// Origin (x or y) of the cell before the border; new size = new pos - origin.
    pub origin: u16,
    /// Allowed range for `pos` (each side keeps at least one cell).
    pub min: u16,
    pub max: u16,
    /// Pane to pass to `resize-pane -x/-y` so that exactly the cell before the border is resized.
    pub pane: PaneId,
}

impl Layout {
    pub fn dividers(&self) -> Vec<Divider> {
        let mut out = Vec::new();
        dividers(&self.root, &mut out);
        out
    }
}

fn dividers(n: &LayoutNode, out: &mut Vec<Divider>) {
    let NodeKind::Split(split, children) = &n.kind else { return };
    for pair in children.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let Some(pane) = representative(a, *split) else { continue };
        let d = match split {
            Split::LeftRight => Divider {
                split: *split,
                pos: a.x + a.width,
                span_start: n.y,
                span_len: n.height,
                origin: a.x,
                min: a.x + 1,
                max: (b.x + b.width).saturating_sub(2),
                pane,
            },
            Split::TopBottom => Divider {
                split: *split,
                pos: a.y + a.height,
                span_start: n.x,
                span_len: n.width,
                origin: a.y,
                min: a.y + 1,
                max: (b.y + b.height).saturating_sub(2),
                pane,
            },
        };
        out.push(d);
    }
    children.iter().for_each(|c| dividers(c, out));
}

/// A pane inside `n` whose nearest ancestor split of type `split` is `n`'s parent.
fn representative(n: &LayoutNode, split: Split) -> Option<PaneId> {
    match &n.kind {
        NodeKind::Pane(id) => Some(*id),
        NodeKind::Split(s, _) if *s == split => None,
        NodeKind::Split(_, children) => children.iter().find_map(|c| representative(c, split)),
    }
}

fn collect<'a>(n: &'a LayoutNode, out: &mut Vec<(PaneId, &'a LayoutNode)>) {
    match &n.kind {
        NodeKind::Pane(id) => out.push((*id, n)),
        NodeKind::Split(_, children) => children.iter().for_each(|c| collect(c, out)),
    }
}

/// tmux's layout checksum (see `layout_checksum` in tmux's layout-custom.c).
pub fn checksum(body: &str) -> u16 {
    let mut csum: u16 = 0;
    for b in body.bytes() {
        csum = (csum >> 1) | ((csum & 1) << 15);
        csum = csum.wrapping_add(b as u16);
    }
    csum
}

struct Parser<'a> {
    s: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn err(&self, msg: &'static str) -> LayoutParseError {
        LayoutParseError { pos: self.pos, msg }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.pos).copied()
    }

    fn expect(&mut self, c: u8) -> Result<(), LayoutParseError> {
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.err("unexpected character"))
        }
    }

    fn hex4(&mut self) -> Result<u16, LayoutParseError> {
        let end = self.pos + 4;
        let digits = self.s.get(self.pos..end).ok_or_else(|| self.err("short checksum"))?;
        let txt = std::str::from_utf8(digits).map_err(|_| self.err("bad checksum"))?;
        let v = u16::from_str_radix(txt, 16).map_err(|_| self.err("bad checksum"))?;
        self.pos = end;
        Ok(v)
    }

    fn num(&mut self) -> Result<u32, LayoutParseError> {
        let start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if start == self.pos {
            return Err(self.err("expected number"));
        }
        std::str::from_utf8(&self.s[start..self.pos])
            .unwrap()
            .parse()
            .map_err(|_| self.err("number overflow"))
    }

    fn small(&mut self) -> Result<u16, LayoutParseError> {
        let v = self.num()?;
        u16::try_from(v).map_err(|_| self.err("number overflow"))
    }

    fn cell(&mut self) -> Result<LayoutNode, LayoutParseError> {
        let width = self.small()?;
        self.expect(b'x')?;
        let height = self.small()?;
        self.expect(b',')?;
        let x = self.small()?;
        self.expect(b',')?;
        let y = self.small()?;
        let kind = match self.peek() {
            Some(b',') => {
                self.pos += 1;
                NodeKind::Pane(PaneId(self.num()?))
            }
            Some(open @ (b'{' | b'[')) => {
                self.pos += 1;
                let (split, close) = if open == b'{' {
                    (Split::LeftRight, b'}')
                } else {
                    (Split::TopBottom, b']')
                };
                let mut children = vec![self.cell()?];
                while self.peek() == Some(b',') {
                    self.pos += 1;
                    children.push(self.cell()?);
                }
                self.expect(close)?;
                NodeKind::Split(split, children)
            }
            _ => return Err(self.err("expected ',', '{' or '['")),
        };
        Ok(LayoutNode { width, height, x, y, kind })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_pane() {
        let l = Layout::parse("b25f,80x24,0,0,1").unwrap();
        assert_eq!(l.root.kind, NodeKind::Pane(PaneId(1)));
        assert_eq!((l.root.width, l.root.height), (80, 24));
    }

    #[test]
    fn nested() {
        let s = "6f9e,159x48,0,0{79x48,0,0,0,79x48,80,0[79x24,80,0,1,79x23,80,25,2]}";
        let l = Layout::parse(s).unwrap();
        let ids: Vec<_> = l.panes().iter().map(|(id, _)| id.0).collect();
        assert_eq!(ids, vec![0, 1, 2]);
        match &l.root.kind {
            NodeKind::Split(Split::LeftRight, c) => {
                assert_eq!(c.len(), 2);
                assert!(matches!(c[1].kind, NodeKind::Split(Split::TopBottom, _)));
                assert_eq!(c[1].x, 80);
            }
            k => panic!("unexpected {k:?}"),
        }
    }

    #[test]
    fn checksum_matches_tmux() {
        // Produced by tmux 3.2a: `tmux display -p '#{window_layout}'`
        assert_eq!(checksum("80x24,0,0,0"), 0xb25d);
        let nested = "80x24,0,0{40x24,0,0,0,39x24,41,0[39x12,41,0,1,39x11,41,13,2]}";
        assert_eq!(checksum(nested), 0xd67e);
        let l = Layout::parse(&format!("d67e,{nested}")).unwrap();
        assert_eq!(l.checksum, checksum(nested));
        assert_eq!(l.panes().len(), 3);
    }

    #[test]
    fn divider_geometry() {
        // 80x24: pane 0 | (pane 1 over pane 2)
        let l = Layout::parse("d67e,80x24,0,0{40x24,0,0,0,39x24,41,0[39x12,41,0,1,39x11,41,13,2]}").unwrap();
        let d = l.dividers();
        assert_eq!(d.len(), 2);
        assert_eq!(
            d[0],
            Divider { split: Split::LeftRight, pos: 40, span_start: 0, span_len: 24, origin: 0, min: 1, max: 78, pane: PaneId(0) }
        );
        assert_eq!(
            d[1],
            Divider { split: Split::TopBottom, pos: 12, span_start: 41, span_len: 39, origin: 0, min: 1, max: 22, pane: PaneId(1) }
        );
    }

    #[test]
    fn divider_skips_same_type_nesting() {
        // [ {0|1} over 2 ]: the left/right divider inside the top row targets pane 0;
        // the top/bottom divider targets a pane inside the top row (0, nearest TB ancestor is root).
        let l = Layout::parse("0000,80x24,0,0[80x12,0,0{40x12,0,0,0,39x12,41,0,1},80x11,0,13,2]").unwrap();
        let d = l.dividers();
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].split, d[0].pane, d[0].pos), (Split::TopBottom, PaneId(0), 12));
        assert_eq!((d[1].split, d[1].pane, d[1].pos), (Split::LeftRight, PaneId(0), 40));
    }

    #[test]
    fn errors() {
        assert!(Layout::parse("").is_err());
        assert!(Layout::parse("zzzz,80x24,0,0,1").is_err());
        assert!(Layout::parse("b25f,80x24,0,0{1x1,0,0,1").is_err());
        assert!(Layout::parse("b25f,80x24,0,0,1x").is_err());
    }
}
