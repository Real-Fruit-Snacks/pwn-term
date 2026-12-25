//! BSP split-pane tree and multi-tab layout solver.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn contains(&self, px: u32, py: u32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitDir {
    /// Side-by-side (vertical divider between left and right).
    Horizontal,
    /// Stacked (horizontal divider between top and bottom).
    Vertical,
}

#[derive(Debug, Clone)]
pub enum SplitNode {
    Leaf(u64),
    Split {
        dir: SplitDir,
        ratio: f32,
        first: Box<SplitNode>,
        second: Box<SplitNode>,
    },
}

impl SplitNode {
    pub fn contains(&self, pane_id: u64) -> bool {
        match self {
            Self::Leaf(id) => *id == pane_id,
            Self::Split { first, second, .. } => {
                first.contains(pane_id) || second.contains(pane_id)
            }
        }
    }

    pub fn pane_ids(&self, out: &mut Vec<u64>) {
        match self {
            Self::Leaf(id) => out.push(*id),
            Self::Split { first, second, .. } => {
                first.pane_ids(out);
                second.pane_ids(out);
            }
        }
    }

    pub fn pane_count(&self) -> usize {
        match self {
            Self::Leaf(_) => 1,
            Self::Split { first, second, .. } => first.pane_count() + second.pane_count(),
        }
    }

    /// Split `target_pane` into two panes along `dir`.
    pub fn split_pane(&mut self, target_pane: u64, dir: SplitDir, new_pane: u64) -> bool {
        match self {
            Self::Leaf(id) if *id == target_pane => {
                let old = *id;
                *self = Self::Split {
                    dir,
                    ratio: 0.5,
                    first: Box::new(Self::Leaf(old)),
                    second: Box::new(Self::Leaf(new_pane)),
                };
                true
            }
            Self::Leaf(_) => false,
            Self::Split { first, second, .. } => {
                first.split_pane(target_pane, dir, new_pane)
                    || second.split_pane(target_pane, dir, new_pane)
            }
        }
    }

    /// Remove `target_pane` from the tree; returns `None` if this node itself was the last pane.
    pub fn remove_pane(self, target_pane: u64) -> Option<Self> {
        match self {
            Self::Leaf(id) => {
                if id == target_pane {
                    None
                } else {
                    Some(Self::Leaf(id))
                }
            }
            Self::Split {
                dir,
                ratio,
                first,
                second,
            } => {
                let f = first.remove_pane(target_pane);
                let s = second.remove_pane(target_pane);
                match (f, s) {
                    (Some(a), Some(b)) => Some(Self::Split {
                        dir,
                        ratio,
                        first: Box::new(a),
                        second: Box::new(b),
                    }),
                    (Some(only), None) | (None, Some(only)) => Some(only),
                    (None, None) => None,
                }
            }
        }
    }

    /// Compute pixel rectangles for all leaf panes inside `bounds` (with `gap` px dividers).
    pub fn layout(&self, bounds: Rect, gap: u32, out: &mut Vec<(u64, Rect)>) {
        match self {
            Self::Leaf(id) => out.push((*id, bounds)),
            Self::Split {
                dir,
                ratio,
                first,
                second,
            } => match dir {
                SplitDir::Horizontal => {
                    let avail = bounds.w.saturating_sub(gap);
                    let w1 = ((avail as f32) * ratio.clamp(0.15, 0.85)) as u32;
                    let w2 = avail.saturating_sub(w1);
                    first.layout(
                        Rect {
                            x: bounds.x,
                            y: bounds.y,
                            w: w1.max(1),
                            h: bounds.h,
                        },
                        gap,
                        out,
                    );
                    second.layout(
                        Rect {
                            x: bounds.x + w1 + gap,
                            y: bounds.y,
                            w: w2.max(1),
                            h: bounds.h,
                        },
                        gap,
                        out,
                    );
                }
                SplitDir::Vertical => {
                    let avail = bounds.h.saturating_sub(gap);
                    let h1 = ((avail as f32) * ratio.clamp(0.15, 0.85)) as u32;
                    let h2 = avail.saturating_sub(h1);
                    first.layout(
                        Rect {
                            x: bounds.x,
                            y: bounds.y,
                            w: bounds.w,
                            h: h1.max(1),
                        },
                        gap,
                        out,
                    );
                    second.layout(
                        Rect {
                            x: bounds.x,
                            y: bounds.y + h1 + gap,
                            w: bounds.w,
                            h: h2.max(1),
                        },
                        gap,
                        out,
                    );
                }
            },
        }
    }

    /// Adjust the split ratio of the nearest ancestor split matching `dir` that owns `pane_id`.
    pub fn resize_pane(&mut self, pane_id: u64, dir: SplitDir, delta: f32) -> bool {
        match self {
            Self::Leaf(_) => false,
            Self::Split {
                dir: my_dir,
                ratio,
                first,
                second,
            } => {
                if first.resize_pane(pane_id, dir, delta) || second.resize_pane(pane_id, dir, delta)
                {
                    return true;
                }
                if *my_dir == dir && (first.contains(pane_id) || second.contains(pane_id)) {
                    *ratio = (*ratio + delta).clamp(0.15, 0.85);
                    return true;
                }
                false
            }
        }
    }
}

/// Find the geometrically closest neighbor pane in direction `(dx, dy)` (e.g. `(-1, 0)` for Left).
pub fn focus_neighbor(rects: &[(u64, Rect)], current: u64, dx: i32, dy: i32) -> Option<u64> {
    let cur = rects.iter().find(|(id, _)| *id == current)?.1;
    let cx = cur.x as f32 + cur.w as f32 * 0.5;
    let cy = cur.y as f32 + cur.h as f32 * 0.5;

    let mut best: Option<(f32, u64)> = None;
    for &(id, r) in rects {
        if id == current {
            continue;
        }
        let rx = r.x as f32 + r.w as f32 * 0.5;
        let ry = r.y as f32 + r.h as f32 * 0.5;
        let vx = rx - cx;
        let vy = ry - cy;
        let forward = vx * dx as f32 + vy * dy as f32;
        if forward <= 1.0 {
            continue;
        }
        let ortho = (vx * dy as f32 - vy * dx as f32).abs();
        let score = forward + ortho * 2.5;
        if best.is_none_or(|(b, _)| score < b) {
            best = Some((score, id));
        }
    }
    best.map(|(_, id)| id)
}

#[derive(Debug, Clone)]
pub struct Tab {
    pub id: u64,
    pub custom_title: Option<String>,
    pub root: SplitNode,
    pub focused: u64,
    pub zoomed: bool,
}

impl Tab {
    pub fn new(id: u64, initial_pane: u64) -> Self {
        Self {
            id,
            custom_title: None,
            root: SplitNode::Leaf(initial_pane),
            focused: initial_pane,
            zoomed: false,
        }
    }

    pub fn layout(&self, bounds: Rect, gap: u32) -> Vec<(u64, Rect)> {
        if self.zoomed {
            return vec![(self.focused, bounds)];
        }
        let mut rects = Vec::new();
        self.root.layout(bounds, gap, &mut rects);
        rects
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_layout_and_directional_focus() {
        let mut root = SplitNode::Leaf(1);
        assert!(root.split_pane(1, SplitDir::Horizontal, 2));
        assert!(root.split_pane(2, SplitDir::Vertical, 3));
        assert_eq!(root.pane_count(), 3);

        let mut rects = Vec::new();
        root.layout(
            Rect {
                x: 0,
                y: 0,
                w: 1001,
                h: 601,
            },
            1,
            &mut rects,
        );
        assert_eq!(rects.len(), 3);
        assert_eq!(focus_neighbor(&rects, 1, 1, 0), Some(2));
        assert_eq!(focus_neighbor(&rects, 2, 0, 1), Some(3));
        assert_eq!(focus_neighbor(&rects, 3, -1, 0), Some(1));

        let root = root.remove_pane(2).unwrap();
        assert_eq!(root.pane_count(), 2);
    }
}
