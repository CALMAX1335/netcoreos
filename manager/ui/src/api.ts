import { invoke } from "@tauri-apps/api/core";

export type Router = {
  id: string;
  name: string;
  base_url: string;
};

export type RouterList = {
  routers: Router[];
  warning: string | null;
};

export type Health = {
  status: string;
  product: string;
  version: string;
};

export type LoginUser = {
  id: string;
  username: string;
  role: string;
};

export type LoginView = {
  user: LoginUser;
  expires_at: number;
};

export type LicenseState = {
  valid: boolean;
  in_grace: boolean;
  verified: boolean;
  id: string | null;
  expires_at: string | null;
};

export type Counts = {
  customers: number;
  active_subscriptions: number;
  hotspot_sessions: number;
  pppoe_sessions: number;
};

export type SystemSummary = {
  hostname: string;
  model: string;
  kernel: string;
  uptime_secs: number;
  load_1m: number;
  load_5m: number;
  load_15m: number;
  mem_total_kb: number;
  mem_available_kb: number;
  storage_total_kb: number;
  storage_free_kb: number;
  wan_ip: string | null;
  system: string;
};

export type Status = {
  system: SystemSummary;
  adapter: string;
  version: string;
  api_uptime_secs: number;
  edition: string;
  license: LicenseState;
  counts: Counts;
  revenue_today_cents: number;
  outstanding_cents: number;
};

export type License = {
  edition: string;
  license_id: string | null;
  business_id: string | null;
  features: string[];
  routers_max: number;
  admins_max: number;
  expires_at: string | null;
  commercial_valid: boolean;
  in_grace: boolean;
  signature_verified: boolean;
  core_features_always_on: boolean;
};

export const listRouters = () => invoke<RouterList>("list_routers");

export const addRouter = (name: string, baseUrl: string) =>
  invoke<Router>("add_router", { name, baseUrl });

export const removeRouter = (id: string) => invoke<void>("remove_router", { id });

export const probeRouter = (id: string) => invoke<Health>("probe_router", { id });

export const login = (id: string, username: string, password: string) =>
  invoke<LoginView>("login", { id, username, password });

export const routerStatus = (id: string) => invoke<Status>("router_status", { id });

export const routerLicense = (id: string) => invoke<License>("router_license", { id });

export const logout = (id: string) => invoke<void>("logout", { id });

export const openConsole = (id: string) => invoke<void>("open_console", { id });
