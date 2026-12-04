//! Shared decoding and header parsing for EVE chat and game logs.

use anyhow::{Context, Result, bail};
use chrono::{DateTime, NaiveDateTime, Utc};

pub fn decode_utf16le(bytes: &[u8]) -> Result<String> {
    let body = bytes.strip_prefix(&[0xff, 0xfe]).unwrap_or(bytes);
    if !body.len().is_multiple_of(2) {
        bail!("EVE log file has an odd UTF-16LE byte length");
    }
    let units: Vec<u16> = body
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).context("EVE log file contains invalid UTF-16 data")
}

pub fn listener(text: &str) -> Option<&str> {
    text.lines()
        .map(|line| line.trim().trim_start_matches('\u{feff}').trim_start())
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| line.strip_prefix("Listener:"))
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

pub fn split_timestamped_line(line: &str) -> Option<(DateTime<Utc>, &str)> {
    let line = line.trim().trim_start_matches('\u{feff}').trim_start();
    let (timestamp, body) = line.strip_prefix('[')?.split_once(']')?;
    let timestamp = NaiveDateTime::parse_from_str(timestamp.trim(), "%Y.%m.%d %H:%M:%S")
        .ok()?
        .and_utc();
    Some((timestamp, body.trim()))
}
