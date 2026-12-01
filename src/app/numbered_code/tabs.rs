use std::ops::Range;

use gpui_kit::SharedString;

/// Display-only tab expansion. All other text, including CRLF and UTF-8, is
/// unchanged; sparse offsets keep highlighting and copying in source bytes.
pub(super) struct DisplayText {
    pub(super) text: SharedString,
    tabs: Vec<Tab>,
}

struct Tab {
    source: usize,
    display: Range<usize>,
}

impl DisplayText {
    pub(super) fn new(source: SharedString) -> Self {
        if !source.contains('\t') {
            return Self {
                text: source,
                tabs: Vec::new(),
            };
        }
        let mut text = String::with_capacity(source.len());
        let mut tabs = Vec::new();
        let mut column = 0;
        for (offset, character) in source.char_indices() {
            match character {
                '\t' => {
                    let spaces = 4 - column % 4;
                    let start = text.len();
                    text.extend(std::iter::repeat_n(' ', spaces));
                    tabs.push(Tab {
                        source: offset,
                        display: start..text.len(),
                    });
                    column += spaces;
                }
                '\r' | '\n' => {
                    text.push(character);
                    column = 0;
                }
                _ => {
                    text.push(character);
                    column += 1;
                }
            }
        }
        Self {
            text: text.into(),
            tabs,
        }
    }

    pub(super) fn offset(&self, source: usize) -> usize {
        let before = self.tabs.partition_point(|tab| tab.source < source);
        before.checked_sub(1).map_or(source, |last| {
            let tab = &self.tabs[last];
            tab.display.end + (source - tab.source - 1)
        })
    }

    pub(super) fn range(&self, source: Range<usize>) -> Range<usize> {
        self.offset(source.start)..self.offset(source.end)
    }

    fn source_offset(&self, display: usize, end: bool) -> usize {
        let before = self.tabs.partition_point(|tab| tab.display.start < display);
        before.checked_sub(1).map_or(display, |last| {
            let tab = &self.tabs[last];
            if display < tab.display.end {
                tab.source + usize::from(end)
            } else {
                tab.source + 1 + (display - tab.display.end)
            }
        })
    }

    /// A selection touching part of a displayed tab copies that original tab.
    pub(super) fn source_range(&self, display: Range<usize>) -> Range<usize> {
        let start = self.source_offset(display.start, false);
        let end = if display.is_empty() {
            start
        } else {
            self.source_offset(display.end, true)
        };
        start..end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_indentation_keeps_source_offsets_and_copy_bytes() {
        let source =
            "class Example {\r\n\t@Resource\r\n    // 中文😀\r\n \t\tString name;\r\n}\r\n";
        let display = DisplayText::new(source.into());
        assert_eq!(
            display.text.as_ref(),
            "class Example {\r\n    @Resource\r\n    // 中文😀\r\n        String name;\r\n}\r\n"
        );
        for (offset, character) in source.char_indices() {
            let range = offset..offset + character.len_utf8();
            assert_eq!(display.source_range(display.range(range.clone())), range);
        }
        assert_eq!(display.offset(source.len()), display.text.len());
        assert_eq!(display.source_range(0..display.text.len()), 0..source.len());
        let tab = source.find('\t').unwrap();
        assert_eq!(display.source_range(tab + 1..tab + 2), tab..tab + 1);
        assert_eq!(display.source_range(tab + 2..tab + 2), tab..tab);
        let token = source.find("String").unwrap();
        assert_eq!(&display.text[display.range(token..token + 6)], "String");
    }

    #[test]
    fn inline_and_trailing_tabs_advance_to_the_next_stop() {
        let source = "ab\tcd\t\n\t\t\n    \tend\t";
        let display = DisplayText::new(source.into());
        assert_eq!(display.text.as_ref(), "ab  cd  \n        \n        end ");
        for source in ["", "    中文\r\n", "a\nb"] {
            let display = DisplayText::new(source.into());
            assert_eq!(display.text.as_ref(), source);
            assert_eq!(display.range(0..source.len()), 0..source.len());
            assert_eq!(display.source_range(0..source.len()), 0..source.len());
        }
    }
}
