//! 界面共用的排版常量与纯逻辑 (折行表、自动滚动、超量滚动行数)。

/// 练习正文与录入区共用的行高倍数，两块看起来才是同一种纸。
pub const ARTICLE_LINE_HEIGHT: f32 = 1.95;

/// 文章区的内边距。
pub const ARTICLE_PAD_X: f32 = 20.0;
pub const ARTICLE_PAD_Y: f32 = 16.0;

/// 录入输入框 (code editor) 自带的内边距：左 6、右 10、上下 8。
pub const CAPTURE_BUILTIN_PAD_LEFT: f32 = 6.0;
pub const CAPTURE_BUILTIN_PAD_RIGHT: f32 = 10.0;
pub const CAPTURE_BUILTIN_PAD_Y: f32 = 8.0;

/// 录入区外层只补的差额：文字与文章区落在同一个起点。
pub const CAPTURE_PAD_X: f32 = ARTICLE_PAD_X - CAPTURE_BUILTIN_PAD_LEFT;
pub const CAPTURE_PAD_Y: f32 = ARTICLE_PAD_Y - CAPTURE_BUILTIN_PAD_Y;
/// 多行录入框排版时在右边再砍掉的一条留白。
pub const CAPTURE_WRAP_MARGIN: f32 = 10.0;
/// 录入区外层的右边距。
pub const CAPTURE_PAD_RIGHT: f32 = ARTICLE_PAD_X - CAPTURE_BUILTIN_PAD_RIGHT - CAPTURE_WRAP_MARGIN;

/// 顶栏高度。
pub const TOP_BAR_HEIGHT: f32 = 48.0;
/// 状态栏高度。
pub const STATUS_BAR_HEIGHT: f32 = 26.0;
/// 打字页左 / 右信息栏宽度。
pub const LEFT_PANEL_WIDTH: f32 = 280.0;
pub const RIGHT_PANEL_WIDTH: f32 = 260.0;

/// 窗口窄到这个宽度以下时，打字页自动收起右栏。
pub const RIGHT_COLLAPSE_WIDTH: f32 = 900.0;
/// 打字页再窄到这个宽度以下时，左栏也自动收起。
pub const TYPING_LEFT_COLLAPSE_WIDTH: f32 = 760.0;
/// 文章页 / 设置页窄到这个宽度以下时，左侧导航自动收起。
pub const NAV_COLLAPSE_WIDTH: f32 = 900.0;
/// 文章区至少保留的高度：自定义录入区高度时按它算上限。
pub const ARTICLE_MIN_HEIGHT: f32 = 120.0;

/// 窄窗口下两栏是否该自动收起，返回 `(左栏, 右栏)`。
///
/// 打字页两栏都能收；文章页 / 设置页只有左侧导航，右栏本来就不可见。
pub fn auto_collapse(typing_page: bool, width: f32) -> (bool, bool) {
    if typing_page {
        (
            width < TYPING_LEFT_COLLAPSE_WIDTH,
            width < RIGHT_COLLAPSE_WIDTH,
        )
    } else {
        (width < NAV_COLLAPSE_WIDTH, false)
    }
}

/// 自动滚动的判定容差。
pub const FOLLOW_SCROLL_EPSILON: f32 = 0.5;

/// 目标字符落在段落里的第几个视觉行上。
pub fn visual_row_of_byte(row_starts: &[usize], byte: usize) -> usize {
    row_starts.partition_point(|&start| start <= byte)
}

/// 把文章视口的高度向下对齐到整行，返回 `(滚动区高度, 底部余量)`。
///
/// 视口高度不是行高的整数倍时，最下面那一行会被切成半行，看起来像渲染 bug。
/// 这里只保留顶部内边距，让视口底边正好落在某一行的底边：注意不能再加底部内边距，
/// 否则下一行的顶部会从那一段留白里露出来。余下的高度留成底部空白。
pub fn aligned_viewport_height(available: f32, line_h: f32, pad_y: f32) -> (f32, f32) {
    if available <= 0.0 || line_h <= 0.0 {
        return (available.max(0.0), 0.0);
    }
    let inner = available - pad_y;
    if inner < line_h {
        return (available, 0.0);
    }
    let rows = (inner / line_h).floor();
    let scroll = (rows * line_h + pad_y).min(available);
    (scroll, (available - scroll).max(0.0))
}

/// 一篇文章的折行结果。
#[derive(Default)]
pub struct RowTable {
    pub paragraphs: Vec<(usize, usize, Vec<usize>)>,
    pub line_height: f32,
}

impl RowTable {
    /// 两个字节偏移各落在第几个视觉行上。
    pub fn rows_of(&self, byte_first: usize, byte_last: usize) -> Option<(usize, usize)> {
        let mut rows_before = 0usize;
        let mut row_first = None;
        let mut row_last = None;
        for (line_start, len, row_starts) in &self.paragraphs {
            let inside = |byte: usize| byte >= *line_start && byte < line_start + len;
            if row_first.is_none() && inside(byte_first) {
                row_first =
                    Some(rows_before + visual_row_of_byte(row_starts, byte_first - line_start));
            }
            if row_last.is_none() && inside(byte_last) {
                row_last =
                    Some(rows_before + visual_row_of_byte(row_starts, byte_last - line_start));
                break;
            }
            rows_before += 1 + row_starts.len();
        }
        Some((row_first?, row_last?))
    }
}

/// 当前单元没有完整显示时，滚最小的一段让它完整显示；已经看得见就返回 `None`。
pub fn follow_scroll_offset(
    unit_top: f32,
    unit_bottom: f32,
    offset_y: f32,
    viewport_height: f32,
    max_scroll: f32,
) -> Option<f32> {
    let scroll = -offset_y;
    let wanted = if unit_bottom > scroll + viewport_height {
        unit_bottom - viewport_height
    } else if unit_top < scroll {
        unit_top
    } else {
        return None;
    };
    let wanted = wanted.clamp(0.0, max_scroll.max(0.0));
    if (wanted - scroll).abs() < FOLLOW_SCROLL_EPSILON {
        return None;
    }
    Some(-wanted)
}

/// 录入区超量滚动的行数：视口能放几行正文，就在内容后面补「行数 − 1」行空白。
pub fn capture_overscroll_rows(viewport_h: f32, line_h: f32) -> usize {
    if line_h <= 0.0 {
        return 0;
    }
    ((viewport_h / line_h) - 1.0).round().max(0.0) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_follows_the_unit_only_when_needed() {
        assert_eq!(follow_scroll_offset(10.0, 30.0, 0.0, 100.0, 500.0), None);
        assert_eq!(
            follow_scroll_offset(120.0, 140.0, 0.0, 100.0, 500.0),
            Some(-40.0)
        );
        // 单元在视口上方：把顶边贴到视口顶边。
        assert_eq!(
            follow_scroll_offset(10.0, 30.0, -100.0, 100.0, 500.0),
            Some(-10.0)
        );
    }

    #[test]
    fn overscroll_rows_leave_one_visible_line() {
        assert_eq!(capture_overscroll_rows(0.0, 20.0), 0);
        assert_eq!(capture_overscroll_rows(100.0, 20.0), 4);
    }

    /// 窄窗口自动收栏：600×400 下两栏都收，拉宽后逐档恢复。
    #[test]
    fn auto_collapse_follows_the_window_width() {
        assert_eq!(auto_collapse(true, 600.0), (true, true));
        assert_eq!(auto_collapse(true, 800.0), (false, true));
        assert_eq!(auto_collapse(true, 950.0), (false, false));
        // 文章页 / 设置页只有左侧导航。
        assert_eq!(auto_collapse(false, 600.0), (true, false));
        assert_eq!(auto_collapse(false, 800.0), (true, false));
        assert_eq!(auto_collapse(false, 950.0), (false, false));
    }

    #[test]
    fn article_viewport_aligns_to_whole_lines() {
        // 可用 300px、行高 27.3、顶部留白 16：10 行 = 273，视口 289，余 11 留给底部。
        let (scroll, filler) = aligned_viewport_height(300.0, 27.3, 16.0);
        let rows = (scroll - 16.0) / 27.3;
        assert!((rows - rows.floor()).abs() < 1e-4, "滚动区应是整行：{rows}");
        assert!((scroll + filler - 300.0).abs() < 1e-3);
        // 放不下一整行时按原高度走，不去掉内容。
        assert_eq!(aligned_viewport_height(40.0, 27.3, 16.0), (40.0, 0.0));
        assert_eq!(aligned_viewport_height(0.0, 27.3, 16.0), (0.0, 0.0));
    }

    #[test]
    fn row_of_byte_uses_wrap_boundaries() {
        assert_eq!(visual_row_of_byte(&[0, 10, 20], 0), 1);
        assert_eq!(visual_row_of_byte(&[0, 10, 20], 9), 1);
        assert_eq!(visual_row_of_byte(&[0, 10, 20], 10), 2);
    }
}
