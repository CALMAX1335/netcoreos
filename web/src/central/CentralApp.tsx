import { Navigate, Route, Routes } from "react-router-dom";
import { useCentralAuth } from "./auth";
import CentralShell from "./CentralShell";
import CentralLogin from "./Login";
import Overview from "./pages/Overview";
import Businesses from "./pages/Businesses";
import BusinessDetail from "./pages/BusinessDetail";
import Plans from "./pages/Plans";
import Licences from "./pages/Licences";
import Billing from "./pages/Billing";
import Payments from "./pages/Payments";
import Routers from "./pages/Routers";
import Support from "./pages/Support";
import Users from "./pages/Users";
import Audit from "./pages/Audit";
import Settings from "./pages/Settings";
import { Spinner } from "../components/ui";

export default function CentralApp() {
  const { me, loading } = useCentralAuth();

  if (loading) {
    return (
      <div className="grid h-full place-items-center bg-deep text-cyan">
        <Spinner label="Connecting to Central" />
      </div>
    );
  }

  if (!me) return <CentralLogin />;

  return (
    <Routes>
      <Route element={<CentralShell />}>
        <Route index element={<Overview />} />
        <Route path="businesses" element={<Businesses />} />
        <Route path="businesses/:id" element={<BusinessDetail />} />
        <Route path="plans" element={<Plans />} />
        <Route path="licences" element={<Licences />} />
        <Route path="billing" element={<Billing />} />
        <Route path="payments" element={<Payments />} />
        <Route path="routers" element={<Routers />} />
        <Route path="support" element={<Support />} />
        <Route path="users" element={<Users />} />
        <Route path="audit" element={<Audit />} />
        <Route path="settings" element={<Settings />} />
        <Route path="*" element={<Navigate to="/" replace />} />
      </Route>
    </Routes>
  );
}
