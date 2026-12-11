import { useCallback, useEffect, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import { centralApi } from "../api";
import type { BusinessRow } from "../types";
import {
  Badge,
  Button,
  Card,
  Empty,
  ErrorBox,
  Field,
  Input,
  PageHeader,
  Select,
  Table,
  Td,
} from "../../components/ui";

interface NewBusinessForm {
  name: string;
  business_type: string;
  country: string;
  contact_person: string;
  email: string;
  phone: string;
  reg_number: string;
  address: string;
}

const blank: NewBusinessForm = {
  name: "",
  business_type: "isp",
  country: "KE",
  contact_person: "",
  email: "",
  phone: "",
  reg_number: "",
  address: "",
};

export default function Businesses() {
  const navigate = useNavigate();
  const [rows, setRows] = useState<BusinessRow[]>([]);
  const [search, setSearch] = useState("");
  const [status, setStatus] = useState("");
  const [creating, setCreating] = useState(false);
  const [form, setForm] = useState<NewBusinessForm>(blank);
  const [error, setError] = useState<unknown>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const query = new URLSearchParams({ limit: "200" });
      if (search.trim()) query.set("search", search.trim());
      if (status) query.set("status", status);
      const res = await centralApi.get<{ businesses: BusinessRow[] }>(
        `/businesses?${query.toString()}`,
      );
      setRows(res.businesses);
      setError(null);
    } catch (err) {
      setError(err);
    }
  }, [search, status]);

  useEffect(() => {
    const timer = window.setTimeout(() => void load(), 250);
    return () => window.clearTimeout(timer);
  }, [load]);

  function set<K extends keyof NewBusinessForm>(key: K, value: NewBusinessForm[K]) {
    setForm((f) => ({ ...f, [key]: value }));
  }

  async function create() {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const res = await centralApi.post<{ id: string }>("/businesses", {
        name: form.name,
        business_type: form.business_type,
        country: form.country,
        contact_person: form.contact_person,
        email: form.email,
        phone: form.phone,
        reg_number: form.reg_number || null,
        address: form.address || null,
      });
      setNotice(`Business created: ${form.name}. Open it to issue a licence.`);
      setForm(blank);
      setCreating(false);
      await load();
      void res;
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div>
      <PageHeader
        title="Businesses"
        subtitle="ISPs and operators licensed on this platform."
        actions={
          <Button variant="ghost" onClick={() => setCreating((v) => !v)}>
            {creating ? "Close" : "New business"}
          </Button>
        }
      />
      <ErrorBox error={error} />
      {notice && (
        <div className="mt-3 rounded-md border border-success/30 bg-success/5 px-3 py-2 text-sm text-success">
          {notice}
        </div>
      )}

      {creating && (
        <Card title="Register a business" className="mt-4">
          <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-3">
            <Field label="Name">
              <Input value={form.name} onChange={(e) => set("name", e.target.value)} />
            </Field>
            <Field label="Type" hint="For example isp, hotspot operator or reseller.">
              <Input
                value={form.business_type}
                onChange={(e) => set("business_type", e.target.value)}
              />
            </Field>
            <Field label="Country">
              <Input
                value={form.country}
                onChange={(e) => set("country", e.target.value)}
              />
            </Field>
            <Field label="Contact person">
              <Input
                value={form.contact_person}
                onChange={(e) => set("contact_person", e.target.value)}
              />
            </Field>
            <Field label="Email">
              <Input
                type="email"
                value={form.email}
                onChange={(e) => set("email", e.target.value)}
              />
            </Field>
            <Field label="Phone">
              <Input value={form.phone} onChange={(e) => set("phone", e.target.value)} />
            </Field>
            <Field label="Registration number" hint="Optional.">
              <Input
                value={form.reg_number}
                onChange={(e) => set("reg_number", e.target.value)}
              />
            </Field>
            <Field label="Address" hint="Optional.">
              <Input
                value={form.address}
                onChange={(e) => set("address", e.target.value)}
              />
            </Field>
          </div>
          <div className="mt-4">
            <Button
              onClick={() => void create()}
              disabled={
                busy ||
                !form.name.trim() ||
                !form.business_type.trim() ||
                !form.country.trim() ||
                !form.contact_person.trim() ||
                !form.email.includes("@") ||
                !form.phone.trim()
              }
            >
              {busy ? "Creating…" : "Create business"}
            </Button>
          </div>
        </Card>
      )}

      <Card title="Registered businesses" className="mt-4">
        <div className="mb-4 flex flex-wrap gap-3">
          <div className="min-w-56 flex-1">
            <Input
              placeholder="Search name, contact or email"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
          </div>
          <div className="w-48">
            <Select value={status} onChange={setStatus}>
              <option value="">Any status</option>
              <option value="active">active</option>
              <option value="pending_verification">pending verification</option>
              <option value="suspended">suspended</option>
              <option value="closed">closed</option>
            </Select>
          </div>
        </div>

        {rows.length === 0 ? (
          <Empty>No businesses match this filter.</Empty>
        ) : (
          <Table
            head={["Business", "Type", "Contact", "Country", "Subscriptions", "Routers", "Status", ""]}
          >
            {rows.map((b) => (
              <tr key={b.id}>
                <Td>
                  <Link
                    to={`/businesses/${b.id}`}
                    className="font-medium text-electric hover:underline"
                  >
                    {b.name}
                  </Link>
                </Td>
                <Td>{b.business_type}</Td>
                <Td>
                  <div>{b.contact_person}</div>
                  <div className="text-xs text-muted">{b.email}</div>
                </Td>
                <Td>{b.country}</Td>
                <Td mono>{b.active_subscriptions}</Td>
                <Td mono>{b.routers}</Td>
                <Td>
                  <Badge value={b.status} />
                </Td>
                <Td>
                  <button
                    className="text-xs text-electric hover:underline"
                    onClick={() => navigate(`/businesses/${b.id}`)}
                  >
                    open
                  </button>
                </Td>
              </tr>
            ))}
          </Table>
        )}
      </Card>
    </div>
  );
}
