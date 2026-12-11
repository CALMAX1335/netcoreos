import type { ButtonHTMLAttributes, InputHTMLAttributes, ReactNode } from "react";

export function Card({
  title,
  actions,
  children,
  className = "",
}: {
  title?: string;
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <section
      className={`rounded-card border border-line bg-white shadow-panel ${className}`}
    >
      {(title || actions) && (
        <header className="flex items-center justify-between gap-3 border-b border-line px-5 py-3">
          {title && <h2 className="text-sm font-semibold text-navy">{title}</h2>}
          {actions}
        </header>
      )}
      <div className="p-5">{children}</div>
    </section>
  );
}

export function PageHeader({
  title,
  subtitle,
  actions,
}: {
  title: string;
  subtitle?: string;
  actions?: ReactNode;
}) {
  return (
    <div className="mb-6 flex flex-wrap items-end justify-between gap-3">
      <div>
        <h1 className="text-2xl font-semibold tracking-tight text-navy">{title}</h1>
        {subtitle && <p className="mt-1 text-sm text-muted">{subtitle}</p>}
      </div>
      {actions}
    </div>
  );
}

export function Button({
  variant = "primary",
  className = "",
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "primary" | "ghost" | "danger";
}) {
  const base =
    "inline-flex items-center justify-center gap-2 rounded-md px-3.5 py-2 text-sm font-medium transition disabled:cursor-not-allowed disabled:opacity-50";
  const styles = {
    primary: "bg-electric text-white hover:bg-[#0F63D6]",
    ghost: "border border-line bg-white text-ink hover:border-electric hover:text-electric",
    danger: "bg-danger text-white hover:bg-[#B93A3A]",
  }[variant];
  return <button className={`${base} ${styles} ${className}`} {...props} />;
}

export function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: ReactNode;
}) {
  return (
    <label className="block">
      <span className="mb-1.5 block text-xs font-medium uppercase tracking-wide text-muted">
        {label}
      </span>
      {children}
      {hint && <span className="mt-1 block text-xs text-muted">{hint}</span>}
    </label>
  );
}

export function Input(props: InputHTMLAttributes<HTMLInputElement>) {
  return (
    <input
      {...props}
      className={`w-full rounded-md border border-line bg-white px-3 py-2 text-sm text-ink placeholder:text-muted/70 focus:border-electric focus:outline-none ${props.className ?? ""}`}
    />
  );
}

export function Select({
  value,
  onChange,
  children,
}: {
  value: string;
  onChange: (v: string) => void;
  children: ReactNode;
}) {
  return (
    <select
      value={value}
      onChange={(e) => onChange(e.target.value)}
      className="w-full rounded-md border border-line bg-white px-3 py-2 text-sm text-ink focus:border-electric focus:outline-none"
    >
      {children}
    </select>
  );
}

const badgeTone: Record<string, string> = {
  active: "bg-success/10 text-success",
  paid: "bg-success/10 text-success",
  confirmed: "bg-success/10 text-success",
  resolved: "bg-success/10 text-success",
  in_grace: "bg-warning/10 text-[#9A6B00]",
  up: "bg-success/10 text-success",
  grace: "bg-warning/10 text-[#9A6B00]",
  pending: "bg-warning/10 text-[#9A6B00]",
  open: "bg-warning/10 text-[#9A6B00]",
  pending_verification: "bg-warning/10 text-[#9A6B00]",
  partially_paid: "bg-warning/10 text-[#9A6B00]",
  overdue: "bg-danger/10 text-danger",
  invalid: "bg-danger/10 text-danger",
  suspended: "bg-danger/10 text-danger",
  expired: "bg-danger/10 text-danger",
  revoked: "bg-danger/10 text-danger",
  down: "bg-danger/10 text-danger",
  cancelled: "bg-muted/10 text-muted",
  closed: "bg-muted/10 text-muted",
  void: "bg-muted/10 text-muted",
  draft: "bg-muted/10 text-muted",
  unused: "bg-electric/10 text-electric",
  issued: "bg-electric/10 text-electric",
  professional: "bg-electric/10 text-electric",
  enterprise: "bg-navy/10 text-navy",
  community: "bg-muted/10 text-muted",
  platform_owner: "bg-cyan/10 text-[#00758A]",
  platform_support: "bg-cyan/10 text-[#00758A]",
};

export function Badge({ value }: { value: string | null | undefined }) {
  if (!value) return null;
  const tone = badgeTone[value] ?? "bg-muted/10 text-muted";
  return (
    <span
      className={`inline-flex rounded-full px-2 py-0.5 text-xs font-medium ${tone}`}
    >
      {value.replace(/_/g, " ")}
    </span>
  );
}

export function Empty({ children }: { children: ReactNode }) {
  return (
    <div className="rounded-md border border-dashed border-line px-4 py-8 text-center text-sm text-muted">
      {children}
    </div>
  );
}

export function ErrorBox({ error }: { error: unknown }) {
  if (!error) return null;
  const message = error instanceof Error ? error.message : String(error);
  return (
    <div className="rounded-md border border-danger/30 bg-danger/5 px-3 py-2 text-sm text-danger">
      {message}
    </div>
  );
}

export function Spinner({ label = "Loading" }: { label?: string }) {
  return (
    <div className="flex items-center gap-3 text-sm">
      <span className="h-4 w-4 animate-spin rounded-full border-2 border-current border-t-transparent" />
      <span>{label}</span>
    </div>
  );
}

export function Table({
  head,
  children,
}: {
  head: string[];
  children: ReactNode;
}) {
  return (
    <div className="overflow-x-auto scroll-thin">
      <table className="w-full border-collapse text-sm">
        <thead>
          <tr className="border-b border-line text-left text-xs uppercase tracking-wide text-muted">
            {head.map((h) => (
              <th key={h} className="px-3 py-2 font-medium">
                {h}
              </th>
            ))}
          </tr>
        </thead>
        <tbody className="divide-y divide-line">{children}</tbody>
      </table>
    </div>
  );
}

export function Td({
  children,
  mono = false,
  className = "",
}: {
  children: ReactNode;
  mono?: boolean;
  className?: string;
}) {
  return (
    <td className={`px-3 py-2 align-middle ${mono ? "font-mono text-xs" : ""} ${className}`}>
      {children}
    </td>
  );
}
