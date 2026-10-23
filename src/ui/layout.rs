//! 界面共用的排版常量与纯逻辑 (折行表、自动滚动、超量滚动行数)。

/// 练习正文与录入区共用的行高倍数，两块看起来才是同一种纸。
pub const ARTICLE_LINE_HEIGHT: f32 = 1.95;

/// 文章区的内边距。
pub const ARTICLE_PAD_X: f32 = 20.0;
pub const ARTICLE_PAD_Y: f32 = 16.0;

/// 录入输入框 (code editor) 自带的内边距：左 12、右 10、上下 8。
///
/// 左缘实测是 10px 内容内边距再加输入框自身 2px 留白：按 6 补外层会整体右移 6px，
/// 与文章区的第一列字对不上。
pub const CAPTURE_BUILTIN_PAD_LEFT: f32 = 12.0;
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
/// 打字页左 / 右信息栏宽度：两边同宽，正文两侧的留白才对称。
pub const LEFT_PANEL_WIDTH: f32 = 262.0;
pub const RIGHT_PANEL_WIDTH: f32 = 262.0;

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

/// DataTable 的 Medium 行高 (表头也是这个高度)。
pub const TABLE_ROW_HEIGHT: f32 = 32.;
/// 表格上下边框各 1px。
const TABLE_BORDER_HEIGHT: f32 = 2.;

/// 按行数算表格高度，不设上限：表头 + 行数 × 行高 + 上下边框。
pub fn content_table_height(rows: usize) -> f32 {
    TABLE_ROW_HEIGHT * (rows + 1) as f32 + TABLE_BORDER_HEIGHT
}

/// 按行数算表格高度：空表留 `empty_rows` 行，有数据时贴着内容、最多 `max_height`。
///
/// 空表留几行由调用方定：要用空状态图标就留两行，只要一个紧凑的空框就留一行。
/// 有数据时不能再多留空白：开启斑马纹的 DataTable 会用假行填满剩余高度，
/// 每条假行都画一条下边框，最后一条与外框贴在一起，表格底边就多出一条内部横线。
/// 因此有数据时一律按内容定高，让剩余高度为 0 (行数超过上限时留给内部滚动)。
pub fn table_height(rows: usize, empty_rows: usize, max_height: f32) -> f32 {
    let rows = if rows == 0 { empty_rows } else { rows };
    content_table_height(rows).min(max_height)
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
    fn table_height_follows_row_count_with_empty_and_max() {
        assert!(
            (table_height(0, 1, 320.) - 66.0).abs() < 0.01,
            "紧凑空表只留一行"
        );
        assert!(
            (table_height(0, 2, 320.) - 98.0).abs() < 0.01,
            "要放空状态图标就留两行"
        );
        assert!(
            (table_height(1, 2, 320.) - 66.0).abs() < 0.01,
            "有数据时不套用空表行数，一行就贴着一行"
        );
        assert!((table_height(2, 2, 320.) - 98.0).abs() < 0.01);
        assert!((table_height(5, 2, 320.) - (32.0 * 6.0 + 2.0)).abs() < 0.01);
        assert!(
            (table_height(50, 2, 320.) - 320.0).abs() < 0.01,
            "超过上限就内部滚动"
        );
    }

    /// 有数据的表格不能多留空白：剩余高度会被斑马纹假行填满，最后一条假行的
    /// 下边框贴着外框，底边就会多出一条内部横线。
    #[test]
    fn table_height_leaves_no_room_for_filler_rows() {
        for empty_rows in [1, 2] {
            for rows in 1..=40 {
                for max_height in [66.0, 98.0, 300.0, 320.0] {
                    let height = table_height(rows, empty_rows, max_height);
                    let body = height - TABLE_BORDER_HEIGHT - TABLE_ROW_HEIGHT;
                    let content = TABLE_ROW_HEIGHT * rows as f32;
                    assert!(
                        body <= content + 0.01,
                        "rows={rows} empty={empty_rows} max={max_height} 留出了 {:0.1}px 假行空间",
                        body - content
                    );
                }
            }
        }
    }

    #[test]
    fn row_of_byte_uses_wrap_boundaries() {
        assert_eq!(visual_row_of_byte(&[0, 10, 20], 0), 1);
        assert_eq!(visual_row_of_byte(&[0, 10, 20], 9), 1);
        assert_eq!(visual_row_of_byte(&[0, 10, 20], 10), 2);
    }
}
