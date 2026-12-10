//! Positions in a source file: byte offsets to characters, lines, columns.

pub struct LineIndex {
    /// Byte offset where each line starts.
    line_starts: Vec<usize>,
    text: String,
}

impl LineIndex {
    pub fn new(text: &str) -> Self {
        let mut line_starts = vec![0];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        LineIndex {
            line_starts,
            text: text.to_string(),
        }
    }

    /// 1-based line and 0-based character column of a byte offset.
    pub fn line_col(&self, byte: usize) -> (usize, usize) {
        let line = match self.line_starts.binary_search(&byte) {
            Ok(i) => i,
            Err(i) => i - 1,
        };
        let start = self.line_starts[line];
        let col = self.text[start..byte.min(self.text.len())].chars().count();
        (line + 1, col)
    }

    /// Character offset of a byte offset.
    pub fn char_pos(&self, byte: usize) -> usize {
        self.text[..byte.min(self.text.len())].chars().count()
    }
}
