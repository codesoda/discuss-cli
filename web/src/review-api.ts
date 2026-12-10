export class ReviewApiError extends Error {
  readonly status: number;
  readonly code: string | null;
  readonly responseData: unknown;

  constructor(message: string, status: number, code: string | null, responseData: unknown) {
    super(message);
    this.name = 'ReviewApiError';
    this.status = status;
    this.code = code;
    this.responseData = responseData;
  }
}

export async function reviewJson<T>(path: string, method = 'GET', body?: unknown): Promise<T> {
  const headers: Record<string, string> = { Accept: 'application/json' };
  if (body !== undefined) headers['Content-Type'] = 'application/json';
  const response = await fetch(path, {
    method,
    headers,
    ...(body !== undefined ? { body: JSON.stringify(body) } : {}),
  });
  const text = await response.text();
  let data: unknown = text || null;
  if (text) {
    try { data = JSON.parse(text); } catch { /* Keep plain text for error details. */ }
  }
  if (!response.ok) {
    const error = (data as { error?: { message?: unknown; code?: unknown } } | null)?.error;
    throw new ReviewApiError(
      typeof error?.message === 'string' && error.message ? error.message : `${method} ${path} returned ${response.status}`,
      response.status,
      typeof error?.code === 'string' ? error.code : null,
      data,
    );
  }
  return data as T;
}

export function threadApiPath(threadId: string, suffix = ''): string {
  return `/api/threads/${encodeURIComponent(threadId)}${suffix}`;
}
