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

/// 一篇文章的折行结果，按 `(text, font_size, wrap_width)` 缓存。
///
/// 自动滚动只要「某个字节落在第几行」，下划线模式还要「行内某个字节的 x」：
/// 两者都从这一份 shaping 结果算，不再每帧对全文重新排版。
#[derive(Default)]
pub struct RowTable {
    pub paragraphs: Vec<ParagraphRows>,
    pub line_height: f32,
}

/// 一段 (原文按换行切出来的一行) 的折行结果。
#[derive(Default)]
pub struct ParagraphRows {
    /// 段首在全文里的字节偏移。
    pub start: usize,
    /// 段落长度 (字节，不含换行)。
    pub len: usize,
    pub rows: Vec<RowMetrics>,
}

/// 一个视觉行：行内各字符的 x 偏移与内置下划线的 y。
#[derive(Default)]
pub struct RowMetrics {
    /// 行首 / 行尾在段落里的字节偏移。
    pub start: usize,
    pub end: usize,
    /// `(行内字节偏移, 相对行首的 x)`，按字节升序，与 `LineLayout::x_for_index` 同序。
    pub columns: Vec<(usize, f32)>,
    /// 行宽 (相对行首)。
    pub width: f32,
    /// 内置下划线的 y，相对行顶。
    pub underline_y: f32,
}

impl RowMetrics {
    /// 行内字节偏移 `at` 对应的 x：与 `LineLayout::x_for_index` 同一套语义 ——
    /// 取第一个 `index >= at` 的字形位置，越过行尾就是行宽。
    pub fn x_at(&self, at: usize) -> f32 {
        match self.columns.binary_search_by_key(&at, |(byte, _)| *byte) {
            Ok(index) => self.columns[index].1,
            Err(next) if next < self.columns.len() => self.columns[next].1,
            Err(_) => self.width,
        }
    }
}

impl RowTable {
    /// 两个字节偏移各落在第几个视觉行上。
    pub fn rows_of(&self, byte_first: usize, byte_last: usize) -> Option<(usize, usize)> {
        let mut rows_before = 0usize;
        let mut row_first = None;
        let mut row_last = None;
        for paragraph in &self.paragraphs {
            let inside =
                |byte: usize| byte >= paragraph.start && byte < paragraph.start + paragraph.len;
            // 行尾是开区间：字节正好等于某一行的 end 时已经落到下一行 (与
            // `visual_row_of_byte` 对着「换行边界起点」计数是同一个口径)。
            let row_at = |byte: usize| {
                paragraph
                    .rows
                    .partition_point(|row| row.end <= byte - paragraph.start)
            };
            if row_first.is_none() && inside(byte_first) {
                row_first = Some(rows_before + row_at(byte_first));
            }
            if row_last.is_none() && inside(byte_last) {
                row_last = Some(rows_before + row_at(byte_last));
                break;
            }
            rows_before += paragraph.rows.len();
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

    fn one_row(start: usize, end: usize) -> RowMetrics {
        RowMetrics {
            start,
            end,
            ..Default::default()
        }
    }

    #[test]
    fn row_of_byte_uses_wrap_boundaries() {
        let table = RowTable {
            paragraphs: vec![ParagraphRows {
                start: 0,
                len: 30,
                rows: vec![one_row(0, 10), one_row(10, 20), one_row(20, 30)],
            }],
            line_height: 20.0,
        };
        assert_eq!(table.rows_of(0, 9), Some((0, 0)));
        assert_eq!(table.rows_of(9, 10), Some((0, 1)));
        assert_eq!(table.rows_of(10, 19), Some((1, 1)));
        assert_eq!(table.rows_of(20, 29), Some((2, 2)));
    }

    /// 下划线的 x 查询与 `LineLayout::x_for_index` 同语义：取第一个
    /// `index >= at` 的字形位置，越过行尾给行宽。
    #[test]
    fn row_metrics_look_up_x_like_the_line_layout() {
        let row = RowMetrics {
            start: 0,
            end: 12,
            // 「甲」占 3 字节、宽 10；「乙」紧接着宽 10。
            columns: vec![(0, 0.0), (3, 10.0)],
            width: 20.0,
            underline_y: 5.0,
        };
        assert_eq!(row.x_at(0), 0.0);
        assert_eq!(row.x_at(1), 10.0, "没有字形的字节取下一个字形的位置");
        assert_eq!(row.x_at(3), 10.0);
        assert_eq!(row.x_at(12), 20.0, "越界取行宽");
    }
}
