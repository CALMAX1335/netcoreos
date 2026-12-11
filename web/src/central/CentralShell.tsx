import { NavLink, Outlet } from "react-router-dom";
import { useCentralAuth } from "./auth";
import { Badge } from "../components/ui";

const nav = [
  { to: "/", label: "Overview", end: true },
  { to: "/businesses", label: "Businesses" },
  { to: "/plans", label: "Plans" },
  { to: "/licences", label: "Licences" },
  { to: "/billing", label: "Billing" },
  { to: "/payments", label: "Payments" },
  { to: "/routers", label: "Routers" },
  { to: "/support", label: "Support" },
  { to: "/users", label: "Users" },
  { to: "/audit", label: "Audit" },
  { to: "/settings", label: "Settings" },
];

function uptime(seconds: number): string {
  if (seconds < 60) return `${seconds}s`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h ${Math.floor((seconds % 3600) / 60)}m`;
  return `${Math.floor(seconds / 86400)}d ${Math.floor((seconds % 86400) / 3600)}h`;
}

export default function CentralShell() {
  const { me, logout } = useCentralAuth();

  return (
    <div className="flex min-h-full bg-canvas">
      <aside className="hidden w-64 shrink-0 flex-col bg-deep px-4 py-5 lg:flex">
        <div className="mb-8 flex items-center gap-2.5 px-2">
          <img src="/brand/mark.svg" alt="" className="h-8 w-8" />
          <div className="leading-tight">
            <div className="text-sm font-semibold tracking-wide text-white">NETCORE</div>
            <div className="text-[10px] uppercase tracking-[0.2em] text-cyan">Central</div>
          </div>
        </div>
        <nav className="flex flex-1 flex-col gap-1 overflow-y-auto scroll-thin">
          {nav.map((item) => (
            <NavLink
              key={item.to}
              to={item.to}
              end={item.end}
              className={({ isActive }) =>
                `rounded-md px-3 py-2 text-sm transition ${
                  isActive
                    ? "bg-electric/15 text-cyan"
                    : "text-white/70 hover:bg-white/5 hover:text-white"
                }`
              }
            >
              {item.label}
            </NavLink>
          ))}
        </nav>
        <div className="mt-6 rounded-md bg-white/5 p-3 text-xs text-white/60">
          <div className="mb-2 flex items-center justify-between gap-2">
            <span>Scope</span>
            <Badge value={me?.scope ?? "platform"} />
          </div>
          {me?.business && (
            <div className="truncate text-white/70" title={me.business.name}>
              {me.business.name}
            </div>
          )}
          <div className="mt-1">Central v{me?.version}</div>
          <div>up {uptime(me?.uptime_secs ?? 0)}</div>
        </div>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex items-center justify-between gap-4 border-b border-line bg-white px-5 py-3">
          <div className="flex items-center gap-3 lg:hidden">
            <img src="/brand/mark.svg" alt="" className="h-7 w-7" />
            <span className="font-semibold text-navy">NetCore Central</span>
          </div>
          <div className="hidden items-center gap-2 text-sm text-muted lg:flex">
            <span className="h-2 w-2 rounded-full bg-success" />
            {me?.scope === "platform"
              ? "Platform operator"
              : `Business account · ${me?.business?.name ?? "unresolved"}`}
          </div>
          <div className="flex items-center gap-3">
            <div className="text-right">
              <div className="text-sm font-medium text-ink">{me?.user.username}</div>
              <div className="text-xs text-muted">{me?.user.role.replace(/_/g, " ")}</div>
            </div>
            <button
              onClick={() => void logout()}
              className="rounded-md border border-line px-3 py-1.5 text-sm text-ink hover:border-danger hover:text-danger"
            >
              Sign out
            </button>
          </div>
        </header>

        <nav className="flex gap-1 overflow-x-auto border-b border-line bg-white px-3 py-2 lg:hidden">
          {nav.map((item) => (
            <NavLink
              key={item.to}
              to={item.to}
              end={item.end}
              className={({ isActive }) =>
                `whitespace-nowrap rounded-md px-3 py-1.5 text-sm ${
                  isActive ? "bg-electric/10 text-electric" : "text-muted"
                }`
              }
            >
              {item.label}
            </NavLink>
          ))}
        </nav>

        <main className="flex-1 px-5 py-6 lg:px-8">
          <Outlet />
        </main>
      </div>
    </div>
  );
}
