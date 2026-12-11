/** Typed client for NetCore Central.
 *
 *  Central is a separate service from the router agent, often on a different
 *  host, so the console keeps its own endpoint and its own session token. The
 *  endpoint is operator-supplied and stored locally: there is no default
 *  production host to invent, and no request is ever served from mock data.
 */

export const API_BASE_KEY = "netcore.central.api";
export const TOKEN_KEY = "netcore.central.token";

const FALLBACK_BASE = "http://127.0.0.1:9090";

export class ApiError extends Error {
  status: number;
  code: string;
  constructor(status: number, code: string, message: string) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

/** Accepts `host`, `http://host`, or a path prefix behind a proxy. Returns ""
 *  when the value cannot be an HTTP origin. */
export function normalizeBase(raw: string): string {
  const trimmed = raw.trim().replace(/\/+$/, "");
  if (!trimmed) return "";
  const withScheme = /^[a-z][a-z0-9+.-]*:\/\//i.test(trimmed)
    ? trimmed
    : `http://${trimmed}`;
  try {
    const url = new URL(withScheme);
    if (url.protocol !== "http:" && url.protocol !== "https:") return "";
    return `${url.protocol}//${url.host}${url.pathname.replace(/\/+$/, "")}`;
  } catch {
    return "";
  }
}

export function getApiBase(): string {
  const stored = localStorage.getItem(API_BASE_KEY);
  if (stored) {
    const normalized = normalizeBase(stored);
    if (normalized) return normalized;
  }
  const fromEnv = import.meta.env.VITE_CENTRAL_API as string | undefined;
  return (fromEnv && normalizeBase(fromEnv)) || FALLBACK_BASE;
}

/** Changing the endpoint invalidates the session: a token minted by one
 *  Central must never be sent to another. */
export function setApiBase(base: string): string {
  const normalized = normalizeBase(base);
  if (!normalized) return "";
  const previous = localStorage.getItem(API_BASE_KEY);
  localStorage.setItem(API_BASE_KEY, normalized);
  if (previous !== normalized) setToken(null);
  return normalized;
}

export function getToken(): string | null {
  return sessionStorage.getItem(TOKEN_KEY);
}

export function setToken(token: string | null) {
  if (token) sessionStorage.setItem(TOKEN_KEY, token);
  else sessionStorage.removeItem(TOKEN_KEY);
}

export type CentralRole =
  | "platform_owner"
  | "platform_support"
  | "business_owner"
  | "business_admin"
  | "network_technician"
  | "finance_officer"
  | "read_only"
  | "router_admin";

export interface CentralUser {
  id: string;
  username: string;
  role: CentralRole;
}

export interface CentralBusinessRef {
  id: string;
  name: string;
  status: string;
}

export interface CentralMe {
  user: CentralUser;
  scope: "platform" | "business";
  business: CentralBusinessRef | null;
  version: string;
  uptime_secs: number;
}

async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
  const base = getApiBase();
  const headers = new Headers(init.headers);
  const token = getToken();
  if (token) headers.set("Authorization", `Bearer ${token}`);
  if (init.body && !headers.has("Content-Type")) {
    headers.set("Content-Type", "application/json");
  }
  let res: Response;
  try {
    res = await fetch(`${base}/api/v1${path}`, { ...init, headers });
  } catch {
    throw new ApiError(
      0,
      "unreachable",
      `Cannot reach Central at ${base}. Check the service address and that the service is running.`,
    );
  }
  const text = await res.text();
  let body: unknown = null;
  if (text) {
    try {
      body = JSON.parse(text);
    } catch {
      body = text;
    }
  }
  if (!res.ok) {
    const err = (body as { error?: { code?: string; message?: string } } | null)?.error;
    if (res.status === 401) setToken(null);
    throw new ApiError(
      res.status,
      err?.code ?? "request_failed",
      err?.message ?? `Request failed (${res.status})`,
    );
  }
  return body as T;
}

export const centralApi = {
  get: <T>(path: string) => request<T>(path),
  post: <T>(path: string, body?: unknown) =>
    request<T>(path, {
      method: "POST",
      body: body === undefined ? undefined : JSON.stringify(body),
    }),
  patch: <T>(path: string, body: unknown) =>
    request<T>(path, { method: "PATCH", body: JSON.stringify(body) }),
  put: <T>(path: string, body: unknown) =>
    request<T>(path, { method: "PUT", body: JSON.stringify(body) }),
};

export function formatMoney(cents: number, currency = "KES"): string {
  try {
    return new Intl.NumberFormat("en-KE", {
      style: "currency",
      currency,
      maximumFractionDigits: 0,
    }).format(cents / 100);
  } catch {
    return `${currency} ${(cents / 100).toFixed(0)}`;
  }
}

/** KES input to minor units. Returns null for anything that is not a
 *  non-negative number, so a form can refuse rather than round silently. */
export function kesToCents(value: string): number | null {
  const trimmed = value.trim();
  if (!/^\d+(\.\d{1,2})?$/.test(trimmed)) return null;
  return Math.round(Number(trimmed) * 100);
}

export function shortId(id: string): string {
  return id.length <= 14 ? id : `${id.slice(0, 12)}…`;
}

export function downloadJson(filename: string, value: unknown) {
  const blob = new Blob([JSON.stringify(value, null, 2)], {
    type: "application/json",
  });
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = filename;
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  URL.revokeObjectURL(url);
}
