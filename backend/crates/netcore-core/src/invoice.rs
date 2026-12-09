//! Invoices: numbering, totals, partial payments and status transitions.

use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, CoreResult};
use crate::money::Money;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvoiceLine {
    pub description: String,
    pub quantity: u32,
    pub unit_price: Money,
}

impl InvoiceLine {
    pub fn total(&self) -> CoreResult<Money> {
        self.unit_price.mul_qty(self.quantity)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvoiceStatus {
    Draft,
    Issued,
    PartiallyPaid,
    Paid,
    Overdue,
    Void,
}

impl InvoiceStatus {
    pub fn accepts_payment(self) -> bool {
        matches!(self, Self::Issued | Self::PartiallyPaid | Self::Overdue)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invoice {
    pub id: String,
    pub tenant_id: String,
    pub customer_id: String,
    pub number: String,
    pub currency: String,
    pub lines: Vec<InvoiceLine>,
    pub amount_paid: Money,
    pub status: InvoiceStatus,
    pub issue_date: NaiveDate,
    pub due_date: NaiveDate,
    pub subscription_id: Option<String>,
    pub notes: Option<String>,
}

impl Invoice {
    pub fn total(&self) -> CoreResult<Money> {
        self.lines
            .iter()
            .try_fold(Money::ZERO, |acc, line| acc.checked_add(line.total()?))
    }

    pub fn balance(&self) -> CoreResult<Money> {
        self.total()?.checked_sub(self.amount_paid)
    }

    pub fn issue(&mut self, today: NaiveDate) -> CoreResult<()> {
        if self.status != InvoiceStatus::Draft {
            return Err(CoreError::InvalidTransition {
                from: format!("{:?}", self.status),
                to: "Issued".into(),
            });
        }
        if self.lines.is_empty() {
            return Err(CoreError::Validation("invoice has no lines".into()));
        }
        let total = self.total()?;
        if total.cents() <= 0 {
            return Err(CoreError::Validation(
                "invoice total must be greater than zero".into(),
            ));
        }
        if self.due_date < today {
            return Err(CoreError::Validation("due date precedes issue date".into()));
        }
        self.issue_date = today;
        self.status = InvoiceStatus::Issued;
        Ok(())
    }

    /// Record a verified payment against this invoice.
    ///
    /// The caller is responsible for having confirmed the payment server-side.
    /// This method enforces arithmetic and state rules only.
    pub fn apply_payment(&mut self, amount: Money) -> CoreResult<Money> {
        if !self.status.accepts_payment() {
            return Err(CoreError::InvoiceNotOpen(format!("{:?}", self.status)));
        }
        if amount.is_negative() || amount.is_zero() {
            return Err(CoreError::Validation(
                "payment amount must be positive".into(),
            ));
        }
        let balance = self.balance()?;
        if amount > balance {
            return Err(CoreError::Overpayment(amount.checked_sub(balance)?));
        }
        self.amount_paid = self.amount_paid.checked_add(amount)?;
        self.status = if self.balance()?.is_zero() {
            InvoiceStatus::Paid
        } else {
            InvoiceStatus::PartiallyPaid
        };
        self.balance()
    }

    pub fn mark_overdue(&mut self, today: NaiveDate) {
        if self.status.accepts_payment()
            && today > self.due_date
            && !self.balance().unwrap_or(Money::ZERO).is_zero()
        {
            self.status = InvoiceStatus::Overdue;
        }
    }

    pub fn void(&mut self) {
        self.status = InvoiceStatus::Void;
    }
}

/// Monotonic invoice numbering, scoped per tenant and per month.
///
/// Format: `NC-{YYYYMM}-{000001}`. The database enforces a unique index on
/// `(tenant_id, number)` so a race can never produce duplicates.
#[derive(Debug, Clone)]
pub struct InvoiceSequence {
    prefix: String,
    year_month: String,
    next: u64,
}

impl InvoiceSequence {
    pub fn new(prefix: &str, today: NaiveDate, starting_at: u64) -> Self {
        Self {
            prefix: prefix.to_string(),
            year_month: format!("{:04}{:02}", today.year(), today.month()),
            next: starting_at.max(1),
        }
    }

    pub fn next_number(&mut self) -> String {
        let n = self.next;
        self.next += 1;
        format!("{}-{}-{:06}", self.prefix, self.year_month, n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn invoice() -> Invoice {
        Invoice {
            id: "inv-1".into(),
            tenant_id: "t-1".into(),
            customer_id: "c-1".into(),
            number: "NC-202612-000001".into(),
            currency: "KES".into(),
            lines: vec![
                InvoiceLine {
                    description: "Home 10M — Dec 2026".into(),
                    quantity: 1,
                    unit_price: Money(250_000),
                },
                InvoiceLine {
                    description: "Installation".into(),
                    quantity: 2,
                    unit_price: Money(50_000),
                },
            ],
            amount_paid: Money::ZERO,
            status: InvoiceStatus::Draft,
            issue_date: date(2026, 12, 1),
            due_date: date(2026, 12, 7),
            subscription_id: Some("s-1".into()),
            notes: None,
        }
    }

    #[test]
    fn totals_use_integer_arithmetic() {
        let inv = invoice();
        assert_eq!(inv.total().unwrap(), Money(350_000));
    }

    #[test]
    fn issue_requires_lines_and_a_future_due_date() {
        let mut inv = invoice();
        inv.issue(date(2026, 12, 1)).unwrap();
        assert_eq!(inv.status, InvoiceStatus::Issued);

        let mut empty = invoice();
        empty.lines.clear();
        assert!(empty.issue(date(2026, 12, 1)).is_err());

        let mut late = invoice();
        late.due_date = date(2026, 11, 1);
        assert!(late.issue(date(2026, 12, 1)).is_err());
    }

    #[test]
    fn partial_then_full_payment() {
        let mut inv = invoice();
        inv.issue(date(2026, 12, 1)).unwrap();
        let remaining = inv.apply_payment(Money(100_000)).unwrap();
        assert_eq!(remaining, Money(250_000));
        assert_eq!(inv.status, InvoiceStatus::PartiallyPaid);

        let remaining = inv.apply_payment(Money(250_000)).unwrap();
        assert_eq!(remaining, Money::ZERO);
        assert_eq!(inv.status, InvoiceStatus::Paid);
    }

    #[test]
    fn overpayment_is_rejected_not_clamped() {
        let mut inv = invoice();
        inv.issue(date(2026, 12, 1)).unwrap();
        let err = inv.apply_payment(Money(400_000)).unwrap_err();
        assert!(matches!(err, CoreError::Overpayment(_)));
        assert_eq!(inv.amount_paid, Money::ZERO);
    }

    #[test]
    fn paid_invoice_is_closed_to_further_payment() {
        let mut inv = invoice();
        inv.issue(date(2026, 12, 1)).unwrap();
        inv.apply_payment(Money(350_000)).unwrap();
        assert!(inv.apply_payment(Money(1)).is_err());
    }

    #[test]
    fn overdue_marks_only_unpaid_invoices() {
        let mut inv = invoice();
        inv.issue(date(2026, 12, 1)).unwrap();
        inv.mark_overdue(date(2026, 12, 8));
        assert_eq!(inv.status, InvoiceStatus::Overdue);

        inv.apply_payment(Money(350_000)).unwrap();
        inv.mark_overdue(date(2026, 12, 9));
        assert_eq!(inv.status, InvoiceStatus::Paid);
    }

    #[test]
    fn numbering_is_monotonic_and_month_scoped() {
        let mut seq = InvoiceSequence::new("NC", date(2026, 12, 1), 1);
        assert_eq!(seq.next_number(), "NC-202612-000001");
        assert_eq!(seq.next_number(), "NC-202612-000002");
        let mut seq2 = InvoiceSequence::new("NC", date(2027, 1, 1), 1);
        assert_eq!(seq2.next_number(), "NC-202701-000001");
    }
}
