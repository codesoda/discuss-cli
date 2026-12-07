---
name: discuss
description: Start a local Discuss review and respond to the reviewer's comments in the browser.
allowed-tools: Bash, Monitor, TaskStop, monitor_start, monitor_stop, Read, ToolSearch
---

Run `discuss` with the requested inputs in a persistent background monitor. For a GitHub pull request use `discuss pr <url>`. Ask before installing anything. Keep stderr separate from the JSONL events on stdout.

If the monitor has a deadline, run Discuss separately, capturing stdout in a private per-session file. After `session.started`, call `bash <skill-dir>/wait-event.sh <file> 1 <reported-state-url>` (requires Python 3). On each wake, handle the events and pass back the returned `LINES` cursor. For state polling instead, use `poller.sh` with the reported state URL and its returned baseline.

Follow this session’s `payload.agentInstructions` and `payload.endpoints`. For a deliberate thread action, save one native `thread.created` or `reply.added` event as JSON and run `python3 <skill-dir>/thread-action.py <session-jsonl> <event-json> thinking|idle|take` (pipe the take text on stdin for `take`). The helper does not decide what to say or reopen resolved threads; on 409, inspect context and decide yourself. Answer the human in a take, not in chat. Do not upload voice notes. Leave unfinished work open. Only the reviewer decides when to finish or publish.
