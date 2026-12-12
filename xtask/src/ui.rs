//! Cohesive, zero-dependency terminal formatting utilities for `xtask`.

use std::env;
use std::io::{self, IsTerminal};
use std::path::Path;
use std::time::Duration;

const RULE_WIDTH: usize = 72;
const BAR_WIDTH: usize = 16;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const CYAN: &str = "\x1b[36m";
const BOLD_RED: &str = "\x1b[1;31m";
const BOLD_GREEN: &str = "\x1b[1;32m";
const BOLD_YELLOW: &str = "\x1b[1;33m";
const BOLD_BLUE: &str = "\x1b[1;34m";
const BOLD_CYAN: &str = "\x1b[1;36m";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarTone {
    /// Dynamic usage where higher utilization approaches a budget limit.
    Usage,
    /// Stack region where health depends on remaining stack headroom.
    Stack { avail: usize, min_required: usize },
    /// Fixed-size static region (ROM or pre-allocated DMA/CRT buffer).
    Fixed,
    /// Artifact not yet present on disk.
    Missing,
}

#[derive(Debug, Clone, Copy)]
pub struct Style {
    color: bool,
}

impl Style {
    pub fn detect_stdout() -> Self {
        Self {
            color: should_use_color(io::stdout().is_terminal()),
        }
    }

    pub fn detect_stderr() -> Self {
        Self {
            color: should_use_color(io::stderr().is_terminal()),
        }
    }

    #[cfg(test)]
    pub fn plain() -> Self {
        Self { color: false }
    }

    #[cfg(test)]
    pub fn colored() -> Self {
        Self { color: true }
    }

    fn wrap(&self, code: &str, text: &str) -> String {
        if self.color {
            format!("{code}{text}{RESET}")
        } else {
            text.to_string()
        }
    }

    pub fn bold(&self, text: &str) -> String {
        self.wrap(BOLD, text)
    }

    pub fn dim(&self, text: &str) -> String {
        self.wrap(DIM, text)
    }

    pub fn green(&self, text: &str) -> String {
        self.wrap(BOLD_GREEN, text)
    }

    pub fn yellow(&self, text: &str) -> String {
        self.wrap(BOLD_YELLOW, text)
    }

    pub fn cyan(&self, text: &str) -> String {
        self.wrap(CYAN, text)
    }

    /// Top-level command banner: `==> YieArFirmware · <title>`
    pub fn banner(&self, title: &str) {
        println!(
            "{} {} {} {}",
            self.wrap(BOLD_CYAN, "==>"),
            self.bold("YieArFirmware"),
            self.dim("·"),
            self.bold(title),
        );
    }

    /// Numbered build phase header: `[1/3] Firmware (STM32F405, release)`
    pub fn step(&self, index: usize, total: usize, title: &str) {
        let tag = format!("[{index}/{total}]");
        println!("\n{} {}", self.wrap(BOLD_BLUE, &tag), self.bold(title));
    }

    /// Indented tool/action line aligned to the same 7-char tag grid as the Makefiles.
    pub fn action(&self, tag: &str, detail: &str) {
        let padded = format!("{tag:<7}");
        println!("  {} {detail}", self.wrap(BOLD_CYAN, &padded));
    }

    /// Indented completion line (`  OK      ...`).
    pub fn ok(&self, detail: &str) {
        let padded = format!("{:<7}", "OK");
        println!("  {} {detail}", self.wrap(BOLD_GREEN, &padded));
    }

    /// Horizontal section divider: `── Title ───────────────────────`
    pub fn section(&self, title: &str) {
        // "── " (3) + title + " " (1) + trailing dashes
        let used = 4 + title.chars().count();
        let tail_len = RULE_WIDTH.saturating_sub(used).max(4);
        let tail = "─".repeat(tail_len);
        println!("\n{} {} {}", self.dim("──"), self.bold(title), self.dim(&tail));
    }

    /// Aligned key/value row under a section.
    pub fn kv(&self, label: &str, value: &str) {
        let padded = format!("{label:<18}");
        println!("  {} {value}", self.dim(&padded));
    }

    /// Final success summary line.
    pub fn finish_ok(&self, message: &str) {
        println!("\n{} {}", self.wrap(BOLD_GREEN, "✓"), self.bold(message));
    }

    /// Formatted error line on stderr.
    pub fn error(&self, message: &str) {
        eprintln!("{} {message}", self.wrap(BOLD_RED, "✗ error:"));
    }

    /// Renders a single aligned row in the Memory Budget table.
    pub fn budget_row(
        &self,
        name: &str,
        cap_label: &str,
        used: usize,
        total: usize,
        tone: BarTone,
        note: &str,
    ) {
        let pct = if total > 0 {
            (used as f64 / total as f64) * 100.0
        } else {
            0.0
        };
        let bar = format!("[{}]", progress_bar(used, total, BAR_WIDTH));
        let pct_str = format!("{pct:>5.1}%");

        let (styled_bar, styled_pct) = match tone {
            BarTone::Usage => {
                let code = if pct >= 90.0 {
                    BOLD_RED
                } else if pct >= 75.0 {
                    BOLD_YELLOW
                } else {
                    BOLD_GREEN
                };
                (self.wrap(code, &bar), self.wrap(code, &pct_str))
            }
            BarTone::Stack {
                avail,
                min_required,
            } => {
                let code = if avail < min_required {
                    BOLD_RED
                } else if avail < min_required.saturating_mul(2) {
                    BOLD_YELLOW
                } else {
                    BOLD_GREEN
                };
                (self.wrap(code, &bar), self.wrap(code, &pct_str))
            }
            BarTone::Fixed => (self.cyan(&bar), self.dim(&pct_str)),
            BarTone::Missing => (self.yellow(&bar), self.yellow(&pct_str)),
        };

        let used_s = format_num(used as u64);
        let total_s = format_num(total as u64);
        let name_col = format!("{name:<10}");
        let cap_col = format!("{:<7}", format!("({cap_label})"));

        println!(
            "  {} {} {} {}  {:>6} / {:>6} B  {}",
            self.bold(&name_col),
            self.dim(&cap_col),
            styled_bar,
            styled_pct,
            used_s,
            total_s,
            self.dim(note),
        );
    }
}

fn should_use_color(is_tty: bool) -> bool {
    if env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
        return false;
    }
    if env::var("TERM").is_ok_and(|t| t == "dumb") {
        return false;
    }
    if let Ok(force) = env::var("CLICOLOR_FORCE") {
        if !force.is_empty() && force != "0" {
            return true;
        }
    }
    is_tty
}

/// Formats an integer with ASCII thousands separators (e.g. `49152` -> `"49,152"`).
pub fn format_num(n: u64) -> String {
    let s = n.to_string();
    let len = s.len();
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Formats a byte count with thousands separators and unit (e.g. `"65,536 B"`).
pub fn format_bytes(n: usize) -> String {
    format!("{} B", format_num(n as u64))
}

/// Formats an elapsed build duration concisely (e.g. `"0.87s"` or `"1m 04.2s"`).
pub fn format_duration(d: Duration) -> String {
    let secs = d.as_secs_f64();
    if secs < 60.0 {
        format!("{secs:.2}s")
    } else {
        let mins = (secs / 60.0).floor() as u64;
        let rem = secs - (mins as f64) * 60.0;
        format!("{mins}m {rem:04.1}s")
    }
}

/// Renders a fixed-width Unicode progress bar (`█` filled, `░` empty).
pub fn progress_bar(used: usize, total: usize, width: usize) -> String {
    if total == 0 || width == 0 {
        return "░".repeat(width);
    }
    let ratio = (used as f64 / total as f64).clamp(0.0, 1.0);
    let filled = (ratio * width as f64).round() as usize;
    let filled = filled.min(width);
    format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}

/// Returns a workspace-relative display path when `path` is inside `root`.
pub fn display_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_numbers_with_commas() {
        assert_eq!(format_num(0), "0");
        assert_eq!(format_num(392), "392");
        assert_eq!(format_num(1000), "1,000");
        assert_eq!(format_num(12832), "12,832");
        assert_eq!(format_num(65536), "65,536");
        assert_eq!(format_num(1_048_576), "1,048,576");
        assert_eq!(format_bytes(49152), "49,152 B");
    }

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(Duration::from_millis(870)), "0.87s");
        assert_eq!(format_duration(Duration::from_millis(12)), "0.01s");
        assert_eq!(format_duration(Duration::from_millis(64_200)), "1m 04.2s");
    }

    #[test]
    fn renders_clamped_progress_bars() {
        assert_eq!(progress_bar(0, 100, 10), "░░░░░░░░░░");
        assert_eq!(progress_bar(50, 100, 10), "█████░░░░░");
        assert_eq!(progress_bar(100, 100, 10), "██████████");
        assert_eq!(progress_bar(200, 100, 10), "██████████");
        assert_eq!(progress_bar(10, 0, 4), "░░░░");
    }

    #[test]
    fn strips_workspace_prefix_when_possible() {
        let root = Path::new("/repo/YieArFlash");
        assert_eq!(
            display_path(root, Path::new("/repo/YieArFlash/target/out.upd")),
            "target/out.upd"
        );
        assert_eq!(
            display_path(root, Path::new("/tmp/custom/out.upd")),
            "/tmp/custom/out.upd"
        );
    }

    #[test]
    fn style_plain_emits_no_ansi_escapes() {
        let s = Style::plain();
        assert_eq!(s.bold("hello"), "hello");
        assert_eq!(s.green("PASS"), "PASS");
        let c = Style::colored();
        assert!(c.bold("hello").contains("\x1b[1m"));
        assert!(c.green("PASS").contains("\x1b[1;32m"));
    }
}
