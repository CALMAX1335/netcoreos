/** Entities exchanged with NetCore Central. Field names mirror the JSON the
 *  service returns; nothing here is inferred from a mock. */

export interface Dashboard {
  scope: "platform" | "business";
  businesses: number;
  active_subscriptions: number;
  mrr_cents: number;
  outstanding_cents: number;
  routers_total: number;
  routers_online: number;
  open_tickets: number;
  generated_at: string;
}

export interface BusinessRow {
  id: string;
  name: string;
  business_type: string;
  country: string;
  contact_person: string;
  email: string;
  phone: string;
  status: string;
  created_at: string;
  active_subscriptions: number;
  routers: number;
}

export interface BusinessDetail {
  business: {
    id: string;
    name: string;
    business_type: string;
    reg_number: string | null;
    country: string;
    contact_person: string;
    email: string;
    phone: string;
    address: string | null;
    status: string;
    created_at: string;
  };
  subscriptions: {
    id: string;
    plan_id: string;
    plan_name: string;
    edition: string;
    status: string;
    billing_period: string;
    started_at: string;
    current_period_end: string;
  }[];
  license: {
    id: string;
    plan_id: string;
    edition: string;
    status: string;
    issued_at: string;
    expires_at: string | null;
  } | null;
  routers: {
    id: string;
    installation_id: string;
    name: string;
    version: string | null;
    status: string;
    last_seen_at: string | null;
  }[];
}

export interface Plan {
  id: string;
  name: string;
  edition: "community" | "professional" | "enterprise";
  price_monthly_cents: number;
  price_quarterly_cents: number;
  price_annual_cents: number;
  currency: string;
  routers_max: number;
  admins_max: number;
  sms_included: number;
  features: string[];
  support_level: string;
  active: boolean;
  created_at: string;
}

export interface LicenseRow {
  id: string;
  business_id: string;
  business_name: string;
  plan_id: string;
  plan_name: string;
  status: string;
  issued_at: string;
  expires_at: string | null;
  edition: string | null;
  features: string[] | null;
  routers_max: number | null;
}

export interface SignedLicense {
  license: {
    id: string;
    business_id: string;
    plan_id: string;
    claims: Record<string, unknown> & {
      business_id?: string;
      edition?: string;
      features?: string[];
      routers_max?: number;
      admins_max?: number;
      expires_at?: string | null;
    };
    signature: string;
    issued_at: string;
    expires_at: string | null;
    status: string;
  };
}

export interface Invoice {
  id: string;
  number: string;
  business_id: string;
  business_name: string;
  amount_cents: number;
  balance_cents: number;
  currency: string;
  status: string;
  issue_date: string;
  due_date: string;
  paid_cents: number;
  created_at: string;
}

export interface PlatformPayment {
  id: string;
  amount_cents: number;
  method: string;
  status: string;
  gateway: string | null;
  reference: string | null;
  paid_at: string;
  receipt_number: string;
}

export interface PaymentRow extends Omit<PlatformPayment, "status" | "gateway"> {
  business_id: string;
  business_name: string;
  invoice_id: string;
  invoice_number: string;
}

export interface RouterRow {
  id: string;
  business_id: string;
  business_name: string;
  installation_id: string;
  name: string;
  version: string | null;
  status: string;
  last_seen_at: string | null;
  created_at: string;
}

export interface TicketRow {
  id: string;
  business_id: string;
  business_name: string;
  subject: string;
  status: string;
  created_by: string;
  created_at: string;
  updated_at: string;
}

export interface TicketDetail {
  ticket: TicketRow & { body: string };
}

export interface UserRow {
  id: string;
  username: string;
  role: string;
  active: boolean;
  business_id: string | null;
  created_at: string;
  last_login_at: string | null;
}

export interface AuditEntry {
  id: string;
  business_id: string | null;
  actor: string;
  role: string;
  action: string;
  target: string | null;
  detail: string | null;
  ip: string | null;
  created_at: string;
}

export interface SettingRow {
  key: string;
  value: string;
  updated_at: string;
}
