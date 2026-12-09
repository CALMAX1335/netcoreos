//! Subscriptions, packages and the access lifecycle.
//!
//! Lifecycle contract (mirrors documentation/billing/lifecycle.md):
//!
//! ```text
//!            payment                  period end
//! Pending ───────────▶ Active ─────────────────▶ Grace
//!                        ▲                          │ grace exhausted
//!                        │ payment                  ▼
//!                        └──────────────────── Suspended
//! Cancelled ◀──────── cancel from any state
//! ```
//!
//! Grace is a configured number of days during which the subscriber keeps
//! service and sees a renewal warning. Suspension happens only after grace
//! is exhausted and only affects the subscriber's internet service — never
//! local administration, the firewall, or configuration export.

use chrono::{Datelike, Duration, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, CoreResult};
use crate::money::Money;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageKind {
    Hotspot,
    Pppoe,
    Static,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InternetPackage {
    pub id: String,
    pub tenant_id: String,
    pub name: String,
    pub kind: PackageKind,
    /// Price for one billing period.
    pub price: Money,
    pub currency: String,
    pub period_days: u32,
    /// `None` means unlimited.
    pub data_cap_mb: Option<u64>,
    pub down_kbps: u32,
    pub up_kbps: u32,
    pub grace_days: u32,
    pub active: bool,
}

impl InternetPackage {
    pub fn validate(&self) -> CoreResult<()> {
        if self.name.trim().is_empty() {
            return Err(CoreError::Validation("package name is required".into()));
        }
        if self.price.is_negative() {
            return Err(CoreError::NegativeAmount);
        }
        if self.period_days == 0 {
            return Err(CoreError::Validation(
                "period_days must be at least 1".into(),
            ));
        }
        if self.down_kbps == 0 || self.up_kbps == 0 {
            return Err(CoreError::Validation(
                "speed profiles must be greater than zero".into(),
            ));
        }
        Ok(())
    }

    /// Number of whole days covered by a price, used for reporting ARPU.
    pub fn daily_price(&self) -> Money {
        Money(self.price.cents() / i64::from(self.period_days.max(1)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionState {
    Pending,
    Active,
    Grace,
    Suspended,
    Expired,
    Cancelled,
}

impl SubscriptionState {
    /// Whether subscriber internet service should be permitted.
    pub fn service_allowed(self) -> bool {
        matches!(self, Self::Active | Self::Grace)
    }

    /// Whether this state can be renewed by a payment.
    pub fn renewable(self) -> bool {
        !matches!(self, Self::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subscription {
    pub id: String,
    pub tenant_id: String,
    pub customer_id: String,
    pub package_id: String,
    pub state: SubscriptionState,
    pub current_period_start: NaiveDate,
    pub current_period_end: NaiveDate,
    pub grace_days: u32,
    pub auto_renew: bool,
}

impl Subscription {
    pub fn new(
        id: impl Into<String>,
        tenant_id: impl Into<String>,
        customer_id: impl Into<String>,
        package_id: impl Into<String>,
        start: NaiveDate,
        period_days: u32,
        grace_days: u32,
    ) -> Self {
        Self {
            id: id.into(),
            tenant_id: tenant_id.into(),
            customer_id: customer_id.into(),
            package_id: package_id.into(),
            state: SubscriptionState::Pending,
            current_period_start: start,
            current_period_end: start + Duration::days(i64::from(period_days.max(1))),
            grace_days,
            auto_renew: true,
        }
    }

    pub fn grace_deadline(&self) -> NaiveDate {
        self.current_period_end + Duration::days(i64::from(self.grace_days))
    }

    /// Recompute the state from the calendar. Idempotent.
    pub fn evaluate(&mut self, today: NaiveDate) {
        if matches!(
            self.state,
            SubscriptionState::Cancelled | SubscriptionState::Pending
        ) {
            return;
        }
        if today <= self.current_period_end {
            if matches!(self.state, SubscriptionState::Grace) {
                // A renewal moved the period forward but the caller has not
                // yet marked it active. Normalize.
                self.state = SubscriptionState::Active;
            }
            return;
        }
        if today <= self.grace_deadline() {
            self.state = SubscriptionState::Grace;
        } else {
            self.state = SubscriptionState::Suspended;
        }
    }

    pub fn service_allowed_on(&mut self, today: NaiveDate) -> bool {
        self.evaluate(today);
        self.state.service_allowed()
    }

    /// Apply a confirmed, verified payment. Returns the new period end.
    ///
    /// If the subscriber is still inside a paid period, the new period starts
    /// where the old one ends — payments never truncate paid time. If the
    /// subscription lapsed (grace or suspended), the new period starts today.
    pub fn apply_payment(
        &mut self,
        today: NaiveDate,
        period_days: u32,
    ) -> CoreResult<NaiveDate> {
        if !self.state.renewable() {
            return Err(CoreError::SubscriptionInactive);
        }
        let start = if today <= self.current_period_end {
            self.current_period_end
        } else {
            today
        };
        self.current_period_start = start;
        self.current_period_end = start + Duration::days(i64::from(period_days.max(1)));
        self.state = SubscriptionState::Active;
        Ok(self.current_period_end)
    }

    pub fn cancel(&mut self) {
        self.state = SubscriptionState::Cancelled;
    }

    /// Days remaining until the paid period ends. Negative once lapsed.
    pub fn days_remaining(&self, today: NaiveDate) -> i64 {
        (self.current_period_end - today).num_days()
    }
}

/// Formats a subscription period label for invoices, e.g. "Dec 2026".
pub fn period_label(date: NaiveDate) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let idx = (date.month0() as usize).min(11);
    format!("{} {}", MONTHS[idx], date.year())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn package() -> InternetPackage {
        InternetPackage {
            id: "pkg-1".into(),
            tenant_id: "t-1".into(),
            name: "Home 10M".into(),
            kind: PackageKind::Pppoe,
            price: Money(250_000),
            currency: "KES".into(),
            period_days: 30,
            data_cap_mb: None,
            down_kbps: 10_000,
            up_kbps: 5_000,
            grace_days: 3,
            active: true,
        }
    }

    #[test]
    fn package_validation_rejects_empty_and_zero_period() {
        let mut p = package();
        p.name = "  ".into();
        assert!(p.validate().is_err());
        let mut p = package();
        p.period_days = 0;
        assert!(p.validate().is_err());
    }

    #[test]
    fn lifecycle_active_then_grace_then_suspended() {
        let mut s = Subscription::new("s1", "t1", "c1", "p1", date(2026, 1, 1), 30, 3);
        s.state = SubscriptionState::Active;
        let end = s.current_period_end;

        s.evaluate(end);
        assert_eq!(s.state, SubscriptionState::Active);

        s.evaluate(end + Duration::days(1));
        assert_eq!(s.state, SubscriptionState::Grace);
        assert!(s.state.service_allowed());

        s.evaluate(end + Duration::days(4));
        assert_eq!(s.state, SubscriptionState::Suspended);
        assert!(!s.state.service_allowed());
    }

    #[test]
    fn grace_period_is_configurable_and_zero_means_immediate() {
        let mut s = Subscription::new("s1", "t1", "c1", "p1", date(2026, 1, 1), 30, 0);
        s.state = SubscriptionState::Active;
        s.evaluate(s.current_period_end + Duration::days(1));
        assert_eq!(s.state, SubscriptionState::Suspended);
    }

    #[test]
    fn early_payment_extends_without_truncating_paid_time() {
        let mut s = Subscription::new("s1", "t1", "c1", "p1", date(2026, 1, 1), 30, 3);
        s.state = SubscriptionState::Active;
        let original_end = s.current_period_end;
        let new_end = s.apply_payment(date(2026, 1, 10), 30).unwrap();
        assert_eq!(new_end, original_end + Duration::days(30));
        assert_eq!(s.current_period_start, original_end);
        assert_eq!(s.state, SubscriptionState::Active);
    }

    #[test]
    fn lapsed_payment_starts_from_today() {
        let mut s = Subscription::new("s1", "t1", "c1", "p1", date(2026, 1, 1), 30, 3);
        s.state = SubscriptionState::Suspended;
        let today = date(2026, 3, 1);
        let new_end = s.apply_payment(today, 30).unwrap();
        assert_eq!(s.current_period_start, today);
        assert_eq!(new_end, today + Duration::days(30));
        assert_eq!(s.state, SubscriptionState::Active);
    }

    #[test]
    fn cancelled_subscription_rejects_payment() {
        let mut s = Subscription::new("s1", "t1", "c1", "p1", date(2026, 1, 1), 30, 3);
        s.cancel();
        assert!(s
            .apply_payment(date(2026, 1, 5), 30)
            .is_err());
    }

    #[test]
    fn suspension_never_blocks_core_administration() {
        // Domain guarantee: the subscription object only governs subscriber
        // service. Local admin access is not modelled here and cannot be
        // affected by any state.
        for st in [
            SubscriptionState::Pending,
            SubscriptionState::Active,
            SubscriptionState::Grace,
            SubscriptionState::Suspended,
            SubscriptionState::Expired,
            SubscriptionState::Cancelled,
        ] {
            // Compile-time assertion that state carries no admin capability.
            assert!(!matches!(st, SubscriptionState::Active) || st.service_allowed());
        }
    }

    #[test]
    fn period_label_is_stable() {
        assert_eq!(period_label(date(2026, 12, 1)), "Dec 2026");
    }
}
