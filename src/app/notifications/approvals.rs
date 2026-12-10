//! Live approval capabilities are separate from persisted navigation/history.
use super::*;
use crate::{
    notifications::{ApprovalCategory, ApprovalOutcome},
    protocol::{Approval, ApprovalKind},
};

#[derive(Clone)]
pub(super) struct ApprovalBinding {
    session: u64,
    runtime: String,
    request: String,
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

/// Prefer the command or affected paths to protocol IDs. Keep history bounded
/// and leave the complete request in the conversation's approval details.
pub(in crate::app) fn approval_message(approval: &Approval) -> String {
    const MAX_MESSAGE_CHARS: usize = 512;
    let consequence = conduit::i18n::text_static(match approval_category(approval) {
        Some(ApprovalCategory::Command) => "notifications.approvals.consequence_command",
        Some(ApprovalCategory::NetworkAccess) => {
            "notifications.approvals.consequence_network_access"
        }
        Some(ApprovalCategory::FileChange) => "notifications.approvals.consequence_file_change",
        Some(ApprovalCategory::PermissionExpansion) => {
            "notifications.approvals.consequence_permission_expansion"
        }
        Some(ApprovalCategory::Tool) | None => "notifications.approvals.consequence_unknown_tool",
    });
    let prefix = format!("{}\n{consequence}", approval.title);
    let Some(preview) = approval_preview(approval) else {
        return prefix.chars().take(MAX_MESSAGE_CHARS).collect();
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

pub(in crate::app) fn approval_preview(approval: &Approval) -> Option<String> {
    let details: serde_json::Value = serde_json::from_str(&approval.detail).unwrap_or_default();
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
    let summary = command
        .or(path)
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string())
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
        return None;
    }
    let mut preview: String = summary.chars().take(480).collect();
    if preview.len() < summary.len() {
        preview.push_str(conduit::i18n::text_static(
            "notifications.approvals.view_the_session_for_the_full_request",
        ));
    }
    Some(preview)
}

impl ConduitApp {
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
                approval_message(approval)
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
            self.notifications.approvals.insert(
                id,
                ApprovalBinding {
                    session,
                    runtime,
                    request: approval.id.clone(),
                },
            );
            self.refresh_notifications(cx);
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
    use super::{approval_category, approval_message};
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
