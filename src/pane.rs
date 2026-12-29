//! How the fixed top of the edit panel gives way in a short window, so the sliders and Export
//! stay in reach: the vectorscope folds first, then View; in a very short window both are at
//! the end of the scrolling part, the lines about the photo go and the histogram is lower.
//! What doesn't fit even then scrolls.

/// How far the top has given way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fold {
    /// As the user left the sections.
    Nothing,
    Vectorscope,
    /// The vectorscope and View.
    View,
    /// Both are in the scrolling part.
    Moved,
}

/// Heights in points, as pane_top and ui::section draw them.
const FOOTER: f32 = 56.0;
const HEAD: f32 = 105.0;
const INFO: f32 = 37.0;
const CLOSED: f32 = 33.0;
const VIEW: f32 = 70.0;
const VECTORSCOPE: f32 = 160.0;
/// An open histogram without its picture.
const HISTOGRAM_FRAME: f32 = 44.0;
const HISTOGRAM: f32 = 88.0;
const HISTOGRAM_LEAST: f32 = 44.0;
/// The margins above and below the top's contents.
pub const EDGES: f32 = 17.0;
/// Height wanted for the scrolling part before something folds, and the least it ever gets.
const ROOM: f32 = 150.0;
const ROOM_LEAST: f32 = 90.0;

pub struct Pane {
    pub fold: Fold,
    /// View and the vectorscope opened by hand while folded.
    pub opened: [bool; 2],
    /// Height of the histogram's picture.
    pub histogram: f32,
    /// Height the top took when last drawn, all of it.
    pub top: f32,
}

impl Default for Pane {
    fn default() -> Self {
        Self { fold: Fold::Nothing, opened: [false; 2], histogram: HISTOGRAM, top: 0.0 }
    }
}

impl Pane {
    /// Decide for a panel `height` high, with the sections the user has open. Returns the most
    /// the top may take.
    pub fn settle(&mut self, height: f32, view: bool, histogram: bool, vectorscope: bool) -> f32 {
        let free = height - FOOTER - EDGES - HEAD - if histogram { HISTOGRAM_FRAME + HISTOGRAM } else { CLOSED };
        let view = if view { VIEW } else { CLOSED };
        self.fold = if free - view - if vectorscope { VECTORSCOPE } else { CLOSED } >= ROOM {
            Fold::Nothing
        } else if free - view - CLOSED >= ROOM {
            Fold::Vectorscope
        } else if free - 2.0 * CLOSED >= ROOM {
            Fold::View
        } else {
            Fold::Moved
        };
        self.histogram = if self.fold == Fold::Moved { (HISTOGRAM + free + INFO - ROOM).clamp(HISTOGRAM_LEAST, HISTOGRAM) } else { HISTOGRAM };
        // A section opened by hand counts only while it is folded.
        self.opened[0] &= self.fold == Fold::View;
        self.opened[1] &= matches!(self.fold, Fold::Vectorscope | Fold::View);
        (height - FOOTER - ROOM_LEAST).max(HISTOGRAM_LEAST)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_gives_way_in_order_and_leaves_room() {
        let mut pane = Pane::default();
        let mut last = Fold::Moved;
        for height in 300..1200 {
            let height = height as f32;
            let most = pane.settle(height, true, true, true);
            assert!(pane.fold <= last, "a higher window never folds more");
            last = pane.fold;
            assert!(height - FOOTER - most >= ROOM_LEAST);
        }
        assert_eq!(last, Fold::Nothing);
        for (height, fold) in [(720.0, Fold::Nothing), (600.0, Fold::Vectorscope), (540.0, Fold::View), (320.0, Fold::Moved)] {
            pane.settle(height, true, true, true);
            assert_eq!(pane.fold, fold, "{height}");
        }
        assert_eq!(pane.histogram, HISTOGRAM_LEAST);
        // Closed sections need no folding, and what was opened by hand is forgotten once there is room.
        pane.settle(600.0, true, true, false);
        assert_eq!(pane.fold, Fold::Nothing);
        pane.opened = [true; 2];
        pane.settle(600.0, true, true, true);
        assert_eq!(pane.opened, [false, true]);
        pane.settle(900.0, true, true, true);
        assert_eq!(pane.opened, [false; 2]);
    }
}
