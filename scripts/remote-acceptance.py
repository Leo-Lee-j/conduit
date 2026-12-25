#!/usr/bin/env python3
"""Run isolated local remote-control acceptance and retain auditable evidence."""

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import signal
import subprocess
import sys
import time
import uuid


ROOT = Path(__file__).resolve().parent.parent
HELPER = "remote::tailscale::tests::command_test_child"
# These are coverage gates, not the complete selection. Every discovered test in
# app::remote and remote runs, so newly added cases are picked up automatically.
REQUIRED = {
    "workspace_scope": [
        "remote::scope::tests::workspace_scope_rejects_malformed_and_duplicate_ids_and_never_expands_selection",
        "remote::access::tests::workspace_scope_migrates_legacy_and_rejects_missing_or_invalid_current_grants",
        "remote::server::tests::workspace_scope::workspace_pairing_scope_invalidates_tickets_and_survives_restart_without_expansion",
        "remote::server::tests::workspace_scope::paired_device_scope_updates_with_compare_and_swap_and_persists",
        "remote::server::tests::workspace_scope::device_scope_save_failure_stops_host_and_clears_saved_grants",
        "remote::server::tests::workspace_scope::workspace_scope_cannot_be_overridden_by_pairing_input_or_empty_selection",
        "remote::server::tests::workspace_scope::workspace_scope_sse_checks_target_and_filters_live_messages_and_revocation",
        "app::remote::scope::tests::workspace_scope_filters_pagination_notifications_and_every_session_projection",
        "app::remote::scope::tests::workspace_scope_bridge_blocks_cross_workspace_reads_and_writes_for_both_credentials",
        "app::remote::pairing::scope::tests::workspace_scope_picker_binds_links_before_start_and_rejects_stale_clicks",
    ],
    "execution_permissions": [
        "remote::client::permissions::tests::execution_permission_snapshots_reject_invalid_and_inconsistent_policies",
        "remote::client::permissions::tests::execution_permission_commands_require_control_and_preserve_action_identity",
        "remote::server::tests::execution_permissions::execution_permission_http_reads_and_retries_keep_one_saved_operation",
        "remote::server::tests::execution_permissions::execution_permission_http_rejects_invalid_values_and_conflicting_retries",
        "app::remote::permissions::tests::execution_permission_saves_target_and_blocks_turns_until_confirmed",
        "app::remote::permissions::tests::execution_permission_rejects_busy_external_archived_and_confined_sessions",
        "app::remote::permissions::tests::execution_permission_failure_rolls_back_and_preserves_newer_desktop_choice",
        "app::remote::desktop::reader::permissions::tests::execution_permission_editor_guards_stale_state_and_preserves_failed_drafts",
        "app::remote::desktop::reader::permissions::tests::execution_permission_controls_click_and_save_at_compact_window_size",
    ],
    "remote_settings": [
        "remote::settings::tests::preference_patch_is_nonempty_typed_and_rejects_unknown_fields",
        "remote::access::tests::legacy_grants_migrate_but_missing_or_invalid_current_permissions_are_rejected",
        "remote::server::tests::permissions::configuration_grant_is_independent_of_control_and_revocation_cancels_queued_preferences",
        "app::remote::settings_tests::remote_settings_wait_for_the_desktop_save_receipt",
        "app::remote::settings_tests::failed_remote_settings_save_rolls_back_without_overwriting_a_later_choice",
    ],
    "reasoning_settings": [
        "remote::client::models::tests::reasoning_catalog_preserves_defaults_and_rejects_partial_or_invalid_capabilities",
        "remote::client::commands::model_tests::reasoning_commands_use_exact_levels_and_reject_unadvertised_or_read_only_changes",
        "remote::server::tests::native_models::reasoning_http_rejects_unknown_levels_and_conflicting_retries",
        "app::remote::reasoning_tests::reasoning_uses_host_capabilities_and_saves_only_the_target_session",
        "app::remote::reasoning_tests::reasoning_failure_rolls_back_and_preserves_later_desktop_effort",
        "app::remote::reasoning_tests::reasoning_resolves_service_defaults_aliases_and_unknown_models",
        "app::remote::desktop::reader::models::tests::reasoning_edits_validate_capabilities_and_preserve_selection_on_failure",
    ],
    "pairing_permissions": [
        "remote::server::tests::pairing::pairing_permissions_invalidate_old_links_and_cannot_be_escalated_by_clients",
        "remote::server::tests::pairing::initial_read_only_pairing_persists_and_failed_save_creates_no_grant",
        "app::remote::pairing::tests::pairing_permission_choice_precedes_start_and_invalidates_visible_and_copied_links",
    ],
    "device_permissions": [
        "remote::access::tests::legacy_grants_migrate_but_missing_or_invalid_current_permissions_are_rejected",
        "remote::server::tests::permissions::device_permissions_block_all_writes_preserve_reads_streams_and_cancel_queued_commands",
        "remote::server::tests::permissions::device_permissions_persist_and_failed_save_stops_access",
        "app::remote::devices::tests::host_device_permission_clicks_isolate_devices_and_reject_stale_actions",
        "app::remote::desktop::reader::controls::tests::read_only_remote_controls_preserve_drafts_and_questions_until_control_restored",
    ],
    "pairing_qr": [
        "remote::server::tests::pairing::pairing_links_share_deadline_refresh_invalidates_and_success_consumes",
        "remote::server::tests::pairing::pairing_expiry_never_renews_by_observation_or_accepts_an_expired_code",
        "app::remote::pairing::tests::pairing_qr_decodes_exact_url_with_quiet_zone_at_common_display_scales",
        "app::remote::pairing::tests::pairing_qr_clicks_share_refresh_hide_consume_and_reject_stale_hosts",
    ],
    "lan_discovery": [
        "remote::discovery::tests::probe_returns_only_bounded_lan_connection_information",
        "remote::discovery::tests::discovery_rejects_invalid_probes_sources_and_responses",
    ],
    "pairing": [
        "remote::server::tests::native_pairing_coexists_with_browser_and_only_revokes_its_own_device",
        "remote::server::tests::tailscale_pairing_survives_restart_until_revoked",
        "remote::host_store::tests::profiles_roundtrip_with_protected_credentials_and_corruption_is_preserved",
    ],
    "history_and_navigation": [
        "remote::server::tests::native_client_reads_all_pages_and_history_without_local_session_state",
        "app::remote::desktop::tests::remote_sidebar_opens_scoped_session_without_touching_local_selection_or_draft",
    ],
    "host_device_management": [
        "remote::server::tests::devices::host_revokes_one_device_and_rejects_its_stream_pending_read_and_queued_write",
        "remote::server::tests::devices::host_device_revocation_persists_without_revoking_same_named_peer",
        "remote::server::tests::devices::device_list_hides_expired_pairings_and_stopped_hosts",
        "remote::server::tests::devices::device_revocation_save_failure_stops_host_and_clears_saved_grants",
        "remote::server::tests::devices::device_revocation_reports_failure_to_clear_saved_grants",
        "app::remote::devices::tests::host_device_panel_refreshes_and_revokes_only_clicked_pairing",
        "app::remote::devices::tests::host_device_workspace_scope_edit_updates_existing_pairing",
    ],
    "session_management": [
        "remote::client::commands::management_tests::create_receipts_require_saved_session_and_exact_workspace_engine",
        "remote::server::tests::session_management::native_create_and_metadata_recover_original_receipts_without_repeating_writes",
        "remote::server::tests::session_management::archived_pagination_keeps_filter_and_rejects_cross_workspace_results",
        "app::remote::desktop::reader::management::tests::metadata_edits_bind_version_and_preserve_chat_drafts_and_approvals",
        "app::remote::desktop::workspace::tests::creation_is_workspace_scoped_and_pending_request_survives_closing",
        "app::remote::desktop::workspace::tests::workspace_row_opens_remote_reader_without_stacking_dialogs_or_touching_local_draft",
    ],
    "native_models": [
        "remote::client::models::tests::model_catalog_rejects_wrong_identity_duplicate_choices_and_malformed_selections",
        "remote::client::commands::model_tests::model_command_binds_selection_version_and_saved_receipt",
        "remote::server::tests::native_models::native_models_fetch_validate_and_recover_patch_without_duplicate_execution",
        "app::remote::desktop::reader::models::tests::model_edits_reject_stale_catalog_epoch_and_busy_state_and_preserve_drafts",
        "app::remote::desktop::reader::models::tests::native_model_picker_clicks_select_and_save_without_changing_local_session",
        "app::remote::coverage::remote_models_validate_version_catalog_and_busy_state_and_save_to_target",
        "app::remote::coverage::remote_model_save_failure_rolls_back_without_overwriting_later_desktop_choice",
    ],
    "stream_and_recovery": [
        "remote::server::tests::native_commands::native_sse_auth_refresh_live_reconnect_and_revocation",
        "app::remote::desktop::reader::realtime::tests::stream_epoch_disconnect_and_close_invalidate_controls_without_losing_draft",
        "app::remote::desktop::reader::realtime::tests::newer_stream_text_survives_slow_snapshots_but_later_snapshots_are_authoritative",
    ],
    "send_stop_and_receipts": [
        "remote::server::tests::native_commands::native_send_recovers_original_receipt_without_duplicate_execution",
        "remote::server::tests::native_commands::native_lost_post_response_queries_the_original_operation",
        "remote::server::tests::native_commands::native_missing_receipt_retries_same_request_but_old_epoch_or_expiry_requires_review",
        "app::remote::tests::web_control_preserves_desktop_draft_and_rejects_old_run",
        "app::remote::desktop::reader::controls::tests::remote_receipts_preserve_edits_failures_and_only_clear_confirmed_original_draft",
    ],
    "approvals_and_answers": [
        "remote::server::tests::native_commands::native_approvals_encode_ticket_ids_and_preserve_exact_answers_and_failed_receipts",
        "app::remote::tests::web_control_answers_only_the_current_run_first_question",
        "app::remote::tests::web_control_decisions_are_single_use_and_bound_to_the_active_run",
        "app::remote::messages::tests::secret_question_payload_and_answer_records_are_withheld",
    ],
    "tools_and_diff": [
        "app::remote::desktop::reader::tools::tests::native_tool_card_expands_refreshes_and_collapses_without_changing_drafts",
        "remote::server::tests::diffs::diff_route_authenticates_binds_epoch_and_encodes_message_identity",
        "remote::server::tests::diffs::diff_client_rejects_mismatched_identity_and_revocation_during_read",
        "app::remote::diffs::tests::background_diff_read_rechecks_snapshot_and_releases_its_worker_slot",
        "app::remote::desktop::reader::diffs::tests::diff_file_switch_close_and_stale_responses_preserve_both_drafts",
    ],
    "notifications": [
        "remote::notices::tests::short_turns_report_explicit_outcomes_once_and_initial_history_stays_silent",
        "app::remote::desktop::notifications::tests::remote_notification_opens_only_its_host_session_and_preserves_local_draft",
    ],
    "tailscale_setup_simulation": [
        "remote::tailscale::tests::setup_reuses_existing_proxy_and_never_mutates_conflicting_services",
        "remote::tailscale::tests::command_wait_can_be_cancelled_or_timed_out",
    ],
}
PENDING = [
    ("phone_qr_scan", "Phone camera: scan visible QR code, pair, refresh/expire and verify old code rejection"),
    ("two_machine_lan", "Two computers: LAN routing, firewall and native pairing"),
    ("two_machine_tailscale", "Two computers: real Tailscale login, Serve HTTPS and reconnect"),
    ("real_cli", "Real CLI send, stop, approval, answer and persisted result"),
    ("native_windows", "Two visible native windows: rendering, selection, scrolling and focus"),
    ("system_notifications", "OS toast delivery and navigation with the controller in background"),
]


def sha256(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def git(*args):
    return subprocess.check_output(
        ["git", *args], cwd=ROOT, timeout=30, **hidden_process()
    ).decode("utf-8", errors="replace").strip()


def hidden_process():
    return {"creationflags": subprocess.CREATE_NO_WINDOW} if os.name == "nt" else {}


def source_snapshot():
    paths = git(
        "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--",
        "src", "crates", "vendor", "assets", "locales", "web/remote", ".cargo", "Cargo.toml",
        "Cargo.lock", "build.rs", "rust-toolchain", "rust-toolchain.toml",
    ).split("\0")
    return {
        "scope": "Git tracked and nonignored build inputs; external dependency cache excluded",
        "head": git("rev-parse", "HEAD"),
        "status": git("status", "--short"),
        "files": {name: sha256(ROOT / name) if (ROOT / name).is_file() else None
                  for name in sorted(set(paths)) if name},
    }


def stop_process(process):
    if process.poll() is not None:
        return
    if os.name == "nt":
        # Only the process launched by this run and its children, never an image
        # name shared with a user's application or another Cargo invocation.
        subprocess.run(
            ["taskkill", "/PID", str(process.pid), "/T", "/F"],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15,
            **hidden_process(),
        )
    else:
        os.killpg(process.pid, signal.SIGKILL)
    if process.poll() is None:
        process.kill()
    process.wait(timeout=15)


def run_process(command, log, env, timeout):
    """No shell; inherited stdin cannot turn a test failure into a prompt."""
    started = time.monotonic()
    with log.open("wb") as output:
        process = subprocess.Popen(
            [str(arg) for arg in command], cwd=ROOT, env=env,
            stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT,
            start_new_session=os.name != "nt", **hidden_process(),
        )
        try:
            while True:
                remaining = timeout - (time.monotonic() - started)
                if remaining <= 0:
                    raise TimeoutError(f"Timed out after {timeout}s; see {log.name}")
                try:
                    return process.wait(timeout=min(15, remaining))
                except subprocess.TimeoutExpired:
                    print(f"Waiting: {log.name} ({int(time.monotonic() - started)}s)", flush=True)
        finally:
            stop_process(process)


def built_binary(output):
    paths = set()
    for line in output.splitlines():
        try:
            item = json.loads(line)
        except ValueError:
            continue
        if not isinstance(item, dict):
            continue
        if (item.get("reason") == "compiler-artifact"
                and item.get("target", {}).get("name") == "conduit"
                and "bin" in item.get("target", {}).get("kind", [])
                and item.get("profile", {}).get("test")
                and item.get("executable")):
            paths.add(item["executable"])
    if len(paths) != 1:
        raise ValueError("Cargo must report exactly one conduit test executable")
    return Path(paths.pop()).resolve(strict=True)


def discover(output):
    names = re.findall(r"^((?:app::remote::|remote::)\S+): test$", output, re.MULTILINE)
    if len(names) != len(set(names)):
        raise ValueError("Duplicate test names in discovery")
    required = {name for group in REQUIRED.values() for name in group} | {HELPER}
    missing = sorted(required - set(names))
    if missing:
        raise ValueError("Missing required tests (build with --features ui-tests): " + ", ".join(missing))
    return sorted(names)


def evaluate(output, names, exit_code):
    results = {}
    errors = []
    for name, state in re.findall(r"^test (\S+) \.\.\. (ok|FAILED|ignored)(?:[^\r\n]*)$", output, re.MULTILINE):
        if name in results:
            errors.append(f"Duplicate result: {name}")
        results[name] = state
    if set(results) != set(names):
        errors.append("Test results do not match discovery (missing or unexpected cases)")
    counts = {state: sum(value == state for value in results.values())
              for state in ("ok", "FAILED", "ignored")}
    summaries = re.findall(
        r"^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;", output, re.MULTILINE
    )
    if (len(summaries) != 1 or summaries[0][0] != "ok"
            or tuple(map(int, summaries[0][1:])) != tuple(counts.values())):
        errors.append("Missing, failed or inconsistent libtest summary")
    if exit_code != 0:
        errors.append(f"Test process exited with {exit_code}")
    for name, state in results.items():
        expected = "ignored" if name == HELPER else "ok"
        if state != expected:
            errors.append(f"{name}: {state} (expected {expected})")
    return results, errors


def write_reports(directory, report):
    (directory / "report.json").write_text(
        json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    results = report.get("tests", {})
    lines = [
        "# Local remote-control acceptance", "",
        f"Local status: **{report['status']}**", "",
        "Scope: synthetic fixtures, loopback HTTP/SSE, protocol and GPUI test contexts.",
        "This is not two-computer, visible-window or real-CLI acceptance.", "",
        f"Binary provenance: {report['provenance']}", "",
        f"Passed: {sum(x == 'ok' for x in results.values())}; "
        f"failed: {sum(x == 'FAILED' for x in results.values())}; "
        f"ignored subprocess helper: {sum(x == 'ignored' for x in results.values())}.", "",
        "## Required coverage", "", "| Area | Result |", "| --- | --- |",
    ]
    for group, cases in REQUIRED.items():
        state = "passed" if all(results.get(case) == "ok" for case in cases) else "not passed"
        lines.append(f"| {group} | {state} |")
    lines += ["", "## Pending manual acceptance", ""]
    lines += [f"- [ ] {description}" for _, description in PENDING]
    if report.get("errors"):
        lines += ["", "## Errors", "", "```text", *report["errors"], "```"]
    lines += ["", "Full per-case results, binary SHA-256 and source context: `report.json`.",
              "Process output: `build.log` (when built), `discovery.log`, `tests.log`.", ""]
    (directory / "report.md").write_text("\n".join(lines), encoding="utf-8")


def positive(value):
    number = int(value)
    if number <= 0:
        raise argparse.ArgumentTypeError("must be greater than zero")
    return number


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-binary", type=Path, help="Reuse a trusted Rust test executable; source correspondence is unverified")
    parser.add_argument("--build-timeout", type=positive, default=1800, metavar="SECONDS")
    parser.add_argument("--test-timeout", type=positive, default=180, metavar="SECONDS")
    args = parser.parse_args(argv)
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    directory = ROOT / "target" / "remote-acceptance" / f"{stamp}-{uuid.uuid4().hex[:8]}"
    data = directory / "data"
    data.mkdir(parents=True)
    env = os.environ.copy()
    env["CONDUIT_DATA_DIR"] = str(data)
    env["RUST_TEST_NOCAPTURE"] = "0"
    report = {
        "schema": 1, "started_at": stamp, "status": "failed", "scope": "local_only",
        "platform": platform.platform(), "data_dir": str(data),
        "provenance": "prebuilt; source correspondence unverified" if args.test_binary else "build not yet verified",
        "manual": [{"id": key, "status": "pending", "description": description} for key, description in PENDING],
        "errors": [],
    }
    print(f"Artifacts: {directory}", flush=True)
    started = time.monotonic()
    try:
        report["source_before"] = source_snapshot()
        if args.test_binary:
            binary = args.test_binary.resolve(strict=True)
        else:
            command = ["cargo", "test", "--locked", "--features", "ui-tests", "--bin", "conduit",
                       "--no-run", "--message-format=json"]
            report["build_command"] = command
            print("Building remote + ui-tests using the repository's Cargo profile...", flush=True)
            if run_process(command, directory / "build.log", env, args.build_timeout) != 0:
                raise RuntimeError("Build failed; see build.log")
            binary = built_binary((directory / "build.log").read_text(encoding="utf-8", errors="replace"))
            report["source_after_build"] = source_snapshot()
            if report["source_before"]["files"] != report["source_after_build"]["files"]:
                raise RuntimeError("Build inputs changed during compilation; rerun with stable sources")
            report["provenance"] = "built by this run; recorded build inputs stable during compilation"
        report["binary"] = {"path": str(binary), "sha256": sha256(binary)}
        if run_process([binary, "--list", "--format", "pretty"], directory / "discovery.log", env, 30) != 0:
            raise RuntimeError("Test discovery failed; see discovery.log")
        names = discover((directory / "discovery.log").read_text(encoding="utf-8", errors="replace"))
        report["discovered"] = names
        # Exact names exclude unrelated review::remote tests and run every
        # remote test once. No ignored test is force-enabled.
        command = [str(binary), "--exact", *names, "--test-threads=1", "--color=never", "--format=pretty"]
        if os.name == "nt" and len(subprocess.list2cmdline(command)) > 30000:
            raise RuntimeError("Test selection exceeds Windows command-line limit; split the acceptance suite")
        report["test_command"] = command
        print(f"Running {len(names)} discovered cases in isolated data...", flush=True)
        exit_code = run_process(command, directory / "tests.log", env, args.test_timeout)
        report["test_exit_code"] = exit_code
        report["tests"], errors = evaluate(
            (directory / "tests.log").read_text(encoding="utf-8", errors="replace"), names, exit_code
        )
        report["errors"].extend(errors)
        if sha256(binary) != report["binary"]["sha256"]:
            report["errors"].append("Test executable changed during acceptance")
        report["source_after_tests"] = source_snapshot()
        if not args.test_binary and report["source_before"]["files"] != report["source_after_tests"]["files"]:
            report["errors"].append("Build inputs changed during acceptance; results do not validate current sources")
        if not report["errors"]:
            report["status"] = "passed"
    except (Exception, KeyboardInterrupt) as error:
        report["errors"].append(str(error) or type(error).__name__)
    finally:
        report["duration_seconds"] = round(time.monotonic() - started, 2)
        write_reports(directory, report)
    print(f"Local acceptance: {report['status']}. Report: {directory / 'report.md'}", flush=True)
    for error in report["errors"]:
        print(error, file=sys.stderr)
    return 0 if report["status"] == "passed" else 1


if __name__ == "__main__":
    sys.exit(main())
