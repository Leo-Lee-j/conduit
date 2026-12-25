use super::{Error, Event, Value};

const MAX_EVENT: usize = 256 * 1024;

/// Incremental UTF-8/SSE framing; no line or unterminated event can grow without
/// a bound. EOF deliberately discards partial events.
pub(super) struct Decoder {
    session: String,
    epoch: Option<String>,
    line: Vec<u8>,
    event: String,
    data: String,
    id: String,
    bytes: usize,
    cr: bool,
    first: bool,
}

impl Decoder {
    pub(super) fn new(session: &str) -> Self {
        Self {
            session: session.into(),
            epoch: None,
            line: Vec::new(),
            event: String::new(),
            data: String::new(),
            id: String::new(),
            bytes: 0,
            cr: false,
            first: true,
        }
    }

    pub(super) fn push(&mut self, byte: u8) -> Result<Option<Event>, Error> {
        if byte == b'\n' && std::mem::take(&mut self.cr) {
            return Ok(None);
        }
        self.cr = byte == b'\r';
        self.bytes += 1;
        if self.bytes > MAX_EVENT {
            return Err(Error::ResponseTooLarge);
        }
        if !matches!(byte, b'\r' | b'\n') {
            self.line.push(byte);
            return Ok(None);
        }
        let bytes = std::mem::take(&mut self.line);
        let mut line = std::str::from_utf8(&bytes).map_err(|_| Error::InvalidResponse)?;
        if std::mem::take(&mut self.first) {
            line = line.strip_prefix('\u{feff}').unwrap_or(line);
        }
        if line.is_empty() {
            let result = self.dispatch();
            self.data.clear();
            self.event.clear();
            self.id.clear();
            self.bytes = 0;
            return result;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => self.event = value.into(),
            "data" => {
                self.data.push_str(value);
                self.data.push('\n');
            }
            "id" if !value.contains('\0') => self.id = value.into(),
            _ => {}
        }
        Ok(None)
    }

    fn dispatch(&mut self) -> Result<Option<Event>, Error> {
        let Some(data) = self.data.strip_suffix('\n') else {
            return Ok(None);
        };
        match self.event.as_str() {
            "refresh" => {
                if data.is_empty()
                    || data.len() > 128
                    || data.chars().any(char::is_whitespace)
                    || self.id.len() > 128
                {
                    return Err(Error::InvalidResponse);
                }
                self.epoch = Some(data.into());
                Ok(Some(Event::Refresh {
                    epoch: data.into(),
                    revision: self.id.clone(),
                }))
            }
            "live" => {
                let epoch = self.epoch.as_ref().ok_or(Error::InvalidResponse)?;
                let item: Value = serde_json::from_str(data).map_err(|_| Error::InvalidResponse)?;
                if item["session_id"] != self.session
                    || item["kind"] != "assistant"
                    || item["id"]
                        .as_str()
                        .is_none_or(|id| id.is_empty() || id.len() > 256)
                    || item["text_preview"]
                        .as_str()
                        .is_none_or(|text| text.len() > 32 * 1024)
                    || !item["content_truncated"].is_boolean()
                {
                    return Err(Error::InvalidResponse);
                }
                // Older hosts have no run binding. Continue receiving refreshes,
                // but use their HTTP snapshots for text instead of guessing.
                let (Some(host_epoch), Some(run)) =
                    (item["host_epoch"].as_str(), item["run_id"].as_str())
                else {
                    return Ok(None);
                };
                if host_epoch != epoch || run.is_empty() || run.len() > 256 {
                    return Err(Error::InvalidResponse);
                }
                Ok(Some(Event::Live {
                    epoch: epoch.clone(),
                    run: run.into(),
                    item,
                }))
            }
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests;
