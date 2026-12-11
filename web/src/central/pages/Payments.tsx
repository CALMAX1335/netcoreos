import { useEffect, useState } from "react";
import { centralApi, formatMoney } from "../api";
import type { PaymentRow } from "../types";
import { formatDate } from "../../api";
import { Card, Empty, ErrorBox, PageHeader, Table, Td } from "../../components/ui";

export default function Payments() {
  const [rows, setRows] = useState<PaymentRow[]>([]);
  const [error, setError] = useState<unknown>(null);

  useEffect(() => {
    centralApi
      .get<{ payments: PaymentRow[] }>("/payments?limit=200")
      .then((r) => setRows(r.payments))
      .catch((err) => setError(err));
  }, []);

  return (
    <div>
      <PageHeader
        title="Payments"
        subtitle="Receipts recorded against platform invoices."
      />
      <ErrorBox error={error} />
      <Card title="Receipts" className="mt-4">
        {rows.length === 0 ? (
          <Empty>No platform payments recorded.</Empty>
        ) : (
          <Table head={["Receipt", "Invoice", "Business", "Amount", "Method", "Reference", "Paid"]}>
            {rows.map((p) => (
              <tr key={p.id}>
                <Td mono>{p.receipt_number}</Td>
                <Td mono>{p.invoice_number}</Td>
                <Td>{p.business_name}</Td>
                <Td mono>{formatMoney(p.amount_cents)}</Td>
                <Td>{p.method}</Td>
                <Td mono>{p.reference ?? "—"}</Td>
                <Td>{formatDate(p.paid_at)}</Td>
              </tr>
            ))}
          </Table>
        )}
      </Card>
      <p className="mt-4 text-xs text-muted">
        Only manually verified payments appear here. A gateway payment would carry its own
        confirmation reference and is not recorded by this service.
      </p>
    </div>
  );
}
