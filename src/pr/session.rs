use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::{GithubPrUrl, ImportedPullRequest};
use crate::state::{FileId, ThreadId};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PrPhase {
    Loading,
    Reviewing,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrDisplayMetadata {
    pub owner: String,
    pub repo: String,
    pub number: u64,
    pub url: String,
    pub title: String,
    pub state: super::PullRequestState,
    pub author: String,
    pub base_ref: String,
    pub head_ref: String,
    pub head_sha: String,
    pub is_draft: bool,
}

impl From<&ImportedPullRequest> for PrDisplayMetadata {
    fn from(pr: &ImportedPullRequest) -> Self {
        Self {
            owner: pr.owner.clone(),
            repo: pr.repo.clone(),
            number: pr.number,
            url: pr.url.clone(),
            title: pr.title.clone(),
            state: pr.state,
            author: pr.author.login.clone(),
            base_ref: pr.base.ref_name.clone(),
            head_ref: pr.head.ref_name.clone(),
            head_sha: pr.head.sha.clone(),
            is_draft: pr.is_draft,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrFileLink {
    pub key: String,
    pub file_id: FileId,
    pub path: String,
}

/// A changed file explicitly marked as reviewed at one immutable PR head.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrViewedFile {
    pub file_id: FileId,
    pub viewed_at: DateTime<Utc>,
    pub head_sha: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrSessionSnapshot {
    pub phase: PrPhase,
    pub url: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub demo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<PrDisplayMetadata>,
    #[serde(default)]
    pub files: Vec<PrFileLink>,
    #[serde(default)]
    pub viewed_files: Vec<PrViewedFile>,
}

#[derive(Clone)]
pub struct PrReviewState {
    pub identity: GithubPrUrl,
    pub secret: String,
    pub phase: PrPhase,
    pub pr: Option<PrDisplayMetadata>,
    pub import_id: Option<String>,
    pub import_digest: Option<String>,
    pub files: Vec<PrFileLink>,
    pub seeded_thread_ids: Vec<ThreadId>,
    pub viewed_files: HashMap<FileId, PrViewedFile>,
}

impl std::fmt::Debug for PrReviewState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PrReviewState")
            .field("identity", &self.identity)
            .field("secret", &"[redacted]")
            .field("phase", &self.phase)
            .field("viewed_files", &self.viewed_files)
            .finish_non_exhaustive()
    }
}

impl PrReviewState {
    pub fn new(identity: GithubPrUrl, secret: String) -> Self {
        Self {
            identity,
            secret,
            phase: PrPhase::Loading,
            pr: None,
            import_id: None,
            import_digest: None,
            files: Vec::new(),
            seeded_thread_ids: Vec::new(),
            viewed_files: HashMap::new(),
        }
    }

    pub fn snapshot(&self) -> PrSessionSnapshot {
        let mut viewed_files = self.viewed_files.values().cloned().collect::<Vec<_>>();
        viewed_files.sort_by(|left, right| left.file_id.0.cmp(&right.file_id.0));
        PrSessionSnapshot {
            phase: self.phase,
            url: self.identity.canonical_url().to_string(),
            demo: false,
            pr: self.pr.clone(),
            files: self.files.clone(),
            viewed_files,
        }
    }
}
