use std::fmt;

use serde::{Deserialize, Serialize};

/// All amounts are integer minor units (cents). Floating point is never used
/// for money anywhere in NetCore OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(transparent)]
pub struct Money(pub i64);

impl Money {
    pub const ZERO: Money = Money(0);

    pub fn from_cents(cents: i64) -> Self {
        Money(cents)
    }

    pub fn from_major(units: i64) -> Self {
        Money(units.saturating_mul(100))
    }

    pub fn cents(self) -> i64 {
        self.0
    }

    pub fn is_zero(self) -> bool {
        self.0 == 0
    }

    pub fn is_negative(self) -> bool {
        self.0 < 0
    }

    pub fn checked_add(self, other: Money) -> Result<Money, CoreError> {
        self.0
            .checked_add(other.0)
            .map(Money)
            .ok_or(CoreError::AmountOverflow)
    }

    pub fn checked_sub(self, other: Money) -> Result<Money, CoreError> {
        self.0
            .checked_sub(other.0)
            .map(Money)
            .ok_or(CoreError::AmountOverflow)
    }

    /// Multiply by a count, e.g. quantity of invoice line items.
    pub fn mul_qty(self, qty: u32) -> Result<Money, CoreError> {
        self.0
            .checked_mul(i64::from(qty))
            .map(Money)
            .ok_or(CoreError::AmountOverflow)
    }

    pub fn format(self, currency: &str) -> String {
        let sign = if self.0 < 0 { "-" } else { "" };
        let abs = self.0.abs();
        let major = abs / 100;
        let minor = abs % 100;
        format!("{sign}{currency} {major}.{minor:02}")
    }
}

impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:02}", self.0 / 100, self.0.abs() % 100)
    }
}

use crate::error::CoreError;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_without_float_rounding() {
        assert_eq!(Money(123_456).format("KES"), "KES 1234.56");
        assert_eq!(Money(-5).format("KES"), "-KES 0.05");
        assert_eq!(Money(0).format("USD"), "USD 0.00");
    }

    #[test]
    fn overflow_is_an_error_not_a_wrap() {
        assert!(Money(i64::MAX).checked_add(Money(1)).is_err());
        assert!(Money(i64::MIN).checked_sub(Money(1)).is_err());
    }

    #[test]
    fn quantity_multiplication_checks_overflow() {
        assert_eq!(Money(500).mul_qty(3).unwrap(), Money(1500));
        assert!(Money(i64::MAX).mul_qty(2).is_err());
    }
}
