//! Parsing for EVE Online chat log files.
//!
//! Chat logs live in `<EVE logs root>/Chatlogs/` as UTF-16LE encoded text
//! files, one per chat channel per session. Each file starts with a
//! dashed header block containing metadata, followed by one line per chat
//! message:
//!
//! ```text
//! ------------------------------------------------------------
//! Channel ID:    ((u'solarsystemid2', 30002597),)
//! Channel Name:  Local
//! Listener:      Some Character
//! Session started: 2024.01.15 20:15:32
//! ------------------------------------------------------------
//! [ 2024.01.15 20:15:33 ] EVE System > Channel changed to Local : Jita
//! [ 2024.01.15 20:16:01 ] Some Guy > o/
//! ```
//!
//! Gamelogs use the same encoding and message-line format under a
//! `Listener:` / `Session started:` header (without the channel fields),
//! so this parser is intentionally lenient about which header fields are
//! present.

use anyhow::{Context, Result, bail};
use chrono::{DateTime, NaiveDateTime, Utc};
use std::path::Path;

/// EVE writes log timestamps in this format, always in UTC (EVE/"New Eden" time).
pub const EVE_TIMESTAMP_FORMAT: &str = "%Y.%m.%d %H:%M:%S";

/// Metadata parsed from a log file's header block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatlogHeader {
    pub channel_name: Option<String>,
    pub listener: Option<String>,
    pub session_started: Option<DateTime<Utc>>,
}

/// A single parsed `[ timestamp ] Sender > message` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatlogLine {
    pub timestamp: DateTime<Utc>,
    pub sender: String,
    pub message: String,
}

/// A fully parsed log file: header metadata plus every message line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chatlog {
    pub header: ChatlogHeader,
    pub lines: Vec<ChatlogLine>,
}

/// Decode raw EVE log file bytes (UTF-16LE, with an optional `FF FE` BOM)
/// into a UTF-8 `String`.
pub fn decode_utf16le(bytes: &[u8]) -> Result<String> {
    if bytes.is_empty() {
        return Ok(String::new());
    }

    let body = if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        &bytes[2..]
    } else {
        bytes
    };

    if body.len() % 2 != 0 {
        bail!("EVE log file has an odd byte length; not valid UTF-16LE data");
    }

    let units: Vec<u16> = body
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();

    String::from_utf16(&units).context("EVE log file contains invalid UTF-16 data")
}

fn parse_eve_timestamp(s: &str) -> Option<DateTime<Utc>> {
    NaiveDateTime::parse_from_str(s.trim(), EVE_TIMESTAMP_FORMAT)
        .ok()
        .map(|naive| naive.and_utc())
}

/// Parse just the header block of a decoded log file. Cheap enough to run
/// against every candidate file in a directory when hunting for the right
/// one (e.g. by `Listener:`), without paying to parse the whole message body.
pub fn parse_header_only(text: &str) -> ChatlogHeader {
    let mut header = ChatlogHeader::default();
    let mut dash_count = 0;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("------") {
            dash_count += 1;
            if dash_count == 2 {
                break;
            }
            continue;
        }
        if dash_count != 1 {
            continue;
        }

        if let Some(value) = trimmed.strip_prefix("Channel Name:") {
            header.channel_name = Some(value.trim().to_string());
        } else if let Some(value) = trimmed.strip_prefix("Listener:") {
            header.listener = Some(value.trim().to_string());
        } else if let Some(value) = trimmed.strip_prefix("Session started:") {
            header.session_started = parse_eve_timestamp(value);
        }
    }

    header
}

/// Parse a decoded log file's full text into header metadata and message lines.
pub fn parse(text: &str) -> Chatlog {
    let header = parse_header_only(text);

    // Skip past the header (up through the second "------" delimiter line)
    // before parsing message lines, so header text can never be
    // misinterpreted as a chat message.
    let mut dash_count = 0;
    let mut body_start_line = 0;
    for (idx, line) in text.lines().enumerate() {
        if line.trim().starts_with("------") {
            dash_count += 1;
            if dash_count == 2 {
                body_start_line = idx + 1;
                break;
            }
        }
    }

    let lines = text
        .lines()
        .skip(body_start_line)
        .filter_map(parse_message_line)
        .collect();

    Chatlog { header, lines }
}

/// Parse a single `[ timestamp ] Sender > message` log line. Returns
/// `None` for blank lines or anything that doesn't match the expected shape
/// (EVE occasionally writes bare notices without a `Sender >` prefix).
fn parse_message_line(line: &str) -> Option<ChatlogLine> {
    // Some clients prepend a zero-width no-break space / BOM to each line.
    let line = line.trim_start_matches('\u{feff}').trim();
    if line.is_empty() {
        return None;
    }

    let rest = line.strip_prefix('[')?;
    let close = rest.find(']')?;
    let timestamp = parse_eve_timestamp(&rest[..close])?;

    let after_bracket = rest[close + 1..].trim_start();
    let sep = after_bracket.find(" > ")?;
    let sender = after_bracket[..sep].trim().to_string();
    let message = after_bracket[sep + 3..].trim().to_string();

    Some(ChatlogLine {
        timestamp,
        sender,
        message,
    })
}

/// Read a log file from disk and parse it.
pub fn read_file(path: &Path) -> Result<Chatlog> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("failed to read EVE log file {}", path.display()))?;
    let text = decode_utf16le(&bytes)
        .with_context(|| format!("failed to decode EVE log file {}", path.display()))?;
    Ok(parse(&text))
}

#[cfg(test)]
pub(crate) fn encode_utf16le_with_bom(s: &str) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xFE];
    for unit in s.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "------------------------------------------------------------\r\n\
Channel ID:    ((u'solarsystemid2', 30002597),)\r\n\
Channel Name:  Local\r\n\
Listener:      Sam Fuller\r\n\
Session started: 2024.01.15 20:15:32\r\n\
------------------------------------------------------------\r\n\
[ 2024.01.15 20:15:33 ] EVE System > Channel changed to Local : Jita\r\n\
[ 2024.01.15 20:16:01 ] Some Guy > o/\r\n";

    #[test]
    fn parses_header_fields() {
        let log = parse(SAMPLE);
        assert_eq!(log.header.channel_name.as_deref(), Some("Local"));
        assert_eq!(log.header.listener.as_deref(), Some("Sam Fuller"));
        assert!(log.header.session_started.is_some());
    }

    #[test]
    fn parses_message_lines_in_order() {
        let log = parse(SAMPLE);
        assert_eq!(log.lines.len(), 2);
        assert_eq!(log.lines[0].sender, "EVE System");
        assert_eq!(log.lines[0].message, "Channel changed to Local : Jita");
        assert_eq!(log.lines[1].sender, "Some Guy");
        assert_eq!(log.lines[1].message, "o/");
    }

    #[test]
    fn header_only_parse_ignores_message_body() {
        let header = parse_header_only(SAMPLE);
        assert_eq!(header.listener.as_deref(), Some("Sam Fuller"));
    }

    #[test]
    fn decodes_utf16le_with_bom_round_trip() {
        let bytes = encode_utf16le_with_bom(SAMPLE);
        let decoded = decode_utf16le(&bytes).unwrap();
        assert_eq!(decoded, SAMPLE);
    }

    #[test]
    fn decode_rejects_odd_length_payload() {
        let bytes = vec![0xFF, 0xFE, 0x41];
        assert!(decode_utf16le(&bytes).is_err());
    }

    #[test]
    fn ignores_blank_and_malformed_lines() {
        let text = "------\r\nListener: X\r\n------\r\n\r\nnot a log line\r\n[ 2024.01.15 20:15:33 ] EVE System > hi\r\n";
        let log = parse(text);
        assert_eq!(log.lines.len(), 1);
        assert_eq!(log.lines[0].message, "hi");
    }

    #[test]
    fn read_file_round_trips_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Local_20240115_201532.txt");
        std::fs::write(&path, encode_utf16le_with_bom(SAMPLE)).unwrap();

        let log = read_file(&path).unwrap();
        assert_eq!(log.header.listener.as_deref(), Some("Sam Fuller"));
        assert_eq!(log.lines.len(), 2);
    }
}
