"""Capture how Claude CLI continues a turn after a background task finishes (local model stub, no paid API).

Records stdout frame order/timing with stdin kept open, with and without --replay-user-messages,
to find the first observable signal of a CLI-initiated continuation turn.
"""
import argparse
import json
import os
import queue
import shutil
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


def run(binary, root, replay, sleep_seconds, timeout, tools, shell_tool, respond_delay=0.0):
    root.mkdir(parents=True, exist_ok=True)
    workspace = root / 'workspace'
    workspace.mkdir(exist_ok=True)
    start = time.monotonic()
    requests = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            payload = json.loads(self.rfile.read(int(self.headers.get('Content-Length', '0'))))
            if 'count_tokens' in self.path:
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b'{"input_tokens":100}')
                return
            last = json.dumps((payload.get('messages') or [{}])[-1], ensure_ascii=False)
            if 'task-notification' in last:
                kind = 'notification'
            elif 'tool_result' in last:
                kind = 'after_launch'
            else:
                kind = 'launch'
            index = len(requests)
            requests.append({'t': round(time.monotonic() - start, 3), 'kind': kind, 'last': last[:600], 'tools': [t.get('name') for t in payload.get('tools', [])]})
            if kind == 'after_launch' and respond_delay:
                # Let the background task finish while the main turn is still in flight.
                time.sleep(respond_delay)
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.send_header('Connection', 'close')
            self.end_headers()

            def event(name, **values):
                self.wfile.write(('event: ' + name + '\ndata: ' + json.dumps({'type': name, **values}) + '\n\n').encode())
                self.wfile.flush()

            event('message_start', message={'id': f'msg_bg_{index}', 'type': 'message', 'role': 'assistant', 'model': payload.get('model', 'probe'), 'content': [], 'stop_reason': None, 'stop_sequence': None, 'usage': {'input_tokens': 100, 'output_tokens': 1}})
            if kind == 'launch':
                data = {'command': f'sleep {sleep_seconds}; echo probe-done', 'description': 'probe background', 'run_in_background': True}
                event('content_block_start', index=0, content_block={'type': 'tool_use', 'id': 'tool_bg', 'name': shell_tool, 'input': {}})
                event('content_block_delta', index=0, delta={'type': 'input_json_delta', 'partial_json': json.dumps(data)})
                reason = 'tool_use'
            else:
                text = 'Background launched; waiting.' if kind == 'after_launch' else 'Notification handled.'
                event('content_block_start', index=0, content_block={'type': 'text', 'text': ''})
                event('content_block_delta', index=0, delta={'type': 'text_delta', 'text': text})
                reason = 'end_turn'
            event('content_block_stop', index=0)
            event('message_delta', delta={'stop_reason': reason, 'stop_sequence': None}, usage={'output_tokens': 10})
            event('message_stop')

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env = os.environ.copy()
    keep = {'CLAUDE_CODE_GIT_BASH_PATH'}
    for key in list(env):
        if key.startswith(('ANTHROPIC_', 'CLAUDE_', 'CLAUDECODE')) and key not in keep:
            del env[key]
    env.update(ANTHROPIC_BASE_URL=f'http://127.0.0.1:{server.server_port}', ANTHROPIC_API_KEY='local-probe-only', CLAUDE_CONFIG_DIR=str(root / 'home'), CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
    command = [str(binary), '--print', '--verbose', '--input-format', 'stream-json', '--output-format', 'stream-json', '--include-partial-messages', *(['--tools', tools, '--allowedTools', tools] if tools else []), '--permission-mode', 'bypassPermissions', '--settings', '{"disableAllHooks":true}', '--strict-mcp-config', '--mcp-config', '{"mcpServers":{}}', '--model', 'claude-sonnet-4-6']
    if replay:
        command.append('--replay-user-messages')
    frames = []
    lines = queue.Queue()
    with (root / 'stderr.log').open('w', encoding='utf-8') as errors:
        process = subprocess.Popen(command, cwd=workspace, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors, text=True, encoding='utf-8')

        def reader():
            for line in process.stdout:
                lines.put((round(time.monotonic() - start, 3), line))
            lines.put(None)

        threading.Thread(target=reader, daemon=True).start()
        process.stdin.write(json.dumps({'type': 'user', 'message': {'role': 'user', 'content': 'Run the probe command in the background.'}}) + '\n')
        process.stdin.flush()
        results = 0
        deadline = time.monotonic() + timeout
        closed_at = None
        try:
            while time.monotonic() < deadline:
                try:
                    item = lines.get(timeout=0.2)
                except queue.Empty:
                    continue
                if item is None:
                    break
                t, line = item
                if not line.strip():
                    continue
                value = json.loads(line)
                frames.append({'t': t, 'frame': value})
                if value.get('type') == 'result':
                    results += 1
                    if results >= 2 and closed_at is None:
                        closed_at = t
                        process.stdin.close()
        finally:
            if closed_at is None:
                try:
                    process.stdin.close()
                except OSError:
                    pass
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)
            server.shutdown()
    (root / 'events.json').write_text(json.dumps(frames, indent=2, ensure_ascii=False), encoding='utf-8')
    (root / 'requests.json').write_text(json.dumps(requests, indent=2, ensure_ascii=False), encoding='utf-8')
    print(f'=== replay={replay} exit={process.returncode} results={results} requests={[(r["t"], r["kind"]) for r in requests]}')
    print(f'    tools offered: {requests[0]["tools"] if requests else None}')
    for item in frames:
        v = item['frame']
        kind = v.get('type')
        if kind == 'stream_event':
            detail = v['event'].get('type')
            if detail not in ('message_start', 'message_stop'):
                continue
        elif kind == 'system':
            detail = f"{v.get('subtype')} task={v.get('task_id', '')} status={v.get('status', '')}"
        elif kind == 'user':
            content = v.get('message', {}).get('content')
            blob = json.dumps(content, ensure_ascii=False)
            detail = f"replay={v.get('isReplay')} synthetic={v.get('isSynthetic')} {blob[:140]}"
        elif kind == 'result':
            detail = f"{v.get('subtype')} num_turns={v.get('num_turns')}"
        elif kind == 'assistant':
            detail = json.dumps(v.get('message', {}).get('content'), ensure_ascii=False)[:100]
        else:
            detail = ''
        print(f"{item['t']:8.3f}  {kind:<13} {detail}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--claude', default=shutil.which('claude'))
    parser.add_argument('--output', default='target/background-continuation-probe')
    parser.add_argument('--sleep', type=int, default=4)
    parser.add_argument('--timeout', type=float, default=60)
    parser.add_argument('--tools', default='', help='comma-separated --tools/--allowedTools filter; empty = no filter')
    parser.add_argument('--shell-tool', default='Bash', help='tool name the model stub calls with run_in_background')
    parser.add_argument('--only', choices=['plain', 'replay'], help='run a single mode')
    parser.add_argument('--respond-delay', type=float, default=0.0, help='delay the post-launch model reply so the task finishes mid-turn')
    args = parser.parse_args()
    assert args.claude, 'claude not found on PATH; pass --claude'
    binary = Path(args.claude).resolve(strict=True)
    print(subprocess.check_output([str(binary), '--version'], text=True).strip())
    for replay in (False, True):
        if args.only and args.only != ('replay' if replay else 'plain'):
            continue
        run(binary, Path(args.output).resolve() / ('replay' if replay else 'plain'), replay, args.sleep, args.timeout, args.tools, args.shell_tool, args.respond_delay)


if __name__ == '__main__':
    main()
