"""Black-box contracts for the packaged thread-action helper."""

import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "skills/discuss/thread-action.py"


class Recorder(BaseHTTPRequestHandler):
    calls = None
    reject_replying = False

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.calls.append((self.command, self.path, body))
        status = 409 if self.reject_replying and body == {"status": "replying"} else 200
        self.send_response(status)
        self.end_headers()
        self.wfile.write(b'{"code":"thread_resolved"}' if status == 409 else b"{}")

    def log_message(self, *_args):
        pass


class ThreadActionTest(unittest.TestCase):
    def setUp(self):
        self.calls = []
        handler = type("Handler", (Recorder,), {"calls": self.calls})
        self.handler = handler
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self.worker = threading.Thread(target=self.server.serve_forever)
        self.worker.start()
        self.tmp = tempfile.TemporaryDirectory()
        origin = f"http://127.0.0.1:{self.server.server_port}"
        self.payload = {"apiBaseUrl": origin, "proxyUrl": "http://127.0.0.1:1",
                        "endpoints": {
                            "threadActivityTemplate": origin + "/opaque/a/{threadId}?mode=activity",
                            "addTakeTemplate": origin + "/opaque/b/{threadId}?mode=take"}}
        self.events = Path(self.tmp.name) / "session.jsonl"
        self.event = Path(self.tmp.name) / "event.json"
        self.write_events()
        self.write_event("thread.created", {"id": "a/b ?#", "kind": "user"})

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        self.worker.join()
        self.tmp.cleanup()

    def write_events(self):
        self.events.write_text(
            json.dumps({"kind": "session.started", "payload": self.payload}) + "\n" +
            json.dumps({"kind": "session.started", "payload": {"apiBaseUrl": "http://127.0.0.1:1"}}) + "\n")

    def write_event(self, kind, payload):
        self.event.write_text(json.dumps({"kind": kind, "payload": payload}))

    def run_action(self, action, text=""):
        return subprocess.run([sys.executable, str(SCRIPT), str(self.events), str(self.event), action],
                              input=text, text=True, capture_output=True, timeout=5)

    def test_status_and_take_use_advertised_opaque_templates_and_encoded_id(self):
        self.assertEqual(self.run_action("thinking").returncode, 0)
        self.assertEqual(self.run_action("idle").returncode, 0)
        result = self.run_action("take", "A deliberate answer.\n")
        self.assertEqual((result.returncode, result.stdout, result.stderr), (0, "", ""))
        self.assertEqual(self.calls, [
            ("POST", "/opaque/a/a%2Fb%20%3F%23?mode=activity", {"status": "thinking"}),
            ("POST", "/opaque/a/a%2Fb%20%3F%23?mode=activity", {"status": "idle"}),
            ("POST", "/opaque/a/a%2Fb%20%3F%23?mode=activity", {"status": "replying"}),
            ("POST", "/opaque/b/a%2Fb%20%3F%23?mode=take", {"text": "A deliberate answer.\n"}),
        ])

    def test_reply_added_uses_thread_id_not_reply_id(self):
        self.write_event("reply.added", {"id": "reply-id", "threadId": "a/b ?#"})
        result = self.run_action("thinking")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls, [
            ("POST", "/opaque/a/a%2Fb%20%3F%23?mode=activity", {"status": "thinking"})])

    def test_agent_and_done_events_never_send_http(self):
        for kind, payload in [("thread.created", {"id": "a/b ?#", "kind": "agent"}),
                              ("session.done", {"threadId": "a/b ?#"}),
                              ("reply.added", {"threadId": "a/b ?#", "kind": "agent"})]:
            with self.subTest(kind=kind, payload=payload):
                self.write_event(kind, payload)
                result = self.run_action("take", "Not a reviewer request")
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(self.calls, [])

    def test_409_stops_take_without_retry_or_unresolve(self):
        self.handler.reject_replying = True
        result = self.run_action("take", "Do not post this")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("409", result.stderr)
        self.assertEqual(len(self.calls), 1)
        self.assertEqual(self.calls[0][2], {"status": "replying"})

    def test_rejects_non_api_origin_before_any_request(self):
        self.payload["endpoints"]["threadActivityTemplate"] = "http://127.0.0.1:1/elsewhere/{threadId}"
        self.write_events()
        result = self.run_action("thinking")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("origin", result.stderr)
        self.assertEqual(self.calls, [])


if __name__ == "__main__":
    unittest.main()
