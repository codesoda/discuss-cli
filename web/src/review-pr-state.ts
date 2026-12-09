// Wire shape from src/pr/session.rs::PrSessionSnapshot. Optional fields are omitted by serde.
export type PrPhase = 'loading' | 'reviewing' | 'preparing' | 'editing' | 'confirming' | 'publishing' | 'failed' | 'published';
export type PrReviewAction = 'approve' | 'requestChanges' | 'commentOnly';
export type PrDestination =
  | { kind: 'newInlineComment'; path: string; line: number; side: 'LEFT' | 'RIGHT'; approximate?: boolean }
  | { kind: 'existingReviewThread'; rootCommentId: number }
  | { kind: 'none'; reason: string };
export type PrDraftItem = {
  id: string;
  sourceThreadId: string;
  include: boolean;
  text: string;
  publishable: boolean;
  completed: boolean;
  destination: PrDestination;
};
export type PrDraft = {
  draftId: string;
  revision: number;
  action: PrReviewAction;
  summary: string;
  summaryPending: boolean;
  reviewCompleted: boolean;
  items: PrDraftItem[];
};
export type PrDisplay = {
  owner: string;
  repo: string;
  number: number;
  url: string;
  title: string;
  state: 'OPEN' | 'CLOSED' | 'MERGED';
  author: string;
  baseRef: string;
  headRef: string;
  headSha: string;
  isDraft: boolean;
};
export type PrFileLink = { key: string; fileId: string; path: string };
export type PrViewedFile = { fileId: string; viewedAt: string; headSha: string };
export type PrPublicationResult = {
  requestId: string;
  status: 'succeeded' | 'failed';
  review?: { id?: number; url: string };
  replies: { operationId: string; rootCommentId: number; id?: number; url: string }[];
  completedOperations: string[];
  unknownOperations: string[];
  error?: { code: string; message: string };
};
export type PrSession = {
  phase: PrPhase;
  url: string;
  demo?: boolean;
  pr?: PrDisplay;
  files: PrFileLink[];
  viewedFiles: PrViewedFile[];
  draft?: PrDraft;
  publicationResult?: PrPublicationResult;
};

/** A file is viewed only for the head that supplied the current diff. */
export function viewedForHead(session: PrSession | null | undefined, fileId: string): PrViewedFile | undefined {
  if (!session?.pr || !session.files.some(file => file.fileId === fileId)) return undefined;
  return session.viewedFiles.find(file => file.fileId === fileId && file.headSha === session.pr?.headSha);
}

/** The caller supplies file IDs in the exact order rendered in the tree. */
export function nextUnviewed(treeOrder: readonly string[], activeFileId: string | null, session: PrSession | null | undefined): string | null {
  if (!session?.pr) return null;
  const known = new Set(session.files.map(file => file.fileId));
  const index = activeFileId === null ? -1 : treeOrder.indexOf(activeFileId);
  if (activeFileId !== null && index < 0) return null;
  for (let i = index + 1; i < treeOrder.length; i++) {
    const id = treeOrder[i];
    if (known.has(id) && !viewedForHead(session, id)) return id;
  }
  return null;
}
