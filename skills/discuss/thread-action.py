#!/usr/bin/env python3
"""Send one deliberate thread action to the API advertised by a Discuss session."""

import argparse
import json
import sys
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urlsplit
from urllib.request import build_opener, HTTPRedirectHandler, ProxyHandler, Request


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, msg, headers, newurl):
        return None


def session_payload(path):
    with open(path, encoding="utf-8") as events:
        for line in events:
            event = json.loads(line)
            if event.get("kind") == "session.started":
                return event["payload"]
    raise ValueError("no session.started event in session file")


def event_thread_id(path):
    with open(path, encoding="utf-8") as source:
        event = json.load(source)
    kind = event.get("kind")
    if kind not in ("thread.created", "reply.added"):
        raise ValueError("event must be thread.created or reply.added (not Done)")
    payload = event["payload"]
    if payload.get("kind") == "agent":
        raise ValueError("agent-originated event is not a reviewer request")
    key = "id" if kind == "thread.created" else "threadId"
    thread_id = payload[key]
    if not isinstance(thread_id, str) or not thread_id:
        raise ValueError(f"event payload must contain a nonempty {key}")
    return thread_id


def endpoint(payload, name, thread_id):
    base = urlsplit(payload["apiBaseUrl"])
    if (base.scheme != "http" or base.hostname not in ("127.0.0.1", "::1", "localhost")
            or not base.port or base.username or base.password or base.path not in ("", "/")
            or base.query or base.fragment):
        raise ValueError("apiBaseUrl must be a local Discuss API origin")
    template = payload["endpoints"][name]
    if template.count("{threadId}") != 1:
        raise ValueError(f"invalid {name} template")
    url = template.replace("{threadId}", quote(thread_id, safe=""))
    target = urlsplit(url)
    if (target.scheme, target.hostname, target.port) != (base.scheme, base.hostname, base.port) or (
            target.username or target.password or target.fragment or not target.path.startswith("/")):
        raise ValueError(f"{name} is not on the local Discuss API origin")
    return url


def post(opener, url, body):
    request = Request(url, data=json.dumps(body).encode("utf-8"),
                      headers={"Content-Type": "application/json"}, method="POST")
    with opener.open(request, timeout=10) as response:
        if not 200 <= response.status < 300:
            raise ValueError(f"HTTP {response.status}: {response.read().decode('utf-8', 'replace')}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("session_file", help="JSONL file containing session.started")
    parser.add_argument("event_file", help="one native thread.created or reply.added JSON event")
    parser.add_argument("action", choices=("thinking", "idle", "take"))
    args = parser.parse_args()
    try:
        thread_id = event_thread_id(args.event_file)
        payload = session_payload(args.session_file)
        opener = build_opener(ProxyHandler({}), NoRedirect())
        activity = endpoint(payload, "threadActivityTemplate", thread_id)
        if args.action == "take":
            take = endpoint(payload, "addTakeTemplate", thread_id)
            text = sys.stdin.read()
            if not text.strip():
                raise ValueError("take text must not be empty")
            post(opener, activity, {"status": "replying"})
            post(opener, take, {"text": text})
        else:
            post(opener, activity, {"status": args.action})
    except (OSError, ValueError, KeyError, TypeError, HTTPError, URLError) as error:
        print(f"thread-action: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
