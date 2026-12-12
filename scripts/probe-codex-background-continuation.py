"""Observe whether Codex app-server starts a turn on its own after background work finishes.

Local Responses SSE stub only; no real model endpoint, user session or auth store is used.
Scenarios:
  exec  - exec_command yields while the process keeps running; the main turn ends first.
  agent - spawn_agent child replies only after the main turn has completed.
After the main turn's turn/completed, stdout is watched for --watch seconds with stdin open.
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

CHILD_MARKER = 'CHILD-PROBE-TASK'


def run(binary, root, scenario, sleep_seconds, watch):
    root.mkdir(parents=True, exist_ok=True)
    home = root / 'home'
    home.mkdir(exist_ok=True)
    start = time.monotonic()
    requests = []
    lock = threading.Lock()
    child_release = threading.Event()

    def classify(payload):
        items = payload.get('input') or []
        blob = json.dumps(items, ensure_ascii=False)
        last = items[-1] if items else {}
        if CHILD_MARKER in blob and 'spawn_agent' not in blob:
            return 'child', last
        if last.get('type') == 'function_call_output':
            return 'after_tool', last
        if not any(i.get('type') in ('function_call', 'function_call_output') for i in items):
            return 'launch', last
        return 'other', last

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            payload = json.loads(self.rfile.read(int(self.headers.get('Content-Length', '0'))))
            kind, last = classify(payload)
            with lock:
                index = len(requests)
                requests.append({'t': round(time.monotonic() - start, 3), 'kind': kind, 'last': json.dumps(last, ensure_ascii=False)[:500], 'tools': [t.get('name') for t in payload.get('tools', [])]})
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.send_header('Connection', 'close')
            self.end_headers()

            def emit(name, **values):
                self.wfile.write(('data: ' + json.dumps({'type': name, **values}) + '\n\n').encode())
                self.wfile.flush()

            rid = f'probe-{index}'
            try:
                emit('response.created', response={'id': rid, 'status': 'in_progress', 'output': []})
                output = []
                if kind == 'launch':
                    if scenario == 'exec':
                        args = {'cmd': f'Start-Sleep -Seconds {sleep_seconds}; Write-Output probe-done', 'shell': 'powershell.exe', 'login': False, 'yield_time_ms': 500}
                        item = {'type': 'function_call', 'id': 'fc_bg', 'call_id': 'call_bg', 'name': 'exec_command', 'arguments': json.dumps(args)}
                    else:
                        item = {'type': 'function_call', 'id': 'fc_spawn', 'call_id': 'call_spawn', 'name': 'spawn_agent', 'namespace': 'multi_agent_v1', 'arguments': json.dumps({'message': f'{CHILD_MARKER}: reply when released'})}
                    output.append(item)
                else:
                    if kind == 'child':
                        child_release.wait(sleep_seconds + 30)
                    text = {'after_tool': 'Main turn done; background still running.', 'child': 'Child finished.', 'other': 'Continuation handled.'}[kind]
                    output.append({'type': 'message', 'id': f'msg_{index}', 'role': 'assistant', 'status': 'completed', 'content': [{'type': 'output_text', 'text': text, 'annotations': []}]})
                for i, item in enumerate(output):
                    emit('response.output_item.added', output_index=i, item=item)
                    emit('response.output_item.done', output_index=i, item=item)
                emit('response.completed', response={'id': rid, 'status': 'completed', 'output': output, 'usage': {'input_tokens': 1, 'output_tokens': 1, 'total_tokens': 2}})
            except (BrokenPipeError, ConnectionResetError):
                pass

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    (home / 'config.toml').write_text(f'''model = "gpt-5.4"
model_provider = "probe"
[model_providers.probe]
name = "Local continuation probe"
base_url = "http://127.0.0.1:{server.server_port}/v1"
wire_api = "responses"
requires_openai_auth = false
[features]
multi_agent = true
responses_websockets_v2 = false
''', encoding='utf-8')
    env = {k: v for k, v in os.environ.items() if not k.startswith(('OPENAI_', 'CODEX_'))}
    env['CODEX_HOME'] = str(home)
    frames = []
    q = queue.Queue()
    with (root / 'stderr.log').open('w', encoding='utf-8') as errors:
        p = subprocess.Popen([str(binary), 'app-server'], cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors, text=True, encoding='utf-8')

        def read():
            for line in p.stdout:
                try:
                    value = json.loads(line)
                except ValueError:
                    continue
                frames.append({'t': round(time.monotonic() - start, 3), 'frame': value})
                q.put(value)

        threading.Thread(target=read, daemon=True).start()

        def rpc(i, method, params):
            p.stdin.write(json.dumps({'id': i, 'method': method, 'params': params}) + '\n')
            p.stdin.flush()
            deadline = time.monotonic() + 25
            while time.monotonic() < deadline:
                try:
                    value = q.get(timeout=0.2)
                except queue.Empty:
                    continue
                if value.get('id') == i:
                    assert 'error' not in value, value
                    return value['result']
            raise TimeoutError(method)

        main_completed = None
        try:
            rpc(1, 'initialize', {'clientInfo': {'name': 'conduit-continuation-probe', 'version': '1'}, 'capabilities': {'experimentalApi': True}})
            p.stdin.write('{"method":"initialized"}\n')
            p.stdin.flush()
            thread = rpc(2, 'thread/start', {'cwd': str(root), 'approvalPolicy': 'never', 'sandbox': 'danger-full-access'})['thread']['id']
            turn = rpc(3, 'turn/start', {'threadId': thread, 'input': [{'type': 'text', 'text': 'Start the probe background work.', 'text_elements': []}]})['turn']['id']
            deadline = time.monotonic() + 40
            while time.monotonic() < deadline and main_completed is None:
                try:
                    value = q.get(timeout=0.2)
                except queue.Empty:
                    continue
                params = value.get('params', {})
                if value.get('method') == 'turn/completed' and params.get('threadId') == thread and params.get('turn', {}).get('id') == turn:
                    main_completed = time.monotonic()
            assert main_completed, 'main turn did not complete'
            child_release.set()
            time.sleep(watch)
        finally:
            child_release.set()
            try:
                p.stdin.close()
            except OSError:
                pass
            try:
                p.wait(timeout=10)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait(timeout=5)
            server.shutdown()
    (root / 'events.json').write_text(json.dumps(frames, indent=2, ensure_ascii=False), encoding='utf-8')
    (root / 'requests.json').write_text(json.dumps(requests, indent=2, ensure_ascii=False), encoding='utf-8')
    cut = round(main_completed - start, 3)
    print(f'=== scenario={scenario} exit={p.returncode} main turn/completed at {cut}s main_thread={thread} main_turn={turn}')
    print('    requests:', [(r['t'], r['kind']) for r in requests])
    for r in requests:
        if r['kind'] == 'other':
            print('    other-request last input:', r['last'])
    noisy = ('item/agentMessage/delta', 'item/reasoning/', 'thread/tokenUsage/updated', 'account/', 'mcpServer/', 'skills/changed', 'configWarning', 'app/list/updated')
    for item in frames:
        v = item['frame']
        method = v.get('method') or f"response id={v.get('id')}"
        if any(method.startswith(n) for n in noisy):
            continue
        params = v.get('params', {})
        it = params.get('item', {})
        detail = ' '.join(x for x in [
            f"thread={params.get('threadId', '')}"[:24],
            f"turn={params.get('turnId') or params.get('turn', {}).get('id', '')}",
            f"status={json.dumps(params['status']) if 'status' in params else params.get('turn', {}).get('status', '')}",
            f"item={it.get('type', '')}:{it.get('status', '')}" if it else '',
            f"proc={params.get('processId', '')} exit={params.get('exitCode', '')}" if method.startswith('process/') else '',
        ] if x)
        marker = '>>' if item['t'] > cut else '  '
        print(f"{marker}{item['t']:8.3f}  {method:<34} {detail}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--codex', default=shutil.which('codex'))
    parser.add_argument('--output', default='target/codex-background-continuation-probe')
    parser.add_argument('--scenario', choices=['exec', 'agent', 'all'], default='all')
    parser.add_argument('--sleep', type=int, default=4)
    parser.add_argument('--watch', type=float, default=15)
    args = parser.parse_args()
    assert args.codex, 'codex not found on PATH; pass --codex'
    binary = Path(args.codex).resolve(strict=True)
    print(subprocess.check_output([str(binary), '--version'], text=True).strip())
    for scenario in ('exec', 'agent'):
        if args.scenario in (scenario, 'all'):
            run(binary, Path(args.output).resolve() / scenario, scenario, args.sleep, args.watch)


if __name__ == '__main__':
    main()
