use std::fmt;

use super::text::{repr_str, strip};

/// Longest decimal number Python converts (`sys.int_info.default_max_str_digits`).
const MAX_DIGITS: usize = 4300;
const LIMB: u64 = 1_000_000_000;
const LIMB_DIGITS: usize = 9;

/// Text that `int()` or `float()` refuses (`ValueError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumberError(String);

impl fmt::Display for NumberError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NumberError {}

/// A whole number without a size limit, as in Python and in YAML.
///
/// Nearly every number in a project file is small. The type exists so that a larger one
/// is still read, shown and compared exactly instead of wrapping or losing digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Integer {
    negative: bool,
    /// Base 1,000,000,000, lowest first, without leading zeros. Zero is empty.
    limbs: Vec<u32>,
}

impl Integer {
    /// Read digits of the given base, without sign, prefix or separators.
    fn from_digits(digits: &str, radix: u32) -> Option<Self> {
        if digits.is_empty() {
            return None;
        }
        let mut value = Self::default();
        for ch in digits.chars() {
            value.multiply_add(radix, ch.to_digit(radix)?);
            // Longer numbers can't be shown in Python, and take ever longer to read.
            if value.limbs.len() > MAX_DIGITS.div_ceil(LIMB_DIGITS) {
                return None;
            }
        }
        Some(value)
    }

    /// `int(text)`: surrounding space, a sign and single underscores are allowed.
    ///
    /// Python also takes the digits of other scripts. Argus refuses those.
    ///
    /// # Errors
    /// The text is not a whole number in base ten.
    pub fn from_python_str(text: &str) -> Result<Self, NumberError> {
        Self::from_python_str_radix(text, 10)
    }

    /// `int(text, radix)`: like [`Self::from_python_str`], with an optional `0b`, `0o` or
    /// `0x` in front where the base has one.
    ///
    /// # Errors
    /// The text is not a whole number in that base.
    pub fn from_python_str_radix(text: &str, radix: u32) -> Result<Self, NumberError> {
        let refuse = || {
            NumberError(format!(
                "invalid literal for int() with base {radix}: {}",
                repr_str(text)
            ))
        };
        let (negative, mut digits) = split_sign(strip(text));
        let prefixes: &[&str] = match radix {
            2 => &["0b", "0B"],
            8 => &["0o", "0O"],
            16 => &["0x", "0X"],
            _ => &[],
        };
        if let Some(rest) = prefixes
            .iter()
            .find_map(|prefix| digits.strip_prefix(prefix))
        {
            digits = rest.strip_prefix('_').unwrap_or(rest);
        }
        let digits = join_digits(digits, radix).ok_or_else(refuse)?;
        if radix == 10 && digits.len() > MAX_DIGITS {
            return Err(NumberError(format!(
                "Exceeds the limit ({MAX_DIGITS} digits) for integer string conversion: value \
                 has {} digits",
                digits.len()
            )));
        }
        let value = Self::from_digits(&digits, radix).ok_or_else(refuse)?;
        Ok(if negative { value.negated() } else { value })
    }

    /// `int(value)` for a float: the part before the decimal point.
    ///
    /// # Errors
    /// The value is infinite or not a number.
    pub fn from_float(value: f64) -> Result<Self, NumberError> {
        if value.is_nan() {
            return Err(NumberError(
                "cannot convert float NaN to integer".to_owned(),
            ));
        }
        if value.is_infinite() {
            return Err(NumberError(
                "cannot convert float infinity to integer".to_owned(),
            ));
        }
        // `{:.0}` prints every digit of a float without a fraction.
        let digits = format!("{:.0}", value.trunc().abs());
        let whole = Self::from_digits(&digits, 10).unwrap_or_default();
        Ok(if value < 0.0 { whole.negated() } else { whole })
    }

    /// Multiply by `factor`, then add `term`, leaving the sign alone.
    pub(crate) fn multiply_add(&mut self, factor: u32, term: u32) {
        let mut carry = u64::from(term);
        for limb in &mut self.limbs {
            carry += u64::from(*limb) * u64::from(factor);
            *limb = low_limb(carry);
            carry /= LIMB;
        }
        while carry > 0 {
            self.limbs.push(low_limb(carry));
            carry /= LIMB;
        }
    }

    /// The same number with the other sign.
    #[must_use]
    pub fn negated(mut self) -> Self {
        self.negative = !self.negative && !self.is_zero();
        self
    }

    /// Whether this is zero.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    /// The value, if it fits.
    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        self.to_string().parse().ok()
    }

    /// The nearest float, infinite when too large.
    #[must_use]
    pub fn as_f64(&self) -> f64 {
        self.to_string().parse().unwrap_or(f64::NAN)
    }
}

fn low_limb(value: u64) -> u32 {
    u32::try_from(value % LIMB).unwrap_or(0) // always fits: the remainder is below 2^30
}

impl From<i64> for Integer {
    fn from(value: i64) -> Self {
        Self {
            negative: value < 0,
            ..value.unsigned_abs().into()
        }
    }
}

impl From<u64> for Integer {
    fn from(mut rest: u64) -> Self {
        let mut limbs = Vec::new();
        while rest > 0 {
            limbs.push(low_limb(rest));
            rest /= LIMB;
        }
        Self {
            negative: false,
            limbs,
        }
    }
}

impl fmt::Display for Integer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some((first, rest)) = self.limbs.split_last() else {
            return f.write_str("0");
        };
        if self.negative {
            f.write_str("-")?;
        }
        write!(f, "{first}")?;
        rest.iter()
            .rev()
            .try_for_each(|limb| write!(f, "{limb:09}"))
    }
}

fn split_sign(text: &str) -> (bool, &str) {
    match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    }
}

/// Remove underscores that stand between two digits; `None` if one stands elsewhere or
/// another character occurs.
fn join_digits(text: &str, radix: u32) -> Option<String> {
    let mut digits = String::with_capacity(text.len());
    let mut after_digit = false;
    for ch in text.chars() {
        match ch {
            _ if ch.is_digit(radix) => digits.push(ch),
            '_' if after_digit => {}
            _ => return None,
        }
        after_digit = ch != '_';
    }
    after_digit.then_some(digits)
}

/// `float(text)`: also `inf`, `infinity` and `nan`, in any case.
///
/// # Errors
/// The text is not a number.
pub fn float_from_str(text: &str) -> Result<f64, NumberError> {
    let trimmed = strip(text);
    let bytes = trimmed.as_bytes();
    let separators_fit = bytes.iter().enumerate().all(|(at, byte)| {
        *byte != b'_'
            || (at > 0
                && bytes[at - 1].is_ascii_digit()
                && bytes.get(at + 1).is_some_and(u8::is_ascii_digit))
    });
    separators_fit
        .then(|| trimmed.replace('_', "").parse().ok())
        .flatten()
        .ok_or_else(|| {
            NumberError(format!(
                "could not convert string to float: {}",
                repr_str(text)
            ))
        })
}

/// `repr()` of a float: the shortest digits that read back to the same value.
#[must_use]
pub fn repr_float(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let mut scientific = format!("{:e}", value.abs());
    // Rust and Python both look for the fewest digits. Where two texts of that length are
    // equally near, Python takes the one with the even last digit, as rounding does.
    let places = scientific.bytes().take_while(|byte| *byte != b'e').count();
    let rounded = format!("{:.*e}", places.saturating_sub(2), value.abs());
    if rounded.parse() == Ok(value.abs()) {
        scientific = rounded;
    }
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let minus = if value.is_sign_negative() { "-" } else { "" };
    if !(-4..16).contains(&exponent) {
        let sign = if exponent < 0 { '-' } else { '+' };
        return format!("{minus}{mantissa}e{sign}{:02}", exponent.abs());
    }
    let digits = mantissa.replace('.', "");
    match usize::try_from(exponent) {
        Ok(exponent) => {
            let digits = format!("{digits:0<width$}", width = exponent + 2);
            let (whole, fraction) = digits.split_at(exponent + 1);
            format!("{minus}{whole}.{fraction}")
        }
        Err(_) => {
            let zeros = "0".repeat(usize::try_from(-1 - exponent).unwrap_or(0));
            format!("{minus}0.{zeros}{digits}")
        }
    }
}

/// `format(value, "g")`: at most six digits, without zeros at the end.
#[must_use]
pub fn format_g(value: f64) -> String {
    fn trim(digits: &str) -> &str {
        if digits.contains('.') {
            digits.trim_end_matches('0').trim_end_matches('.')
        } else {
            digits
        }
    }
    if !value.is_finite() {
        return repr_float(value);
    }
    let scientific = format!("{value:.5e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    if !(-4..6).contains(&exponent) {
        let sign = if exponent < 0 { '-' } else { '+' };
        return format!("{}e{sign}{:02}", trim(mantissa), exponent.abs());
    }
    let places = usize::try_from(5 - exponent).unwrap_or(0);
    trim(&format!("{value:.places$}")).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_keep_every_digit() {
        for text in [
            "0",
            "7",
            "-7",
            "1000000000",
            "-9223372036854775808",
            "123456789012345678901234567890",
        ] {
            let value = Integer::from_python_str(text).unwrap();
            assert_eq!(value.to_string(), text);
            assert_eq!(value.as_i64(), text.parse().ok());
        }
        assert_eq!(Integer::from(i64::MIN).to_string(), i64::MIN.to_string());
        assert_eq!(
            Integer::from_digits("ff", 16).unwrap(),
            Integer::from(255_i64)
        );
        assert_eq!(Integer::from(0_i64).negated(), Integer::from(0_i64));
    }

    #[test]
    fn int_accepts_what_python_accepts() {
        for (text, expected) in [
            (" 12\n", 12),
            ("+5", 5),
            ("1_000", 1000),
            ("007", 7),
            ("-0", 0),
        ] {
            assert_eq!(
                Integer::from_python_str(text).unwrap(),
                Integer::from(i64::from(expected))
            );
        }
        for text in [
            "", " ", "1.5", "1__0", "_1", "1_", "0x10", "twice", "--1", "+",
        ] {
            assert_eq!(
                Integer::from_python_str(text).unwrap_err().to_string(),
                format!("invalid literal for int() with base 10: '{text}'")
            );
        }
        assert!(Integer::from_python_str(&"9".repeat(4300)).is_ok());
        assert!(Integer::from_python_str(&"9".repeat(4301)).is_err());
    }

    #[test]
    fn floats_become_whole_numbers_toward_zero() {
        for (value, expected) in [
            (2.9, "2"),
            (-2.9, "-2"),
            (-0.5, "0"),
            (1e20, "100000000000000000000"),
        ] {
            assert_eq!(Integer::from_float(value).unwrap().to_string(), expected);
        }
        assert!(Integer::from_float(f64::INFINITY).is_err());
        assert!(Integer::from_float(f64::NAN).is_err());
    }

    #[test]
    fn float_accepts_what_python_accepts() {
        for (text, expected) in [
            ("1", 1.0),
            (" 1.5 ", 1.5),
            (".5", 0.5),
            ("5.", 5.0),
            ("1_0.2_5", 10.25),
            ("1e3", 1000.0),
            ("-Infinity", f64::NEG_INFINITY),
        ] {
            assert!(
                (float_from_str(text).unwrap() - expected).abs() < 1e-12 || expected.is_infinite()
            );
        }
        assert!(float_from_str("NaN").unwrap().is_nan());
        for text in ["", ".", "ten", "1_", "_1", "1_.5", "1e", "0x10", "1 2"] {
            assert!(float_from_str(text).is_err(), "{text}");
        }
    }

    #[test]
    fn floats_between_two_shortest_texts_end_in_an_even_digit() {
        for (text, shown) in [
            ("1000000000000000.25", "1000000000000000.2"),
            ("1000000000000000.75", "1000000000000000.8"),
            ("-1000000000000000.25", "-1000000000000000.2"),
        ] {
            assert_eq!(repr_float(text.parse().unwrap()), shown);
        }
        assert_eq!(repr_float(5e-324), "5e-324");
    }

    #[test]
    fn floats_are_shown_like_python() {
        for (value, expected) in [
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (10.0, "10.0"),
            (0.1, "0.1"),
            (1e15, "1000000000000000.0"),
            (1e16, "1e+16"),
            (1.5e-5, "1.5e-05"),
            (0.0001, "0.0001"),
            (1.2345e300, "1.2345e+300"),
            (f64::INFINITY, "inf"),
            (f64::NAN, "nan"),
        ] {
            assert_eq!(repr_float(value), expected);
        }
    }

    #[test]
    fn a_short_number_has_six_digits_at_most() {
        for (value, shown) in [
            (0.0, "0"),
            (-0.0, "-0"),
            (2.5, "2.5"),
            (3600.0, "3600"),
            (0.123_456_789, "0.123457"),
            (1234.5678, "1234.57"),
            (999_999.5, "1e+06"),
            (100_000.0, "100000"),
            (1e-5, "1e-05"),
            (0.000_123_456_78, "0.000123457"),
            (0.5, "0.5"),
            (f64::INFINITY, "inf"),
        ] {
            assert_eq!(format_g(value), shown);
        }
    }
}
