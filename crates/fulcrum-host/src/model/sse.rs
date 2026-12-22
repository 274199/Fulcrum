//! Incremental Server-Sent Events parser operating on arbitrary byte chunks.

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub data: String,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SseParseError {
    #[error("SSE line is not valid UTF-8")]
    InvalidUtf8,
}

/// A streaming SSE parser.
///
/// Lines may be split across arbitrary byte chunks. Only `data` fields are retained; comments and
/// other fields (`event`, `id`, `retry`) are ignored. An event is dispatched on an empty line and
/// multiple `data:` lines are joined with `\n`. Pending incomplete events are discarded on
/// [`SseParser::finish`], matching the SSE rule that EOF does not dispatch a partial event.
#[derive(Debug, Default)]
pub struct SseParser {
    buffer: Vec<u8>,
    data_lines: Vec<String>,
    /// A line ended with CR at the end of the previous chunk; swallow an LF that starts the next
    /// chunk so a split CRLF is treated as a single line terminator.
    skip_lf: bool,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds a network chunk and returns every event completed by it.
    pub fn push(&mut self, mut chunk: &[u8]) -> Result<Vec<SseEvent>, SseParseError> {
        if chunk.is_empty() {
            return Ok(Vec::new());
        }
        if self.skip_lf {
            self.skip_lf = false;
            if let Some(rest) = chunk.strip_prefix(b"\n") {
                chunk = rest;
            }
        }
        if chunk.is_empty() {
            return Ok(Vec::new());
        }
        self.buffer.extend_from_slice(chunk);

        let mut events = Vec::new();
        let mut position = 0;
        let len = self.buffer.len();

        while position < len {
            let Some((line_end, separator_len)) = find_line_terminator(&self.buffer, position)
            else {
                break;
            };

            if self.buffer[line_end] == b'\r' && line_end + 1 == len {
                self.skip_lf = true;
            }
            let line = std::str::from_utf8(&self.buffer[position..line_end])
                .map_err(|_| SseParseError::InvalidUtf8)?;
            if let Some(event) = Self::process_line(&mut self.data_lines, line) {
                events.push(event);
            }
            position = line_end + separator_len;
        }

        if position > 0 {
            self.buffer.drain(..position);
        }
        Ok(events)
    }

    /// Discards any buffered incomplete line or undispatched event at end of stream.
    pub fn finish(&mut self) {
        self.buffer.clear();
        self.data_lines.clear();
        self.skip_lf = false;
    }

    fn process_line(data_lines: &mut Vec<String>, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            if data_lines.is_empty() {
                return None;
            }
            let data = data_lines.join("\n");
            data_lines.clear();
            return Some(SseEvent { data });
        }

        if line.starts_with(':') {
            return None;
        }

        let (field, value) = match line.find(':') {
            Some(index) => {
                let value = &line[index + 1..];
                (&line[..index], value.strip_prefix(' ').unwrap_or(value))
            }
            None => (line, ""),
        };

        if field == "data" {
            data_lines.push(value.to_owned());
        }
        None
    }
}

/// Returns `(line_end_index, separator_len)` for the next complete line ending.
///
/// A trailing CR is treated as a terminator immediately; `SseParser::push` remembers it so a
/// leading LF in the next chunk is swallowed as the second half of a split CRLF.
fn find_line_terminator(buffer: &[u8], start: usize) -> Option<(usize, usize)> {
    let mut index = start;
    while index < buffer.len() {
        match buffer[index] {
            b'\n' => return Some((index, 1)),
            b'\r' => {
                let separator_len = if index + 1 < buffer.len() && buffer[index + 1] == b'\n' {
                    2
                } else {
                    1
                };
                return Some((index, separator_len));
            }
            _ => index += 1,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(data: &str) -> SseEvent {
        SseEvent {
            data: data.to_owned(),
        }
    }

    #[test]
    fn parses_simple_events_across_arbitrary_chunk_boundaries() {
        let input = b"data: {\"a\":1}\n\ndata: {\"b\":2}\r\n\r\n";
        let mut parser = SseParser::new();
        let mut events = Vec::new();
        for byte in input {
            events.extend(parser.push(std::slice::from_ref(byte)).expect("valid SSE"));
        }
        assert_eq!(events, vec![event("{\"a\":1}"), event("{\"b\":2}")]);
    }

    #[test]
    fn joins_multiline_data_and_strips_only_one_leading_space() {
        let mut parser = SseParser::new();
        let events = parser
            .push(b"data: first line\ndata:second line\ndata:  indented\n\n")
            .expect("valid SSE");
        assert_eq!(events, vec![event("first line\nsecond line\n indented")]);
    }

    #[test]
    fn ignores_comments_unknown_fields_and_empty_dispatch() {
        let mut parser = SseParser::new();
        let events = parser
            .push(
                b": keep-alive\n\nevent: message\nid: 7\nretry: 1000\ndata: payload\n\n\
                  data:\n\n",
            )
            .expect("valid SSE");
        assert_eq!(events, vec![event("payload"), event("")]);
    }

    #[test]
    fn handles_split_crlf_without_creating_an_empty_event() {
        let mut parser = SseParser::new();
        assert!(parser.push(b"data: one\r").expect("valid SSE").is_empty());
        let events = parser.push(b"\n\r").expect("valid SSE");
        assert_eq!(events, vec![event("one")]);
        let events = parser.push(b"\n").expect("valid SSE");
        assert!(events.is_empty(), "the LF half of CRLF must be swallowed");
    }

    #[test]
    fn accepts_bare_cr_line_endings() {
        let mut parser = SseParser::new();
        let events = parser
            .push(b"data: one\r\rdata: two\r\r")
            .expect("valid SSE");
        assert_eq!(events, vec![event("one"), event("two")]);
    }

    #[test]
    fn handles_multibyte_utf8_split_across_chunks() {
        let text = "data: 你好 🌍\n\n".as_bytes();
        let mut parser = SseParser::new();
        let mut events = Vec::new();
        for byte in text {
            events.extend(parser.push(std::slice::from_ref(byte)).expect("valid SSE"));
        }
        assert_eq!(events, vec![event("你好 🌍")]);
    }

    #[test]
    fn rejects_invalid_utf8() {
        let mut parser = SseParser::new();
        let error = parser
            .push(b"data: \xff\xfe\n\n")
            .expect_err("invalid UTF-8 must fail");
        assert_eq!(error, SseParseError::InvalidUtf8);
    }

    #[test]
    fn finish_discards_pending_incomplete_events() {
        let mut parser = SseParser::new();
        assert!(
            parser
                .push(b"data: unfinished")
                .expect("valid SSE")
                .is_empty()
        );
        parser.finish();
        let events = parser.push(b"\n\n").expect("valid SSE");
        assert!(events.is_empty());
    }
}
