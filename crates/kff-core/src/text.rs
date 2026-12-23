//! Streaming zero-allocation `.TXT` line wrapper and paginator for the C64 Launcher.
//!
//! Formats UTF-8/ASCII text streams into fixed `ROW_WIDTH`-column (38-char) C64 screen-code
//! pages (`TXT_PAGE_ROWS` = 18 rows per page):
//! - Handles `\n`, `\r\n` (including splits across 512-byte FAT sectors), and `\r` line endings
//! - Strips a leading UTF-8 BOM (`EF BB BF`) when present
//! - Expands `\t` to 4-column tab stops
//! - Lazy-wraps lines at `ROW_WIDTH` without inserting spurious blank lines before `\n`
//! - Stops streaming as soon as the target page is filled and `has_more` is known

use crate::petscii::ascii_to_screen_code;
use crate::protocol::{ROW_WIDTH, TXT_PAGE_ROWS};

const TAB_WIDTH: usize = 4;
const SPACE_SCR: u8 = 0x20;

/// Rendered page of C64 screen-code text rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextPage {
    pub rows: [[u8; ROW_WIDTH]; TXT_PAGE_ROWS],
    pub row_count: usize,
    pub has_more: bool,
}

impl TextPage {
    pub const fn empty() -> Self {
        Self {
            rows: [[SPACE_SCR; ROW_WIDTH]; TXT_PAGE_ROWS],
            row_count: 0,
            has_more: false,
        }
    }
}

/// Incremental text paginator fed sequentially by `FatVolume::stream_file`.
pub struct TextPager {
    skip_lines: usize,
    lines_seen: usize,
    page: TextPage,
    cur_line: [u8; ROW_WIDTH],
    col: usize,
    line_has_content: bool,
    prev_was_cr: bool,
    /// Leading UTF-8 BOM detector: 0 = start, 1 = saw 0xEF, 2 = saw 0xEF 0xBB, 3 = done.
    bom_state: u8,
}

impl TextPager {
    /// Creates a new paginator skipping `skip_lines` wrapped lines before capturing a page.
    pub const fn new(skip_lines: usize) -> Self {
        Self {
            skip_lines,
            lines_seen: 0,
            page: TextPage::empty(),
            cur_line: [SPACE_SCR; ROW_WIDTH],
            col: 0,
            line_has_content: false,
            prev_was_cr: false,
            bom_state: 0,
        }
    }

    /// Feeds the next chunk of raw file bytes.
    ///
    /// Returns `true` to continue streaming or `false` once the target page is complete and
    /// `has_more` has been confirmed (allowing the caller to stop reading SD sectors early).
    pub fn push_chunk(&mut self, chunk: &[u8]) -> bool {
        for &b in chunk {
            if !self.push_byte_with_bom(b) {
                return false;
            }
        }
        true
    }

    /// Flushes any remaining partial line at EOF and returns the completed [`TextPage`].
    pub fn finish(mut self) -> TextPage {
        if !self.page.has_more {
            match self.bom_state {
                1 => {
                    self.bom_state = 3;
                    let _ = self.process_byte(0xEF);
                }
                2 => {
                    self.bom_state = 3;
                    if self.process_byte(0xEF) {
                        let _ = self.process_byte(0xBB);
                    }
                }
                _ => {}
            }
            if !self.page.has_more && self.line_has_content {
                let _ = self.emit_line();
            }
        }
        self.page
    }

    fn push_byte_with_bom(&mut self, b: u8) -> bool {
        match self.bom_state {
            0 => {
                if b == 0xEF {
                    self.bom_state = 1;
                    return true;
                }
                self.bom_state = 3;
                self.process_byte(b)
            }
            1 => {
                if b == 0xBB {
                    self.bom_state = 2;
                    return true;
                }
                self.bom_state = 3;
                self.process_byte(0xEF) && self.process_byte(b)
            }
            2 => {
                self.bom_state = 3;
                if b == 0xBF {
                    return true;
                }
                self.process_byte(0xEF) && self.process_byte(0xBB) && self.process_byte(b)
            }
            _ => self.process_byte(b),
        }
    }

    fn process_byte(&mut self, b: u8) -> bool {
        if b == b'\n' {
            if self.prev_was_cr {
                self.prev_was_cr = false;
                return true;
            }
            return self.emit_line();
        }
        self.prev_was_cr = false;

        if b == b'\r' {
            self.prev_was_cr = true;
            return self.emit_line();
        }

        if b == b'\t' {
            if !self.prepare_for_char() {
                return false;
            }
            let spaces = TAB_WIDTH - (self.col % TAB_WIDTH);
            for _ in 0..spaces {
                if !self.put_screen_code(SPACE_SCR) {
                    return false;
                }
            }
            return true;
        }

        // Ignore non-printable ASCII control bytes (NUL, FF, SUB, etc.)
        if b < 0x20 || b == 0x7F {
            return true;
        }

        self.put_screen_code(ascii_to_screen_code(b))
    }

    #[inline]
    fn prepare_for_char(&mut self) -> bool {
        if self.page.row_count >= TXT_PAGE_ROWS {
            self.page.has_more = true;
            return false;
        }
        if self.col >= ROW_WIDTH && !self.emit_line() {
            return false;
        }
        if self.page.row_count >= TXT_PAGE_ROWS {
            self.page.has_more = true;
            return false;
        }
        true
    }

    fn put_screen_code(&mut self, sc: u8) -> bool {
        if !self.prepare_for_char() {
            return false;
        }
        self.cur_line[self.col] = sc;
        self.col += 1;
        self.line_has_content = true;
        true
    }

    fn emit_line(&mut self) -> bool {
        if self.lines_seen < self.skip_lines {
            self.lines_seen += 1;
        } else if self.page.row_count < TXT_PAGE_ROWS {
            self.page.rows[self.page.row_count] = self.cur_line;
            self.page.row_count += 1;
            self.lines_seen += 1;
        } else {
            self.page.has_more = true;
            return false;
        }
        self.cur_line = [SPACE_SCR; ROW_WIDTH];
        self.col = 0;
        self.line_has_content = false;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::String;
    use std::vec;
    use std::vec::Vec;

    fn row_to_ascii(row: &[u8; ROW_WIDTH]) -> String {
        let mut s = String::with_capacity(ROW_WIDTH);
        for &sc in row {
            let ch = match sc {
                1..=26 => (b'a' + (sc - 1)) as char,
                0x41..=0x5A => sc as char,
                0x20..=0x3F => sc as char,
                0x00 => '@',
                0x1B => '[',
                0x1D => ']',
                0x64 => '_',
                _ => '?',
            };
            s.push(ch);
        }
        s.trim_end().into()
    }

    fn render_page(input: &[u8], page_no: usize) -> (Vec<String>, bool) {
        let mut pager = TextPager::new(page_no * TXT_PAGE_ROWS);
        let _ = pager.push_chunk(input);
        let page = pager.finish();
        let lines = page.rows[..page.row_count]
            .iter()
            .map(row_to_ascii)
            .collect();
        (lines, page.has_more)
    }

    #[test]
    fn empty_file_produces_zero_rows() {
        let (lines, has_more) = render_page(b"", 0);
        assert!(lines.is_empty());
        assert!(!has_more);
    }

    #[test]
    fn handles_lf_crlf_cr_and_split_crlf_across_chunks() {
        let mut pager = TextPager::new(0);
        assert!(pager.push_chunk(b"Line 1\nLine 2\r"));
        assert!(pager.push_chunk(b"\nLine 3\rLine 4"));
        let page = pager.finish();
        assert_eq!(page.row_count, 4);
        assert!(!page.has_more);
        assert_eq!(row_to_ascii(&page.rows[0]), "Line 1");
        assert_eq!(row_to_ascii(&page.rows[1]), "Line 2");
        assert_eq!(row_to_ascii(&page.rows[2]), "Line 3");
        assert_eq!(row_to_ascii(&page.rows[3]), "Line 4");
    }

    #[test]
    fn wraps_exact_width_lines_without_spurious_blank_line() {
        let mut input = Vec::new();
        input.extend_from_slice(&[b'A'; ROW_WIDTH]);
        input.push(b'\n');
        input.extend_from_slice(b"Next");

        let (lines, has_more) = render_page(&input, 0);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].len(), ROW_WIDTH);
        assert_eq!(lines[1], "Next");
        assert!(!has_more);

        // 39 chars wraps onto 2 lines
        let long = [b'B'; ROW_WIDTH + 1];
        let (lines2, _) = render_page(&long, 0);
        assert_eq!(lines2.len(), 2);
        assert_eq!(lines2[0].len(), ROW_WIDTH);
        assert_eq!(lines2[1], "B");
    }

    #[test]
    fn expands_tabs_strips_utf8_bom_and_skips_control_bytes() {
        let input = b"\xEF\xBB\xBF\tHi\x00!\nA\tB";
        let (lines, has_more) = render_page(input, 0);
        assert!(!has_more);
        assert_eq!(lines, vec!["    Hi!", "A   B"]);
    }

    #[test]
    fn paginates_exact_and_multi_page_documents_with_early_stop() {
        // Exactly 18 lines with trailing newline -> 1 page, has_more == false
        let mut exact = Vec::new();
        for i in 1..=TXT_PAGE_ROWS {
            exact.extend_from_slice(std::format!("Row {i}\n").as_bytes());
        }
        let (p0, more0) = render_page(&exact, 0);
        assert_eq!(p0.len(), TXT_PAGE_ROWS);
        assert_eq!(p0[0], "Row 1");
        assert_eq!(p0[TXT_PAGE_ROWS - 1], "Row 18");
        assert!(!more0);

        // Add 2 more lines -> page 0 stops early with has_more == true, page 1 has 2 lines
        let mut multi = exact.clone();
        multi.extend_from_slice(b"Row 19\nRow 20\n");

        let mut pager = TextPager::new(0);
        assert!(!pager.push_chunk(&multi)); // Stops early once Row 19 is detected
        let page0 = pager.finish();
        assert_eq!(page0.row_count, TXT_PAGE_ROWS);
        assert!(page0.has_more);

        let (p1, more1) = render_page(&multi, 1);
        assert_eq!(p1, vec!["Row 19", "Row 20"]);
        assert!(!more1);
    }

    #[test]
    fn trailing_split_crlf_after_last_page_row_does_not_report_has_more() {
        let mut input = Vec::new();
        for i in 1..=TXT_PAGE_ROWS {
            input.extend_from_slice(std::format!("L{i}\r\n").as_bytes());
        }
        // Split right between the final \r and \n
        let split = input.len() - 1;
        let mut pager = TextPager::new(0);
        assert!(pager.push_chunk(&input[..split]));
        assert!(pager.push_chunk(&input[split..]));
        let page = pager.finish();
        assert_eq!(page.row_count, TXT_PAGE_ROWS);
        assert!(!page.has_more);
    }
}
