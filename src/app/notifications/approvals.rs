//! Live approval capabilities are separate from persisted navigation/history.
use super::*;
use crate::{
    notifications::{ApprovalCategory, ApprovalOutcome},
    protocol::{Approval, ApprovalKind},
};

mod scope;
use scope::{Scope, Targets};

#[derive(Clone)]
pub(super) struct ApprovalBinding {
    session: u64,
    runtime: String,
    request: String,
    scope: Scope,
}

fn approval_category(approval: &Approval) -> Option<ApprovalCategory> {
    if approval.kind == ApprovalKind::Command
        && approval
            .input
            .get("networkApprovalContext")
            .is_some_and(|context| !context.is_null())
    {
        return Some(ApprovalCategory::NetworkAccess);
    }
    match approval.kind {
        ApprovalKind::Command => Some(ApprovalCategory::Command),
        ApprovalKind::FileChange => Some(ApprovalCategory::FileChange),
        ApprovalKind::Permissions => Some(ApprovalCategory::PermissionExpansion),
        ApprovalKind::ClaudeTool
        | ApprovalKind::OpenCodeTool
        | ApprovalKind::QoderTool
        | ApprovalKind::GeminiTool
        | ApprovalKind::McpTool => Some(ApprovalCategory::Tool),
        ApprovalKind::CodexUserInput
        | ApprovalKind::CodexAsyncUserInput
        | ApprovalKind::ClaudeUserInput
        | ApprovalKind::OpenCodeUserInput
        | ApprovalKind::QoderUserInput => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Impact {
    Read,
    Change,
    Delete,
    Command,
    Push,
    DeleteCommand,
    PushDelete,
    Network,
    Permissions,
    Unknown,
}

impl Impact {
    fn file(self) -> bool {
        matches!(self, Self::Read | Self::Change | Self::Delete)
    }

    fn describe(self, scope: Scope) -> (String, bool) {
        use conduit::i18n::text_static as label;
        let high = matches!(
            self,
            Self::Push | Self::Delete | Self::DeleteCommand | Self::PushDelete | Self::Permissions
        ) || (self.file() && scope == Scope::Outside);
        let risk = if high {
            label("notifications.approvals.risk_high")
        } else if self == Self::Read && scope == Scope::Inside {
            label("notifications.approvals.risk_read")
        } else if self == Self::Unknown
            || self == Self::Command
            || (self.file() && scope == Scope::Unknown)
        {
            label("notifications.approvals.risk_unknown")
        } else {
            label("notifications.approvals.risk_review")
        };
        let scope_label = if self.file() {
            label(match scope {
                Scope::Inside => "notifications.approvals.scope_inside",
                Scope::Outside => "notifications.approvals.scope_outside",
                Scope::Unknown => "notifications.approvals.scope_unknown",
            })
        } else {
            ""
        };
        let message = label(match self {
            Self::Read => "notifications.approvals.consequence_read",
            Self::Change => "notifications.approvals.consequence_file_change",
            Self::Delete => "notifications.approvals.consequence_delete_file",
            Self::Command => "notifications.approvals.consequence_command",
            Self::Push => "notifications.approvals.consequence_push",
            Self::DeleteCommand => "notifications.approvals.consequence_delete_command",
            Self::PushDelete => "notifications.approvals.consequence_push_delete",
            Self::Network => "notifications.approvals.consequence_network_access",
            Self::Permissions => "notifications.approvals.consequence_permission_expansion",
            Self::Unknown => "notifications.approvals.consequence_unknown_tool",
        });
        let text = if scope_label.is_empty() {
            format!("{risk} · {message}")
        } else {
            format!("{risk} · {scope_label} · {message}")
        };
        (text, high)
    }
}

// Codex caches fileChange.changes as an array. Some requests repeat it in an object.
fn file_changes<'a>(
    input: &'a serde_json::Value,
    details: &'a serde_json::Value,
) -> impl Iterator<Item = &'a serde_json::Value> {
    [input, &details["toolInput"]]
        .into_iter()
        .filter_map(|v| v.as_array().or_else(|| v["changes"].as_array()))
        .flatten()
}

fn deletion(item: &serde_json::Value) -> bool {
    item["kind"] == "delete" || item["kind"]["type"] == "delete"
}

fn file_preview(input: &serde_json::Value, details: &serde_json::Value) -> Option<String> {
    // Do not let a large inline patch hide other files or a later deletion.
    let mut paths = std::collections::BTreeSet::new();
    for change in file_changes(input, details) {
        let Some(path) = change["path"].as_str() else {
            continue;
        };
        let dest = [change, &change["kind"]].into_iter().find_map(|value| {
            value["move_path"]
                .as_str()
                .or_else(|| value["movePath"].as_str())
        });
        let action = if deletion(change) {
            0
        } else if dest.is_some() {
            1
        } else {
            2
        };
        paths.insert((action, path, dest));
    }
    if paths.is_empty() {
        return None;
    }
    let mut text = conduit::i18n::format(
        "notifications.approvals.file_count",
        &[("count", paths.len().to_string())],
    );
    for (action, path, dest) in paths {
        text.push_str(if action == 0 { "\n− " } else { "\n• " });
        text.push_str(path);
        if let Some(to) = dest {
            text.push_str(" → ");
            text.push_str(to);
        }
        if text.len() > 1920 {
            break;
        }
    }
    Some(text)
}

/// Presentation only. Neither the scope nor the risk label grants permissions.
fn impact(approval: &Approval, details: &serde_json::Value) -> Impact {
    use crate::app::command_writes::{CommandImpact, command_impact};
    use serde_json::Value;
    let command = |value: &Value| match value.as_str().and_then(command_impact) {
        Some(CommandImpact::Push) => Impact::Push,
        Some(CommandImpact::Delete) => Impact::DeleteCommand,
        Some(CommandImpact::PushAndDelete) => Impact::PushDelete,
        None => Impact::Command,
    };
    let input = &approval.input;
    match approval.kind {
        ApprovalKind::Command => {
            let action = command(
                input
                    .get("command")
                    .filter(|v| !v.is_null())
                    .unwrap_or(&details["toolInput"]["command"]),
            );
            if action == Impact::Command
                && approval_category(approval) == Some(ApprovalCategory::NetworkAccess)
            {
                Impact::Network
            } else {
                action
            }
        }
        ApprovalKind::FileChange => {
            if file_changes(input, details).any(deletion) {
                Impact::Delete
            } else {
                Impact::Change
            }
        }
        ApprovalKind::Permissions => Impact::Permissions,
        ApprovalKind::ClaudeTool => match details["tool_name"].as_str().unwrap_or_default() {
            "Bash" | "PowerShell" => command(&input["command"]),
            "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => Impact::Change,
            "Read" | "Grep" | "Glob" | "LS" | "NotebookRead" => Impact::Read,
            name if crate::protocol::is_web_tool_name(name) => Impact::Network,
            _ => Impact::Unknown,
        },
        ApprovalKind::OpenCodeTool | ApprovalKind::QoderTool | ApprovalKind::GeminiTool => {
            let call = &input["toolCall"];
            match call["kind"].as_str() {
                Some("execute") => command(&call["rawInput"]["command"]),
                Some("edit" | "move") => Impact::Change,
                Some("delete") => Impact::Delete,
                Some("read") => Impact::Read,
                Some("fetch") => Impact::Network,
                _ => Impact::Unknown,
            }
        }
        _ => Impact::Unknown,
    }
}

/// Prefer the command or affected paths to protocol IDs. Keep history bounded
/// and leave the complete request in the conversation's approval details.
fn scoped_message(approval: &Approval, scope: Scope) -> String {
    const MAX_MESSAGE_CHARS: usize = 512;
    let (consequence, preview, _) = scoped_summary(approval, scope);
    let title: String = approval.title.chars().take(160).collect();
    let prefix = format!("{title}\n{consequence}");
    let Some(preview) = preview else {
        return prefix;
    };
    let available = MAX_MESSAGE_CHARS.saturating_sub(prefix.chars().count() + 1);
    if preview.chars().count() <= available {
        return format!("{prefix}\n{preview}");
    }
    let hint =
        conduit::i18n::text_static("notifications.approvals.view_the_session_for_the_full_request");
    let body = preview.strip_suffix(hint).unwrap_or(&preview);
    let hint_chars = hint.chars().count().min(available);
    let body_chars = available.saturating_sub(hint_chars);
    let mut bounded: String = body.chars().take(body_chars).collect();
    bounded.extend(hint.chars().take(hint_chars));
    format!("{prefix}\n{bounded}")
}

fn scoped_summary(approval: &Approval, scope: Scope) -> (String, Option<String>, bool) {
    let details: serde_json::Value = serde_json::from_str(&approval.detail).unwrap_or_default();
    let (mut effect, high) = impact(approval, &details).describe(scope);
    if high && approval_category(approval) == Some(ApprovalCategory::NetworkAccess) {
        effect.push_str(" · ");
        effect.push_str(conduit::i18n::text_static(
            "notifications.approvals.consequence_network_access",
        ));
    }
    let values = [&approval.input, &details];
    let command = values.iter().find_map(|value| {
        [
            "/command",
            "/input/command",
            "/toolInput/command",
            "/toolCall/rawInput/command",
        ]
        .iter()
        .find_map(|path| value.pointer(path).filter(|value| !value.is_null()))
    });
    let path = values.iter().find_map(|value| {
        [
            "/file_path",
            "/path",
            "/input/file_path",
            "/toolInput/changes",
            "/changes",
            "/toolCall/locations",
        ]
        .iter()
        .find_map(|path| value.pointer(path).filter(|value| !value.is_null()))
    });
    let summary = (approval.kind == ApprovalKind::FileChange)
        .then(|| file_preview(&approval.input, &details))
        .flatten()
        .or_else(|| {
            command.or(path).map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string())
            })
        })
        .unwrap_or_else(|| {
            if !approval.input.is_null() {
                approval.input.to_string()
            } else if !details.is_null() {
                details.to_string()
            } else {
                approval.detail.clone()
            }
        });
    let summary = summary.trim();
    if summary.is_empty() || summary == approval.title {
        return (effect, None, high);
    }
    let mut preview: String = summary.chars().take(480).collect();
    if preview.len() < summary.len() {
        preview.push_str(conduit::i18n::text_static(
            "notifications.approvals.view_the_session_for_the_full_request",
        ));
    }
    (effect, Some(preview), high)
}

impl ConduitApp {
    fn approval_scope(&self, session: u64, approval: &Approval) -> Scope {
        let Some(run) = self.session_control.runs.get(&session) else {
            return Scope::Unknown;
        };
        self.notifications
            .approvals
            .values()
            .find(|binding| {
                binding.session == session
                    && binding.request == approval.id
                    && binding.runtime == run.runtime.identity()
            })
            .map(|binding| binding.scope)
            .unwrap_or_default()
    }

    pub(in crate::app) fn approval_summary(
        &self,
        session: u64,
        approval: &Approval,
    ) -> (String, Option<String>, bool) {
        scoped_summary(approval, self.approval_scope(session, approval))
    }

    pub(in crate::app) fn approval_message(&self, session: u64, approval: &Approval) -> String {
        scoped_message(approval, self.approval_scope(session, approval))
    }

    fn apply_approval_scope(&mut self, id: u64, scope: Scope, cx: &mut Context<Self>) {
        let Some((binding, run)) = self.live_notification_approval(id) else {
            return;
        };
        let Some(approval) = run.approvals.get(&binding.request) else {
            return;
        };
        let message = scoped_message(approval, scope);
        if let Some(binding) = self.notifications.approvals.get_mut(&id) {
            binding.scope = scope;
            self.notifications
                .center
                .update_approval_message(id, message);
            self.refresh_notifications(cx);
        }
    }

    pub(in crate::app) fn notify_approval(
        &mut self,
        session: u64,
        prefix: &str,
        approval: &Approval,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.session_notice_target(session) else {
            return;
        };
        let Some(run) = self.session_control.runs.get(&session) else {
            return;
        };
        let runtime = run.runtime.identity().to_owned();
        let directory = run.launch_directory.clone();
        let question = approval.is_user_input();
        // Questions also need a new notification when regeneration reuses a ticket.
        let key = format!("approval/{session}/{prefix}/{runtime}/{}", approval.id);
        let mut notice = Notice::new(
            Source::Session,
            Level::Warning,
            if question {
                conduit::i18n::text_static("notifications.approvals.session_awaiting_your_answer")
            } else {
                conduit::i18n::text_static("notifications.approvals.session_awaiting_approval")
            },
            if question {
                approval.title.clone()
            } else {
                scoped_message(approval, Scope::Unknown)
            },
        )
        .target(target)
        .key(key, "waiting")
        .active()
        .presentation(if self.session_is_notification_visible(session) {
            Presentation::History
        } else {
            Presentation::Toast
        });
        if let Some(category) = approval_category(approval) {
            notice = notice.approval_category(category);
        }
        let id = self.notify_user(notice, cx);
        if !question
            && self
                .notifications
                .center
                .get(id)
                .is_some_and(|record| record.lifecycle == Lifecycle::Active)
        {
            // A retransmission must not replace the original ticket's scope or
            // start another check with a different payload for the same ID.
            if self.notifications.approvals.contains_key(&id) {
                return;
            }
            self.notifications.approvals.insert(
                id,
                ApprovalBinding {
                    session,
                    runtime,
                    request: approval.id.clone(),
                    scope: Scope::Unknown,
                },
            );
            self.refresh_notifications(cx);
            let details = serde_json::from_str(&approval.detail).unwrap_or_default();
            if impact(approval, &details).file() {
                let targets = Targets::collect(approval, &details);
                cx.spawn(async move |this, cx| {
                    let scope = cx
                        .background_executor()
                        .spawn(async move { targets.check(&directory) })
                        .await;
                    if scope != Scope::Unknown {
                        let _ = this.update(cx, |app, cx| app.apply_approval_scope(id, scope, cx));
                    }
                })
                .detach();
            }
        }
    }

    fn live_notification_approval(&self, id: u64) -> Option<(&ApprovalBinding, &ActiveRun)> {
        if self.closing {
            return None;
        }
        let record = self.notifications.center.get(id)?;
        if record.lifecycle != Lifecycle::Active {
            return None;
        }
        let binding = self.notifications.approvals.get(&id)?;
        let target = record.target.as_ref()?;
        if !matches!(target, Target::Session { session, .. } if *session == binding.session)
            || self.notification_session_index(target).is_none()
        {
            return None;
        }
        let run = self.session_control.runs.get(&binding.session)?;
        if run.runtime.identity() != binding.runtime || run.runtime.is_cancelled() {
            return None;
        }
        let approval = run.approvals.get(&binding.request)?;
        (!approval.is_user_input()).then_some((binding, run))
    }

    pub(super) fn notification_approval_state(&self, id: u64) -> Option<(bool, bool)> {
        let (binding, run) = self.live_notification_approval(id)?;
        Some((
            run.approvals.get(&binding.request)?.allow_once,
            run.approvals.is_submitted(&binding.request),
        ))
    }

    pub(super) fn decide_notification(
        &mut self,
        id: u64,
        allow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Revalidate at click time; a rendered button may outlive its request.
        let binding = self
            .live_notification_approval(id)
            .map(|(binding, _)| binding.clone());
        if let Some(binding) = binding {
            self.submit_approval(binding.session, &binding.request, allow, cx);
        }
        self.dismiss_read_toasts(window, cx);
        self.refresh_notifications(cx);
    }

    pub(in crate::app) fn finish_notification_approval(
        &mut self,
        session: u64,
        request: &str,
        outcome: ApprovalOutcome,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = self.session_control.runs.get(&session) else {
            return;
        };
        let runtime = run.runtime.identity();
        let key = format!("approval/{session}/{}/{runtime}/{request}", run.prefix);
        let ids: Vec<_> = self
            .notifications
            .approvals
            .iter()
            .filter_map(|(id, binding)| {
                (binding.session == session
                    && binding.runtime == runtime
                    && binding.request == request)
                    .then_some(*id)
            })
            .collect();
        for id in ids {
            self.notifications.approvals.remove(&id);
            self.notifications
                .center
                .resolve_approval(id, outcome, unix_now());
        }
        // Questions have no action binding. Resolve their key after tool outcomes
        // have been recorded, since resolve_approval requires an active record.
        self.notifications.center.resolve(&key, unix_now());
        self.refresh_notifications(cx);
    }

    pub(super) fn expire_notification_approvals(&mut self) {
        let stale: Vec<_> = self
            .notifications
            .approvals
            .keys()
            .copied()
            .filter(|id| self.live_notification_approval(*id).is_none())
            .collect();
        for id in stale {
            self.notifications.approvals.remove(&id);
            self.notifications
                .center
                .resolve_approval(id, ApprovalOutcome::Expired, unix_now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Scope, approval_category, scoped_message, scoped_summary};

    fn approval_message(request: &Approval) -> String {
        scoped_message(request, Scope::Unknown)
    }

    fn approval_summary(request: &Approval) -> (String, Option<String>) {
        let (effect, preview, _) = scoped_summary(request, Scope::Unknown);
        (effect, preview)
    }
    use crate::{
        notifications::ApprovalCategory,
        protocol::{Approval, ApprovalKind},
    };

    fn approval(input: serde_json::Value, detail: serde_json::Value) -> Approval {
        Approval {
            id: "ticket".into(),
            title: "等待审批".into(),
            detail: detail.to_string(),
            wire_id: serde_json::Value::Null,
            input,
            allow_once: true,
            kind: ApprovalKind::Command,
        }
    }

    #[test]
    fn approval_carries_native_codex_deletions_and_moves_into_the_card() {
        use crate::{
            domain::Provider,
            protocol::{Event, Protocol},
        };
        use serde_json::json;
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Codex, "repo".into(), "edit".into(), None);
        protocol.accept(json!({"method":"item/started","params":{"item":{"type":"fileChange","id":"files","changes":[
            {"path":"a.rs","kind":{"type":"update","move_path":"../outside.rs"},"diff":"x".repeat(900)},
            {"path":"removed.rs","kind":{"type":"delete"}}
        ]}}}));
        let step = protocol.accept(
            json!({"id":3,"method":"item/fileChange/requestApproval","params":{"itemId":"files"}}),
        );
        let Event::Approval(request) = &step.events[0] else {
            panic!()
        };
        let scope = super::scope::Targets::collect(
            request,
            &serde_json::from_str(&request.detail).unwrap(),
        )
        .check(&std::env::temp_dir());
        assert_eq!(scope, Scope::Outside);
        let (effect, preview, high) = scoped_summary(request, scope);
        assert!(high && effect.contains("删除"));
        let preview = preview.unwrap();
        assert!(preview.contains("removed.rs") && preview.contains("../outside.rs"));
        assert!(!preview.contains("xxxx"));
    }

    #[test]
    fn previews_surface_commands_and_affected_files_across_provider_shapes() {
        let _locale = crate::test_support::chinese();
        for (input, detail, expected) in [
            (
                serde_json::json!({"itemId":"tool"}),
                serde_json::json!({"toolInput":{"command":"cargo check"}}),
                "cargo check",
            ),
            (
                serde_json::json!({"command":"git status"}),
                serde_json::Value::Null,
                "git status",
            ),
            (
                serde_json::json!({"file_path":"src/main.rs","content":"large content"}),
                serde_json::Value::Null,
                "src/main.rs",
            ),
            (
                serde_json::Value::Null,
                serde_json::json!({"toolInput":{"changes":[{"path":"src/app.rs","kind":"update"}]}}),
                "src/app.rs",
            ),
            (
                serde_json::json!({"toolCall":{"rawInput":{"command":"cargo test"}}}),
                serde_json::Value::Null,
                "cargo test",
            ),
        ] {
            let preview = approval_message(&approval(input, detail));
            assert!(preview.starts_with("等待审批\n"));
            assert!(preview.contains(expected), "{preview}");
            assert!(!preview.contains("large content"));
        }
    }

    #[test]
    fn oversized_previews_are_bounded_and_direct_to_complete_details() {
        let _locale = crate::test_support::chinese();
        let request = approval(
            serde_json::json!({"command":"检查目录 ".repeat(200)}),
            serde_json::Value::Null,
        );
        let preview = approval_message(&request);
        assert!(preview.ends_with("…（完整请求请查看会话）"));
        assert!(preview.chars().count() < 520);
    }

    #[test]
    fn command_warnings_follow_executable_positions_and_survive_long_titles() {
        let _locale = crate::test_support::chinese();
        for (cmd, push, delete) in [
            ("git -C 'my repo' push origin main", true, false),
            ("git status && git push --force-with-lease", true, false),
            ("git rm old.txt", false, true),
            (
                "pwsh -Command \"Remove-Item -LiteralPath tmp; git push\"",
                true,
                true,
            ),
            ("echo 'git push; rm -rf test'", false, false),
            ("echo 'git push' # rm", false, false),
            ("git push-notes", false, false),
            ("git push 'unterminated", false, false),
        ] {
            let mut request = approval(
                serde_json::json!({"itemId":"command"}),
                serde_json::json!({"toolInput":{"command":cmd}}),
            );
            request.title = "提".repeat(550);
            let (effect, _) = approval_summary(&request);
            assert_eq!(effect.contains("Git 推送"), push, "{cmd}");
            assert_eq!(effect.contains("删除"), delete, "{cmd}");
            let notice = approval_message(&request);
            assert!(notice.contains(&effect) && notice.chars().count() <= 512);
        }
    }

    #[test]
    fn declared_tools_and_file_deletions_have_specific_effects() {
        let _locale = crate::test_support::chinese();
        let mut request = approval(
            serde_json::json!({"command":"git push"}),
            serde_json::json!({"tool_name":"Bash"}),
        );
        request.kind = ApprovalKind::ClaudeTool;
        assert!(approval_summary(&request).0.contains("Git 推送"));
        request.kind = ApprovalKind::McpTool;
        assert!(approval_summary(&request).0.contains("后果未知"));
        request.kind = ApprovalKind::ClaudeTool;
        request.input = serde_json::json!({"file_path":"src/main.rs"});
        for (tool, expected) in [
            ("Read", "读取"),
            ("Edit", "修改"),
            ("WebFetch", "网络"),
            ("my_Read", "未知"),
        ] {
            request.detail = serde_json::json!({"tool_name":tool}).to_string();
            assert!(approval_summary(&request).0.contains(expected));
        }
        request.kind = ApprovalKind::FileChange;
        request.detail = serde_json::json!({"toolInput":{"changes":[
            {"path":"one","kind":"update"},
            {"path":"two","kind":{"type":"delete"}}
        ]}})
        .to_string();
        request.input = serde_json::json!({"changes":[{"path":"one","kind":"update"}]});
        let (effect, _, high) = scoped_summary(&request, Scope::Inside);
        assert!(high && effect.contains("删除"));
        request.kind = ApprovalKind::OpenCodeTool;
        request.input = serde_json::json!({"toolCall":{"kind":"delete"}});
        assert!(approval_summary(&request).0.contains("删除"));
    }

    #[test]
    fn consequence_summary_uses_protocol_kind_and_keeps_tool_impact_unknown() {
        let _locale = crate::test_support::chinese();
        let mut request = approval(
            serde_json::json!({"command":"rm -rf important-data"}),
            serde_json::Value::Null,
        );
        let command = approval_message(&request);
        assert!(command.contains("执行审批请求中的命令"), "{command}");

        request.kind = ApprovalKind::FileChange;
        let file_change = approval_message(&request);
        assert!(
            file_change.contains("修改审批请求中的文件"),
            "{file_change}"
        );

        request.kind = ApprovalKind::Permissions;
        let permission = approval_message(&request);
        assert!(permission.contains("扩大本轮权限"), "{permission}");

        request.kind = ApprovalKind::Command;
        request.input["networkApprovalContext"] = serde_json::json!({"host":"example.com"});
        assert_eq!(
            approval_category(&request),
            Some(ApprovalCategory::NetworkAccess)
        );
        let network = approval_message(&request);
        assert!(network.contains("请求网络访问"), "{network}");
        assert!(
            network.contains("高风险") && network.contains("删除"),
            "{network}"
        );
        let mut fetch = request.clone();
        fetch.input["command"] = serde_json::json!("cargo fetch");
        let network = approval_message(&fetch);
        assert!(network.contains("请求网络访问") && !network.contains("高风险"));

        request.input["networkApprovalContext"] = serde_json::Value::Null;
        assert_eq!(approval_category(&request), Some(ApprovalCategory::Command));
        let command = approval_message(&request);
        assert!(command.contains("执行审批请求中的命令"), "{command}");

        request.kind = ApprovalKind::McpTool;
        let tool = approval_message(&request);
        assert!(tool.contains("后果未知"), "{tool}");
        assert!(tool.contains("rm -rf important-data"), "{tool}");
    }
}
