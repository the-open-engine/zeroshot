use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;

use serde_json::value::RawValue;
use tokio::sync::mpsc;

use super::{
    DriverControl, LiveOutput, LiveOutputStream, NodeRunnerError, ResolvedEnvironment,
    bounded_log_text,
};
use crate::execution::process::ProcessOutputChunk;
use crate::v2_run_ledger::MAX_SAFE_LOG_BYTES;

// Includes oversized-line notices; one additional overflow notice leaves room for usage,
// verifier evidence, a terminal error and timing even when nobody drains the durable queue.
pub(super) const MAX_STDERR_LINES: usize = 1000;
const OMITTED: &str = "script stderr line exceeded 16 KiB (diagnostics omitted)";
const OVERFLOW: &str = "script stderr live line limit exceeded (further diagnostics omitted)";

pub(super) async fn read(
    mut input: mpsc::Receiver<Option<ProcessOutputChunk>>,
    environment: &ResolvedEnvironment,
    control: &DriverControl,
) -> Result<(), NodeRunnerError> {
    let mut lines = StderrLines::new(environment);
    while let Some(chunk) = input.recv().await {
        match chunk {
            Some(chunk) => lines.push(chunk.as_slice(), control).await?,
            None => {
                if lines.oversized || !lines.line.is_empty() {
                    lines.publish(control).await?;
                }
                return Ok(());
            }
        }
    }
    // Interrupted reads never publish a possibly incomplete credential at the cut boundary.
    Ok(())
}

pub(super) struct StderrLines {
    line: Vec<u8>,
    oversized: bool,
    records: usize,
    stopped: bool,
    redactions: Vec<String>,
}

impl StderrLines {
    pub(super) fn new(environment: &ResolvedEnvironment) -> Self {
        let mut redactions = environment
            .iter()
            .flat_map(|(_, value)| {
                // A newline-delimited stream cannot match a literal multiline value as a
                // whole. Include every piece's escaped forms even in non-JSON diagnostics.
                std::iter::once(value)
                    .chain(value.split('\n'))
                    .filter(|piece| !piece.is_empty())
                    .flat_map(|piece| {
                        let debug = format!("{piece:?}");
                        let json = serde_json::to_string(piece)
                            .into_iter()
                            .map(|quoted| quoted[1..quoted.len() - 1].to_owned());
                        [piece.to_owned(), debug[1..debug.len() - 1].to_owned()]
                            .into_iter()
                            .chain(json)
                    })
            })
            .collect::<Vec<_>>();
        redactions.sort();
        redactions.dedup();
        Self {
            line: Vec::with_capacity(MAX_SAFE_LOG_BYTES),
            oversized: false,
            records: 0,
            stopped: false,
            redactions,
        }
    }

    pub(super) async fn push(
        &mut self,
        bytes: &[u8],
        control: &DriverControl,
    ) -> Result<(), NodeRunnerError> {
        for segment in bytes.split_inclusive(|byte| *byte == b'\n') {
            if self.stopped || control.is_cancelled() {
                return Ok(());
            }
            let complete = segment.last() == Some(&b'\n');
            let content = if complete {
                &segment[..segment.len() - 1]
            } else {
                segment
            };
            if content.len() > MAX_SAFE_LOG_BYTES.saturating_sub(self.line.len()) {
                self.oversized = true;
                self.line.clear();
            }
            if !self.oversized {
                self.line.extend_from_slice(content);
            }
            if complete {
                self.publish(control).await?;
                self.line.clear();
                self.oversized = false;
            }
        }
        Ok(())
    }

    pub(super) async fn publish(&mut self, control: &DriverControl) -> Result<(), NodeRunnerError> {
        if self.stopped || control.is_cancelled() {
            return Ok(());
        }
        let (stream, text) = if self.records == MAX_STDERR_LINES {
            self.stopped = true;
            (LiveOutputStream::Error, OVERFLOW.to_owned())
        } else if self.oversized {
            (LiveOutputStream::Error, OMITTED.to_owned())
        } else {
            let safe = self.redact_line();
            // RawValue validates skipped fields iteratively: a bounded, deeply nested value
            // must not prevent recognizing the top-level event or require a recursive tree.
            let event = serde_json::from_str::<BTreeMap<String, &RawValue>>(&safe)
                .ok()
                .and_then(|object| {
                    object
                        .get("event")
                        .and_then(|event| serde_json::from_str::<String>(event.get()).ok())
                });
            let stream = match event.as_deref() {
                Some("progress" | "action") => LiveOutputStream::Output,
                _ => LiveOutputStream::Error,
            };
            (stream, bounded_log_text(safe, MAX_SAFE_LOG_BYTES))
        };
        self.records += 1;
        let mut cancellation = control.cancellation();
        tokio::select! {
            biased;
            () = cancellation.cancelled() => {
                self.stopped = true;
                Ok(())
            }
            result = control.emit(LiveOutput::new(stream, text)?) => result,
        }
    }

    fn redact_line(&self) -> String {
        let text = String::from_utf8_lossy(&self.line);
        let mut hidden = vec![false; text.len()];
        self.hide_matches(&text, |range| hidden[range].fill(true));
        // Decode escape sequences independently of document shape or nesting. Map matches
        // back to the original bytes, preserving formatting and masking raw/decoded overlaps
        // together before either representation can hide a later credential match.
        let (decoded, source) = decoded_json_text(&text);
        self.hide_matches(&decoded, |range| {
            hidden[source[range.start].start..source[range.end - 1].end].fill(true);
        });
        let mut safe = String::new();
        let mut redacting = false;
        for (index, character) in text.char_indices() {
            if hidden[index] {
                if !redacting {
                    safe.push_str("[REDACTED]");
                }
                redacting = true;
            } else {
                safe.push(character);
                redacting = false;
            }
        }
        safe
    }

    fn hide_matches(&self, text: &str, mut hide: impl FnMut(Range<usize>)) {
        for value in &self.redactions {
            let mut offset = 0;
            let mut covered = 0;
            while let Some(start) = text[offset..].find(value) {
                let start = offset + start;
                let end = start + value.len();
                hide(start.max(covered)..end);
                covered = end;
                offset = start + text[start..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }
}

fn decoded_json_text(text: &str) -> (String, Vec<Range<usize>>) {
    let mut decoded = String::with_capacity(text.len());
    let mut source = Vec::with_capacity(text.len());
    let mut offset = 0;
    while offset < text.len() {
        let remaining = &text[offset..];
        let (fragment, bytes) = match json_escape(remaining) {
            Some((fragment, bytes)) => (Cow::Owned(fragment), bytes),
            None => {
                let bytes = remaining.chars().next().map_or(1, char::len_utf8);
                (Cow::Borrowed(&remaining[..bytes]), bytes)
            }
        };
        source.extend(std::iter::repeat_n(offset..offset + bytes, fragment.len()));
        decoded.push_str(&fragment);
        offset += bytes;
    }
    (decoded, source)
}

fn json_escape(text: &str) -> Option<(String, usize)> {
    if !text.starts_with('\\') {
        return None;
    }
    let bytes = if text.as_bytes().get(1) == Some(&b'u') {
        let code = u16::from_str_radix(text.get(2..6)?, 16).ok()?;
        if (0xd800..=0xdbff).contains(&code) {
            12
        } else {
            6
        }
    } else {
        2
    };
    let escaped = text.get(..bytes)?;
    let decoded = serde_json::from_str::<String>(&format!("\"{escaped}\"")).ok()?;
    Some((decoded, bytes))
}
