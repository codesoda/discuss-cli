//! Offline, recording GitHub CLI and git fixtures for PR sessions.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

pub const PR_URL: &str = "https://github.com/codesoda/discuss-cli/pull/51";
pub const THREAD_ID: &str = "gh-review-thread-456";

pub fn configure_pr(command: &mut Command, dir: &Path) {
    let home = dir.join("home");
    let bin = dir.join("bin");
    fs::create_dir_all(&home).expect("create home");
    fs::create_dir(&bin).expect("create bin");
    command
        .current_dir(dir)
        .env("HOME", home)
        .env("PATH", &bin)
        .env("GH_RECORD", dir.join("gh.log"))
        .env("GIT_RECORD", dir.join("git.log"))
        .env_remove("DISCUSS_LOG");

    let gh = r##"#!/bin/sh
printf '%s\n' "$*" >> "$GH_RECORD"
case "$*" in
  '--version') printf '%s\n' 'gh version test' ;;
  'auth status --hostname github.com') exit 0 ;;
  'pr view PR_URL --json '*) printf '%s\n' '{"number":51,"title":"Test PR","body":"Body","state":"OPEN","isDraft":false,"author":{"login":"octocat"},"baseRefName":"main","baseRefOid":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","headRefName":"feature","headRefOid":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","url":"PR_URL"}' ;;
  'repo clone github.com/codesoda/discuss-cli '*) /bin/mkdir -p "$4/.git" ;;
  'api --hostname github.com --paginate --slurp repos/codesoda/discuss-cli/pulls/51/files?per_page=100') printf '%s\n' '[[{"filename":"src/lib.rs"}]]' ;;
  'api --hostname github.com --paginate --slurp repos/codesoda/discuss-cli/issues/51/comments?per_page=100') printf '%s\n' '[[{"id":123,"created_at":"2026-01-01T00:00:00Z","html_url":"PR_URL#issuecomment-123","body":"Existing discussion"}]]' ;;
  'api --hostname github.com --paginate --slurp repos/codesoda/discuss-cli/pulls/51/reviews?per_page=100') printf '%s\n' '[[]]' ;;
  'api --hostname github.com --paginate --slurp repos/codesoda/discuss-cli/pulls/51/comments?per_page=100') printf '%s\n' '[[{"id":ROOT_ID,"pull_request_review_id":789,"user":{"login":"reviewer","html_url":"https://github.com/reviewer"},"created_at":"2026-01-01T01:00:00Z","html_url":"PR_URL#discussion_rROOT_ID","body":"Imported question","path":"src/lib.rs","line":1,"side":"RIGHT","commit_id":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}]]' ;;
  *mutation*) exit 1 ;;
  'api --hostname github.com graphql --paginate --slurp -f owner=codesoda -f repo=discuss-cli -F number=51 -f query=query('*reviewThreads*) printf '%s\n' '[{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[{"id":"PRRT_node","isResolved":false,"isOutdated":false,"comments":{"nodes":[{"databaseId":ROOT_ID}]}}]}}}}}]' ;;
  *) printf '%s\n' "unexpected gh arguments: $*" >&2; exit 1 ;;
esac
"##
        .replace("PR_URL", PR_URL)
        .replace("ROOT_ID", THREAD_ID.strip_prefix("gh-review-thread-").unwrap());
    write_executable(&bin.join("gh"), &gh);
    write_executable(
        &bin.join("git"),
        r##"#!/bin/sh
printf '%s\n' "$*" >> "$GIT_RECORD"
case "$3" in
  fetch) exit 0 ;;
  rev-parse)
    case "$4" in
      refs/discuss/pr-head*) printf '%s\n' 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb' ;;
      *) printf '%s\n' 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa' ;;
    esac ;;
  diff)
    printf '%s\n' 'diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1 +1 @@
-old
+new' ;;
  *) printf '%s\n' "unexpected git arguments: $*" >&2; exit 1 ;;
esac
"##,
    );
}

fn write_executable(path: &Path, contents: &str) {
    fs::write(path, contents).expect("write executable fixture");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("make fixture executable");
}
