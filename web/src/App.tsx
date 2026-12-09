import { Navigate, Route, Routes } from "react-router-dom";
import { useAuth } from "./auth";
import Shell from "./components/Shell";
import Login from "./pages/Login";
import Overview from "./pages/Overview";
import Network from "./pages/Network";
import Subscribers from "./pages/Subscribers";
import Billing from "./pages/Billing";
import System from "./pages/System";
import { Spinner } from "./components/ui";

export default function App() {
  const { me, loading } = useAuth();

  if (loading) {
    return (
      <div className="grid h-full place-items-center bg-deep text-cyan">
        <Spinner label="Connecting to the router" />
      </div>
    );
  }

  if (!me) return <Login />;

  return (
    <Routes>
      <Route element={<Shell />}>
        <Route index element={<Overview />} />
        <Route path="network" element={<Network />} />
        <Route path="subscribers" element={<Subscribers />} />
        <Route path="billing" element={<Billing />} />
        <Route path="system" element={<System />} />
        <Route path="*" element={<Navigate to="/" replace />} />
      </Route>
    </Routes>
  );
}
