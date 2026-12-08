//! A bounded, editable handoff assembled from recorded facts, without model calls or I/O.
use super::{MAX_CONTEXT_BYTES, WorkItem, error};
use crate::domain::{ChatItem, ItemKind, SessionRecord};
use serde_json::Value;
use std::path::Path;

const RESERVE: usize = 2048;
const MAX_TOOL_JSON: usize = 64 * 1024;
const MAX_TOOL_BLOCK: usize = 8 * 1024;
const MAX_TOOL_CONTEXT: usize = 24 * 1024;
const MAX_TOOLS: usize = 48;

fn label(key: &str) -> String {
    conduit::i18n::text(key)
}

fn formatted(key: &str, params: &[(&str, String)]) -> String {
    conduit::i18n::format(key, params)
}

fn quote(text: &str) -> String {
    // Quote every line, including blank lines, so source text remains visibly attributed.
    text.split('\n').map(|line| format!("> {line}\n")).collect()
}

fn scalar(text: &str) -> String {
    // IDs and paths cannot introduce extra Markdown sections or source lines.
    serde_json::to_string(text).unwrap_or_default()
}

fn section(key: &str) -> String {
    format!("\n\n## {}\n\n", label(key))
}

fn source(index: usize, item: &ChatItem) -> String {
    formatted(
        "workflow.handoff_source",
        &[
            ("index", (index + 1).to_string()),
            ("key", scalar(&item.key)),
            (
                "time",
                if item.created_at == 0 {
                    label("workflow.handoff_unknown")
                } else {
                    item.created_at.to_string()
                },
            ),
        ],
    )
}

fn message(index: usize, item: &ChatItem) -> String {
    format!("\n### {}\n\n{}", source(index, item), quote(&item.text))
}

fn required(output: &mut String, text: &str) -> Result<(), String> {
    if output.len().saturating_add(text.len()) > MAX_CONTEXT_BYTES - RESERVE {
        return Err(error("workflow.handoff_required_limit"));
    }
    output.push_str(text);
    Ok(())
}

/// Keep all selected user text and current task requirements intact. Optional
/// evidence and assistant history are bounded separately and report omissions.
pub fn handoff(
    workspace: &Path,
    session: &SessionRecord,
    through: usize,
    tasks: &[WorkItem],
) -> Result<String, String> {
    if !session.transcript.loaded || through >= session.messages.len() {
        return Err(error("workflow.transcript_unavailable"));
    }
    let messages = &session.messages[..=through];
    let mut output = String::new();
    required(
        &mut output,
        &formatted(
            "workflow.handoff_intro",
            &[
                ("workspace", scalar(&workspace.display().to_string())),
                ("title", scalar(&session.title)),
                ("id", session.id.to_string()),
                ("engine", session.provider.label().into()),
                ("through", (through + 1).to_string()),
            ],
        ),
    )?;
    required(&mut output, &section("workflow.handoff_requests"))?;
    for (index, item) in messages.iter().enumerate() {
        if item.kind == ItemKind::User {
            // Check before formatting so a huge imported message cannot cause a huge clone.
            if item.text.len() > MAX_CONTEXT_BYTES {
                return Err(error("workflow.handoff_required_limit"));
            }
            required(&mut output, &message(index, item))?;
        }
    }

    required(&mut output, &section("workflow.handoff_tasks"))?;
    if through + 1 == session.messages.len() {
        current_tasks(&mut output, workspace, session, tasks)?;
    } else {
        // Task/plan snapshots are mutable and have no per-message historical version.
        required(&mut output, &label("workflow.handoff_historical_tasks"))?;
    }

    required(&mut output, &section("workflow.handoff_evidence"))?;
    required(&mut output, &label("workflow.handoff_evidence_hint"))?;
    let history_header = section("workflow.handoff_history");
    let history_hint = label("workflow.handoff_history_hint");
    let mut remaining = (MAX_CONTEXT_BYTES - RESERVE)
        .saturating_sub(output.len() + history_header.len() + history_hint.len());
    let mut evidence = Vec::new();
    let mut evidence_bytes = 0;
    let mut tool_count = 0;
    let mut omitted_tools = 0;
    for (index, item) in messages.iter().enumerate().rev() {
        if !matches!(item.kind, ItemKind::Tool | ItemKind::Error) {
            continue;
        }
        tool_count += 1;
        let block = (tool_count <= MAX_TOOLS)
            .then(|| tool_evidence(index, item))
            .flatten();
        if let Some(block) = block
            && block.len() <= remaining
            && evidence_bytes + block.len() <= MAX_TOOL_CONTEXT
        {
            remaining -= block.len();
            evidence_bytes += block.len();
            evidence.push(block);
        } else {
            omitted_tools += 1;
        }
    }
    if evidence.is_empty() {
        required(
            &mut output,
            &format!("\n{}", label("workflow.handoff_no_evidence")),
        )?;
    } else {
        for block in evidence.into_iter().rev() {
            required(&mut output, &block)?;
        }
    }
    required(&mut output, &history_header)?;
    required(&mut output, &history_hint)?;
    let mut history = Vec::new();
    let mut omitted = 0;
    let mut remaining = (MAX_CONTEXT_BYTES - RESERVE).saturating_sub(output.len());
    for (index, item) in messages.iter().enumerate().rev() {
        if item.kind != ItemKind::Assistant || item.text.is_empty() {
            continue;
        }
        if item.text.len() > remaining {
            omitted += 1;
            continue;
        }
        let block = message(index, item);
        if block.len() > remaining {
            omitted += 1;
            continue;
        }
        remaining -= block.len();
        history.push(block);
    }
    for block in history.into_iter().rev() {
        output.push_str(&block);
    }
    if omitted > 0 {
        output.push_str(&formatted(
            "workflow.context_omitted",
            &[("count", omitted.to_string())],
        ));
    }
    if omitted_tools > 0 {
        output.push_str(&formatted(
            "workflow.handoff_tools_omitted",
            &[("count", omitted_tools.to_string())],
        ));
    }
    if output.len() > MAX_CONTEXT_BYTES {
        return Err(error("workflow.context_limit"));
    }
    Ok(output)
}

fn current_tasks(
    output: &mut String,
    workspace: &Path,
    session: &SessionRecord,
    tasks: &[WorkItem],
) -> Result<(), String> {
    required(output, &label("workflow.handoff_tasks_hint"))?;
    let mut found = false;
    for task in tasks.iter().filter(|task| {
        task.workspace == workspace && task.sessions.contains(&session.id) && !task.archived
    }) {
        found = true;
        required(
            output,
            &format!(
                "\n\n### {}\n\n",
                formatted(
                    "workflow.handoff_task_source",
                    &[
                        ("id", task.id.to_string()),
                        ("revision", task.acceptance_revision.to_string()),
                        ("status", task.status.label().into()),
                    ],
                ),
            ),
        )?;
        required(output, &quote(&task.title))?;
        required(output, &quote(&task.goal))?;
        if let Some(branch) = &task.branch {
            required(
                output,
                &format!(
                    "\n{}\n",
                    formatted("workflow.handoff_branch", &[("branch", scalar(branch))])
                ),
            )?;
        }
        for criterion in &task.criteria {
            required(
                output,
                &format!(
                    "\n- [{}] #{}\n{}",
                    if criterion.done { "x" } else { " " },
                    criterion.id,
                    quote(&criterion.text),
                ),
            )?;
        }
    }
    if !found {
        required(output, &format!("\n{}", label("workflow.handoff_no_tasks")))?;
    }
    required(output, &section("workflow.handoff_plan"))?;
    if let Some(steps) = session
        .task_list
        .as_ref()
        .and_then(|plan| plan.visible(session))
        .filter(|steps| !steps.is_empty())
    {
        for step in steps {
            let status = match step.status {
                crate::task_list::Status::Pending => "workflow.handoff_pending",
                crate::task_list::Status::InProgress => "workflow.handoff_in_progress",
                crate::task_list::Status::Completed => "workflow.handoff_completed",
            };
            required(
                output,
                &format!(
                    "\n- {} · {}\n{}",
                    scalar(&step.id),
                    label(status),
                    quote(&step.text)
                ),
            )?;
            if !step.description.is_empty() {
                required(output, &quote(&step.description))?;
            }
            if !step.blocked_by.is_empty() {
                required(
                    output,
                    &format!(
                        "\n{}\n",
                        formatted(
                            "workflow.handoff_blocked_by",
                            &[(
                                "ids",
                                serde_json::to_string(&step.blocked_by).unwrap_or_default()
                            )]
                        )
                    ),
                )?;
            }
        }
        return Ok(());
    }
    required(output, &label("workflow.handoff_no_plan"))
}

fn json(text: &str) -> Option<Value> {
    (text.len() <= MAX_TOOL_JSON)
        .then(|| serde_json::from_str(text).ok())
        .flatten()
}

fn tool_evidence(index: usize, item: &ChatItem) -> Option<String> {
    let mut body = String::new();
    if item.kind == ItemKind::Error {
        if item.text.len() > MAX_TOOL_BLOCK / 2 {
            return None;
        }
        body = quote(&item.text);
    } else {
        let input = json(&item.input)?;
        // Opaque MCP arguments and results are not local execution evidence.
        if input.get("server").is_some()
            || input.get("tool").is_some()
            || item.text.trim().starts_with("mcp__")
        {
            return None;
        }
        if let Some(command) = input
            .get("command")
            .or_else(|| input.get("cmd"))
            .and_then(Value::as_str)
            .filter(|command| !command.trim().is_empty())
        {
            if command.len() > MAX_TOOL_BLOCK / 2 {
                return None;
            }
            body.push_str(&quote(command));
            let result = json(&item.detail);
            let exit = result
                .as_ref()
                .and_then(|v| v.get("exitCode").or_else(|| v.get("exit_code")))
                .and_then(Value::as_i64);
            body.push_str(&formatted(
                "workflow.handoff_exit",
                &[(
                    "code",
                    exit.map_or_else(
                        || label("workflow.handoff_unknown"),
                        |code| code.to_string(),
                    ),
                )],
            ));
            let cwd = input
                .get("cwd")
                .or_else(|| input.get("workdir"))
                .and_then(Value::as_str)
                .filter(|cwd| !cwd.trim().is_empty());
            body.push_str(&format!(
                "\n{}",
                formatted(
                    "workflow.handoff_cwd",
                    &[(
                        "cwd",
                        cwd.map_or_else(|| label("workflow.handoff_unknown"), scalar)
                    )]
                )
            ));
        } else {
            // Only explicit edit inputs; never copy file bodies or infer writes from Git state.
            let edit = matches!(
                item.text.trim(),
                "Edit"
                    | "Write"
                    | "MultiEdit"
                    | "NotebookEdit"
                    | "apply_patch"
                    | "修改文件"
                    | "编辑文件"
                    | "fileChange"
                    | "FileChange"
                    | "file_change"
            );
            if !edit {
                return None;
            }
            let files = input
                .as_array()
                .map(Vec::as_slice)
                .or_else(|| {
                    input
                        .get("changes")
                        .and_then(Value::as_array)
                        .map(Vec::as_slice)
                })
                .unwrap_or_else(|| std::slice::from_ref(&input));
            for file in files {
                let path = file
                    .get("file_path")
                    .or_else(|| file.get("path"))
                    .or_else(|| file.get("notebook_path"))
                    .and_then(Value::as_str);
                if let Some(path) = path {
                    body.push_str(&format!(
                        "\n{}",
                        formatted("workflow.handoff_file", &[("path", scalar(path))])
                    ));
                    if body.len() > MAX_TOOL_BLOCK / 2 {
                        return None;
                    }
                }
            }
            if body.is_empty() {
                return None;
            }
        }
    }
    let status = if item.kind == ItemKind::Error {
        label("workflow.handoff_error")
    } else if item.status.is_empty() {
        label("workflow.handoff_unknown")
    } else {
        scalar(item.status.label())
    };
    let block = format!(
        "\n\n### {}\n\n{}\n{}",
        source(index, item),
        formatted("workflow.handoff_tool_status", &[("status", status)]),
        body
    );
    (block.len() <= MAX_TOOL_BLOCK).then_some(block)
}

#[cfg(test)]
mod tests;
