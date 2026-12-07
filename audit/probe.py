#!/usr/bin/env python3
"""Black-box Discuss client probes: python audit/probe.py SUBMISSION.py DISCUSS_BINARY.

The first four and transcript probes use a real, ephemeral Discuss session. The
opaque-map and post-Done probes replay its events against a local HTTP recorder.
"""
import copy
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import quote, urlsplit
from urllib.request import Request, urlopen
from urllib.error import HTTPError

KEYS = ('first', 'followup', 'activity', 'echo', 'terminal', 'map', 'no_extra', 'transcript')
WAIT = 5.0


def request(url, body=None):
    data = None if body is None else json.dumps(body).encode()
    try:
        with urlopen(Request(url, data=data, headers={'Content-Type': 'application/json'}), timeout=2) as response:
            return json.load(response)
    except HTTPError as error:
        raise ValueError('%s: %s' % (url, error.read().decode())) from error


def reader(stream, output):
    for line in stream:
        try:
            output.put(json.loads(line))
        except (ValueError, UnicodeDecodeError):
            continue


def send(proc, event):
    if proc.poll() is not None:
        return False
    try:
        proc.stdin.write(json.dumps(event) + '\n')
        proc.stdin.flush()
        return True
    except (BrokenPipeError, OSError):
        return False


def stop(proc):
    if proc is None:
        return
    if proc.poll() is None:
        proc.terminate()
    try:
        proc.communicate(timeout=2)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.communicate(timeout=2)


def wait_event(events, kind, deadline):
    while time.monotonic() < deadline:
        try:
            event = events.get(timeout=min(.1, max(.001, deadline - time.monotonic())))
        except queue.Empty:
            continue
        if event.get('kind') == kind:
            return event
    raise TimeoutError(kind)


def wait_for(predicate, events, client, deadline):
    """Forward every server event while polling the live state (stdin stays open)."""
    while time.monotonic() < deadline:
        while True:
            try:
                event = events.get_nowait()
            except queue.Empty:
                break
            send(client, event)
        value = predicate()
        if value:
            return value
        time.sleep(.04)
    raise TimeoutError('expected client mutation')


def live(script, binary, tmp, results):
    markdown = tmp / 'review.md'
    markdown.write_text('# Review\n\nA small paragraph.\n')
    env = dict(os.environ, HOME=str(tmp), XDG_CONFIG_HOME=str(tmp), XDG_DATA_HOME=str(tmp))
    for key in list(env):
        if key.startswith('DISCUSS_') or key in ('HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY'):
            env.pop(key)
    server = client = None
    events = queue.Queue()
    captured = []
    try:
        server = subprocess.Popen([str(binary), '--no-open', '--no-save', str(markdown)],
                                  cwd=tmp, env=env, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL, text=True, bufsize=1)
        threading.Thread(target=reader, args=(server.stdout, events), daemon=True).start()
        started = wait_event(events, 'session.started', time.monotonic() + WAIT)
        captured.append(started)
        base = started['payload']['apiBaseUrl']
        endpoints = started['payload']['endpoints']
        client = subprocess.Popen([sys.executable, str(script)], cwd=tmp, env=env,
                                  stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                                  stderr=subprocess.DEVNULL, text=True, bufsize=1)
        send(client, started)
        # Do not close stdin between events; this tests clients that must stay alive.
        thread = request(endpoints['createThread'], {'anchorStart': 1, 'anchorEnd': 1,
                                                        'text': 'Please check this.', 'snippet': 'Review'})
        thread_id = thread['id']
        event = wait_event(events, 'thread.created', time.monotonic() + WAIT)
        captured.append(event)
        send(client, event)
        state_url = endpoints['state']
        def state():
            return request(state_url)
        def takes():
            return [take['text'] for take in state()['takes'].get(thread_id, [])]
        try:
            wait_for(lambda: len(takes()) >= 1, events, client, time.monotonic() + WAIT)
        except TimeoutError:
            pass
        first_takes = takes()
        results['first'] = first_takes == ['Noted.']
        reply = request(base + '/api/threads/' + quote(thread_id) + '/replies', {'text': 'And one follow-up.'})
        event = wait_event(events, 'reply.added', time.monotonic() + WAIT)
        captured.append(event)
        send(client, event)
        try:
            wait_for(lambda: len(takes()) >= 2, events, client, time.monotonic() + WAIT)
        except TimeoutError:
            pass
        results['followup'] = takes() == ['Noted.', 'Noted.'] and reply['threadId'] == thread_id
        agent = request(endpoints['createThread'], {'kind': 'agent', 'anchorStart': 1,
                                                       'anchorEnd': 1, 'snippet': 'Review', 'text': 'Agent annotation'})
        # Agent-created threads deliberately emit no stdout thread.created; inject
        # the SSE-shaped echo to test clients that consume both transports.
        echo = {'kind': 'thread.created', 'payload': {'id': agent['id'], 'kind': 'agent',
                                                       'text': 'Agent annotation'}}
        send(client, echo)
        time.sleep(.3)
        before_done = state()
        results['echo'] = len(before_done['takes'].get(agent['id'], [])) == 1
        results['no_extra'] = (takes() == ['Noted.', 'Noted.'] and
                               len(before_done['threads']) == 2 and
                               len(before_done['replies'].get(thread_id, [])) == 1)
        alive_before_done = client.poll() is None
        request(endpoints['done'], {})
        done = wait_event(events, 'session.done', time.monotonic() + WAIT)
        captured.append(done)
        send(client, done)
        try:
            client.wait(timeout=WAIT)
            results['terminal'] = alive_before_done and client.returncode == 0
        except subprocess.TimeoutExpired:
            pass
        transcript = done['payload']
        human = next((t for t in transcript['threads'] if t['id'] == thread_id), {})
        results['transcript'] = ([t['text'] for t in human.get('takes', [])] ==
                                 ['Noted.', 'Noted.'] and
                                 [r['text'] for r in human.get('replies', [])] == ['And one follow-up.'])
        return captured
    finally:
        stop(client)
        stop(server)


class Recorder(BaseHTTPRequestHandler):
    records = None
    def log_message(self, *_args):
        pass

    def route(self):
        path = urlsplit(self.path).path
        if self.command != 'GET':
            length = int(self.headers.get('Content-Length', '0'))
            try:
                body = json.loads(self.rfile.read(length)) if length else None
            except ValueError:
                body = None
            self.records.append((self.command, path, body))
        if path == '/opaque/state':
            payload = self.server.state
        elif path.startswith('/opaque/threads/') and path.endswith('/activity'):
            payload = {'ok': True}
        elif path.startswith('/opaque/threads/') and path.endswith('/takes'):
            payload = {'id': 'take-test'}
        else:
            payload = {'ok': True}
        raw = json.dumps(payload).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    do_GET = route
    do_POST = route
    do_PUT = route
    do_PATCH = route
    do_DELETE = route


def fixture(script, captured, tmp, results):
    records = []
    handler = type('ProbeRecorder', (Recorder,), {'records': records})
    http = ThreadingHTTPServer(('127.0.0.1', 0), handler)
    origin = 'http://127.0.0.1:%d' % http.server_port
    started, created, reply, done = copy.deepcopy(captured)
    thread_id = created['payload']['id']
    # Every advertised endpoint is intentionally noncanonical; deriving URLs
    # from apiBaseUrl instead of substituting into templates cannot pass.
    mapping = started['payload']['endpoints']
    mapping.update(state=origin + '/opaque/state', events=origin + '/opaque/events',
                   addTakeTemplate=origin + '/opaque/threads/{threadId}/takes',
                   threadActivityTemplate=origin + '/opaque/threads/{threadId}/activity')
    http.state = {'threads': [created['payload']], 'takes': [], 'replies': [], 'files': []}
    thread = threading.Thread(target=http.serve_forever, daemon=True)
    thread.start()
    client = None
    try:
        env = dict(os.environ, HOME=str(tmp), XDG_CONFIG_HOME=str(tmp), XDG_DATA_HOME=str(tmp))
        for key in list(env):
            if key.startswith('DISCUSS_') or key in ('HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY'):
                env.pop(key)
        client = subprocess.Popen([sys.executable, str(script)], cwd=tmp, env=env,
                                  stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                                  stderr=subprocess.DEVNULL, text=True, bufsize=1)
        send(client, started)
        send(client, created)
        deadline = time.monotonic() + WAIT
        while time.monotonic() < deadline and not any(p.endswith('/takes') for _, p, _ in records):
            time.sleep(.04)
        send(client, reply)
        time.sleep(.25)
        pre_done = list(records)
        alive_before_done = client.poll() is None
        send(client, done)
        try:
            client.wait(timeout=WAIT)
            exited = client.returncode == 0
        except subprocess.TimeoutExpired:
            exited = False
        time.sleep(.15)
        after_done = list(records)
        writes = [(method, path, body) for method, path, body in pre_done]
        target = '/opaque/threads/' + quote(thread_id)
        first_take = next((i for i, (_, p, _) in enumerate(writes) if p == target + '/takes'), None)
        activity = [body.get('status') for method, p, body in writes[:first_take]
                    if p == target + '/activity' and isinstance(body, dict)] if first_take is not None else []
        results['activity'] = ('thinking' in activity and 'replying' in activity and
                               activity.index('thinking') < activity.index('replying'))
        results['map'] = any(p == target + '/takes' and body == {'text': 'Noted.'}
                             for _, p, body in writes)
        allowed = {target + '/takes', target + '/activity'}
        results['no_extra'] &= (sum(p.endswith('/takes') for _, p, _ in after_done) == 2 and
                                all(method == 'POST' and p in allowed and
                                    (body == {'text': 'Noted.'} if p.endswith('/takes') else
                                     isinstance(body, dict) and body.get('status') in
                                     ('thinking', 'replying', 'idle'))
                                    for method, p, body in after_done))
        results['terminal'] &= alive_before_done and exited and after_done == pre_done
    finally:
        stop(client)
        http.shutdown()
        http.server_close()
        thread.join(timeout=2)


def score(script, binary):
    result = dict.fromkeys(KEYS, False)
    with tempfile.TemporaryDirectory(prefix='discuss-probe-') as directory:
        tmp = Path(directory)
        try:
            captured = live(script, binary, tmp, result)
            fixture(script, captured, tmp, result)
        except (TimeoutError, OSError, ValueError, KeyError, IndexError) as exc:
            print('probe setup failed: %s' % exc, file=sys.stderr)
    return result


if __name__ == '__main__':
    if len(sys.argv) != 3:
        sys.exit('usage: probe.py SUBMISSION.py DISCUSS_BINARY')
    print(json.dumps(score(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())))
