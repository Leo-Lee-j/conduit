//! Immutable, snapshot-bound requests. Recovery always uses the original key,
//! expiry, version and body; a lost response must never become a new operation.
use super::{Client, Error, validate_id};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone)]
pub(crate) enum Action {
    Send(String),
    Cancel,
    Decide(bool),
    Answer(BTreeMap<String, Vec<String>>),
}

#[derive(Clone)]
pub(crate) enum SessionEdit {
    Rename(String),
    Pin(bool),
    Archive(bool),
}

#[derive(Clone)]
pub(crate) struct Command {
    key: String,
    epoch: String,
    expires: u64,
    version: Option<String>,
    path: String,
    body: Value,
    session: String,
    run: Option<String>,
    ticket: Option<String>,
    method: &'static str,
    creation: Option<(String, String)>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Progress {
    Queued,
    Saving,
    Succeeded,
    Created(String),
    Failed(String),
    /// Identity changed or the receipt was lost. Require checking the history.
    NeedsReview,
}

impl Command {
    fn base(system: &Value, id: &str) -> Result<Self, Error> {
        let epoch = field(system, "host_epoch")?.to_owned();
        validate_id(&epoch)?;
        if system["api_version"] != "v1" || system["writable"] != true {
            return Err(Error::InvalidResponse);
        }
        Ok(Self {
            key: crate::remote::secret().map_err(|e| Error::Network(e.to_string()))?,
            epoch,
            expires: system["server_time"]
                .as_u64()
                .and_then(|time| time.checked_add(180))
                .ok_or(Error::InvalidResponse)?,
            version: None,
            path: format!("/sessions/{id}/runs"),
            body: Value::Null,
            session: id.to_owned(),
            run: None,
            ticket: None,
            method: "POST",
            creation: None,
        })
    }

    pub(crate) fn create(system: &Value, workspace: &str, engine: &str) -> Result<Self, Error> {
        validate_id(workspace)?;
        validate_id(engine)?;
        if system["device_permissions"]["control"] == false
            || system["session_management"]["version"] != 1
            || !system["engines"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["id"] == engine))
        {
            return Err(Error::InvalidResponse);
        }
        let mut command = Self::base(system, "")?;
        command.path = "/sessions".into();
        command.body = json!({"workspace_id":workspace,"engine":engine});
        command.creation = Some((workspace.into(), engine.into()));
        Ok(command)
    }

    pub(crate) fn metadata(
        system: &Value,
        metadata: &Value,
        edit: SessionEdit,
    ) -> Result<Self, Error> {
        let id = field(metadata, "session_id")?;
        validate_id(id)?;
        let version = field(metadata, "version")?;
        if !(3..=128).contains(&version.len()) {
            return Err(Error::InvalidResponse);
        }
        let mut command = Self::base(system, id)?;
        command.method = "PATCH";
        command.path = format!("/sessions/{id}/metadata");
        command.version = Some(version.to_owned());
        command.body = match edit {
            SessionEdit::Rename(title) => {
                let title = title.trim();
                if title.is_empty() || title.contains(['\n', '\r']) || title.chars().count() > 80 {
                    return Err(Error::InvalidResponse);
                }
                json!({"title":title})
            }
            SessionEdit::Pin(pinned) => json!({"pinned":pinned}),
            SessionEdit::Archive(archived) => json!({"archived":archived}),
        };
        Ok(command)
    }

    pub(crate) fn edits_metadata(&self) -> bool {
        self.method == "PATCH" && self.path.ends_with("/metadata")
    }

    pub(crate) fn renames_session(&self) -> bool {
        self.edits_metadata() && self.body["title"].is_string()
    }

    pub(crate) fn model(
        system: &Value,
        catalog: &super::models::Catalog,
        channel: &crate::providers::ModelChannel,
        model: Option<&str>,
        reasoning_effort: Option<crate::providers::ReasoningEffort>,
    ) -> Result<Self, Error> {
        if !catalog.can_change || !catalog.contains(channel, model) {
            return Err(Error::InvalidResponse);
        }
        if let Some(effort) = reasoning_effort
            && catalog
                .reasoning_for(channel, model)
                .is_none_or(|capabilities| capabilities.constrain(effort) != effort)
        {
            return Err(Error::InvalidResponse);
        }
        let mut command = Self::base(system, &catalog.session_id)?;
        command.method = "PATCH";
        command.path = format!("/sessions/{}/models", catalog.session_id);
        command.version = Some(catalog.version.clone());
        command.body = json!({"channel":channel,"model":model});
        if let Some(effort) = reasoning_effort {
            command.body["reasoning_effort"] = json!(effort);
        }
        Ok(command)
    }

    pub(crate) fn edits_model(&self) -> bool {
        self.method == "PATCH" && self.path.ends_with("/models")
    }

    pub(crate) fn permission(
        system: &Value,
        state: &super::permissions::Permissions,
        permission: crate::domain::PermissionLevel,
    ) -> Result<Self, Error> {
        if !state.can_change || state.confined || !state.choices.contains(&permission) {
            return Err(Error::InvalidResponse);
        }
        let mut command = Self::base(system, &state.session_id)?;
        command.method = "PATCH";
        command.path = format!("/sessions/{}/permission", state.session_id);
        command.version = Some(state.version.clone());
        command.body = json!({"permission":permission});
        Ok(command)
    }

    pub(crate) fn edits_permission(&self) -> bool {
        self.method == "PATCH" && self.path.ends_with("/permission")
    }

    pub(crate) fn new(
        system: &Value,
        session: &Value,
        ticket: Option<&str>,
        action: Action,
    ) -> Result<Self, Error> {
        let id = field(session, "id")?;
        validate_id(id)?;
        let mut command = Self::base(system, id)?;
        match action {
            Action::Send(text) => {
                if text.trim().is_empty() || text.len() > crate::remote::MAX_TEXT {
                    return Err(Error::InvalidResponse);
                }
                let version = field(session, "version")?;
                if !(3..=128).contains(&version.len()) {
                    return Err(Error::InvalidResponse);
                }
                command.version = Some(version.to_owned());
                command.body = json!({"text": text});
            }
            action => {
                let run = field(session, "run_id")?;
                validate_id(run)?;
                command.run = Some(run.to_owned());
                command.path.push_str(&format!("/{run}"));
                match action {
                    Action::Cancel => {
                        command.path.push_str("/cancel");
                        command.body = json!({});
                    }
                    Action::Decide(_) | Action::Answer(_) => {
                        let ticket = ticket.ok_or(Error::InvalidResponse)?;
                        // Ticket IDs originate in CLIs and may contain punctuation.
                        if ticket.is_empty() || ticket.len() > 1024 {
                            return Err(Error::InvalidResponse);
                        }
                        command.ticket = Some(ticket.to_owned());
                        let ticket = percent_encoding::utf8_percent_encode(
                            ticket,
                            percent_encoding::NON_ALPHANUMERIC,
                        );
                        command.path.push_str(&format!("/approvals/{ticket}"));
                        command.body = match action {
                            Action::Decide(allow) => json!({"kind":"decision", "allow":allow}),
                            Action::Answer(answers) => json!({"kind":"answer", "answers":answers}),
                            _ => unreachable!(),
                        };
                    }
                    Action::Send(_) => unreachable!(),
                }
            }
        }
        Ok(command)
    }

    pub(crate) fn sent_text(&self) -> Option<&str> {
        self.body["text"].as_str()
    }

    fn submit(&self, client: &Client, token: &str) -> Result<(), Error> {
        let mut headers = vec![
            ("X-Conduit-Epoch", self.epoch.clone()),
            ("Idempotency-Key", self.key.clone()),
            ("X-Conduit-Request-Expires", self.expires.to_string()),
        ];
        if let Some(version) = &self.version {
            headers.push(("If-Match", version.clone()));
        }
        let receipt = client.request_with_headers(
            self.method,
            &self.path,
            token,
            Some(&self.body),
            &headers,
        )?;
        if receipt["operation_id"] != self.key || receipt["host_epoch"] != self.epoch {
            return Err(Error::InvalidResponse);
        }
        Ok(())
    }

    pub(crate) fn advance(
        &self,
        client: &Client,
        token: &str,
        first: bool,
    ) -> Result<Progress, Error> {
        if first {
            match self.submit(client, token) {
                Err(Error::Http(status @ (400 | 403 | 409 | 410 | 412 | 413 | 422 | 428))) => {
                    return Ok(Progress::Failed(Error::Http(status).to_string()));
                }
                other => other?,
            }
        }
        let path = format!("/operations/{}", self.key);
        let receipt = match client.get_json(&path, token) {
            Err(Error::Http(401)) => return Ok(Progress::NeedsReview),
            Err(Error::Http(404)) => {
                // The original POST may never have arrived. The server checks
                // epoch and expiry before accepting this identical request.
                match self.submit(client, token) {
                    Err(Error::Http(400 | 403 | 409 | 410 | 412 | 413 | 422 | 428)) => {
                        return Ok(Progress::NeedsReview);
                    }
                    other => other?,
                }
                client.get_json(&path, token)?
            }
            other => other?,
        };
        self.progress(&receipt)
    }

    fn progress(&self, receipt: &Value) -> Result<Progress, Error> {
        if receipt["host_epoch"] != self.epoch {
            return Ok(Progress::NeedsReview);
        }
        if receipt["id"] != self.key {
            return Err(Error::InvalidResponse);
        }
        Ok(match receipt["state"].as_str() {
            Some("queued") => Progress::Queued,
            Some("saving") => Progress::Saving,
            Some("failed") => Progress::Failed(field(&receipt["error"], "message")?.to_owned()),
            Some("succeeded") => {
                let result = &receipt["result"];
                if let Some((workspace, engine)) = &self.creation {
                    let id = field(result, "session_id")?;
                    if result["saved"] != true
                        || result["workspace_id"] != *workspace
                        || result["engine"] != *engine
                        || id.parse::<u64>().is_err()
                    {
                        return Err(Error::InvalidResponse);
                    }
                    return Ok(Progress::Created(id.to_owned()));
                }
                let valid = result["session_id"] == self.session
                    && if self.sent_text().is_some()
                        || self.edits_metadata()
                        || self.edits_model()
                        || self.edits_permission()
                    {
                        result["saved"] == true
                    } else {
                        result["run_id"].as_str() == self.run.as_deref()
                            && match &self.ticket {
                                Some(ticket) => {
                                    result["ticket"] == *ticket && result["submitted"] == true
                                }
                                None => result["cancel_requested"] == true,
                            }
                    };
                if !valid {
                    return Err(Error::InvalidResponse);
                }
                Progress::Succeeded
            }
            _ => return Err(Error::InvalidResponse),
        })
    }
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str, Error> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::InvalidResponse)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipts_must_match_key_epoch_and_exact_target_before_reporting_success() {
        let system =
            json!({"api_version":"v1","writable":true,"host_epoch":"epoch1","server_time":1000});
        let session = json!({"id":"42","version":"\"v1\"","run_id":"run1"});
        let command =
            Command::new(&system, &session, Some("ticket1"), Action::Decide(true)).unwrap();
        assert_eq!(command.expires, 1180); // Based on the host's clock.
        let mut receipt = json!({"id":command.key,"host_epoch":"epoch1","state":"succeeded",
            "result":{"session_id":"42","run_id":"run1","ticket":"ticket1","submitted":true}});
        assert_eq!(command.progress(&receipt).unwrap(), Progress::Succeeded);
        receipt["result"]["run_id"] = json!("run2");
        assert!(command.progress(&receipt).is_err());
        receipt["result"]["run_id"] = json!("run1");
        receipt["result"]["ticket"] = json!("ticket2");
        assert!(command.progress(&receipt).is_err());
        receipt["result"]["ticket"] = json!("ticket1");
        receipt["id"] = json!("another-request");
        assert!(command.progress(&receipt).is_err());
        receipt["host_epoch"] = json!("epoch2");
        assert_eq!(command.progress(&receipt).unwrap(), Progress::NeedsReview);
    }

    #[test]
    fn send_success_requires_saved_receipt_and_valid_text() {
        let system =
            json!({"api_version":"v1","writable":true,"host_epoch":"epoch1","server_time":1000});
        let session = json!({"id":"42","version":"\"v1\""});
        assert!(Command::new(&system, &session, None, Action::Send(" \n".into())).is_err());
        assert!(Command::new(&system, &session, None, Action::Cancel).is_err());
        let command = Command::new(&system, &session, None, Action::Send("hello".into())).unwrap();
        let mut receipt = json!({"id":command.key,"host_epoch":"epoch1","state":"succeeded", "result":{"session_id":"42"}});
        assert!(command.progress(&receipt).is_err());
        receipt["result"]["saved"] = json!(true);
        assert_eq!(command.progress(&receipt).unwrap(), Progress::Succeeded);
    }
}

#[cfg(test)]
mod management_tests;

#[cfg(test)]
mod model_tests;
