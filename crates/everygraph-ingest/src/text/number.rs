// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How the numbers of a weight column are written: the mark of the decimals, the marks between
//! groups of three digits, and a currency sign.
//!
//! `1.234,56` and `1,234.56` are one number in two countries, and each says which. `1.500` does
//! not: it is 1500 in one and 1.5 in the other. The first rows settle the form of the column
//! ([`Numbers::settle`]); where they have no number with a mark, a later one that does not say
//! it makes its row invalid, so that none is read as the wrong one in silence.

use std::borrow::Cow;
use std::net::Ipv4Addr;

use super::ProblemKind;
use super::parse::float;

/// The mark before the decimals of a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decimal {
    /// `1234.56`, or `1,234.56`.
    Point,
    /// `1234,56`, or `1.234,56`.
    Comma,
}

impl Decimal {
    /// The mark that a caller asks for as `name`: `.` or `,`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "." => Some(Self::Point),
            "," => Some(Self::Comma),
            _ => None,
        }
    }

    /// The mark that the number `text` is written with, when its marks say it.
    #[must_use]
    pub fn of(text: &[u8]) -> Option<Self> {
        match Written::of(text)?.says() {
            Says::This(decimal) => Some(decimal),
            _ => None,
        }
    }

    /// Its name, as a caller asks for it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Point => ".",
            Self::Comma => ",",
        }
    }

    const fn mark(self) -> char {
        match self {
            Self::Point => '.',
            Self::Comma => ',',
        }
    }
}

/// How the numbers of a column are written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Numbers {
    /// The mark before the decimals; `None` when neither the caller nor the first rows say it.
    pub decimal: Option<Decimal>,
    /// The currency sign beside the numbers, which is no part of them.
    pub currency: Option<String>,
    /// The first number that is not written as it is read, and what it is read as.
    pub example: Option<(String, String)>,
}

/// What the marks of a number say of the mark before its decimals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Says {
    Nothing,
    This(Decimal),
    /// It has one mark, and three digits after it.
    Either,
}

/// The currency codes and words that are letters; every sign of Unicode's block of them is one
/// too.
fn is_currency(text: &str) -> bool {
    let mut characters = text.chars();
    match (characters.next(), characters.next()) {
        (Some(c), None) => matches!(c, '$' | '\u{a2}'..='\u{a5}' | '\u{20a0}'..='\u{20cf}'),
        _ => {
            text.len() == 3 && text.bytes().all(|b| b.is_ascii_uppercase())
                || ["kr", "kr.", "z\u{142}", "R$", "Fr."].contains(&text)
        }
    }
}

/// The codes of the currencies in use by ISO 4217, and those that three countries replaced since
/// 2023: `ANG`, `BGN` and `HRK`.
const ISO_4217: &str = "\
    AED AFN ALL AMD ANG AOA ARS AUD AWG AZN BAM BBD BDT BGN BHD BIF BMD BND BOB BRL BSD BTN \
    BWP BYN BZD CAD CDF CHF CLP CNY COP CRC CUP CVE CZK DJF DKK DOP DZD EGP ERN ETB EUR FJD \
    FKP GBP GEL GHS GIP GMD GNF GTQ GYD HKD HNL HRK HTG HUF IDR ILS INR IQD IRR ISK JMD JOD \
    JPY KES KGS KHR KMF KPW KRW KWD KYD KZT LAK LBP LKR LRD LSL LYD MAD MDL MGA MKD MMK MNT \
    MOP MRU MUR MVR MWK MXN MYR MZN NAD NGN NIO NOK NPR NZD OMR PAB PEN PGK PHP PKR PLN PYG \
    QAR RON RSD RUB RWF SAR SBD SCR SDG SEK SGD SHP SLE SOS SRD SSP STN SVC SYP SZL THB TJS \
    TMT TND TOP TRY TTD TWD TZS UAH UGX USD UYU UZS VES VND VUV WST XAF XCD XCG XOF XPF YER \
    ZAR ZMW ZWG";

/// A number apart from what stands beside it.
struct Written<'a> {
    negative: bool,
    /// From its first digit or mark to its last.
    digits: &'a str,
    currency: Option<&'a str>,
}

impl<'a> Written<'a> {
    /// `None` for what is no number, whose marks are not looked at.
    fn of(b: &'a [u8]) -> Option<Self> {
        let text = std::str::from_utf8(b).ok()?;
        let is_part = |c: char| c.is_ascii_digit() || matches!(c, '.' | ',');
        let start = text.find(is_part)?;
        let end = text.rfind(|c: char| c.is_ascii_digit())? + 1;
        let (before, after) = (&text[..start], text.get(end..)?);
        let digits = text.get(start..end)?;
        let (mut negative, mut currency) = (false, None);
        for beside in [before, after] {
            let minus = |rest: &'a str| {
                let rest = rest.trim();
                let sign = ['-', '\u{2212}'];
                let cut = rest.strip_prefix(sign).or_else(|| rest.strip_suffix(sign));
                (cut.is_some(), cut.unwrap_or(rest).trim())
            };
            let (minus, sign) = minus(beside);
            if minus && negative || !sign.is_empty() && currency.is_some() {
                return None;
            }
            negative |= minus;
            if !sign.is_empty() {
                currency = Some(sign).filter(|sign| is_currency(sign));
                currency?;
            }
        }
        Some(Self {
            negative,
            digits,
            currency,
        })
    }

    /// The digits before the last mark that is `decimal`, and those after it; the number of the
    /// other marks. `None` when these are not between groups of three digits.
    fn parts(&self, decimal: Option<char>) -> Option<(&'a str, &'a str, usize)> {
        let (whole, fraction) = match decimal {
            Some(mark) => self.digits.split_once(mark).unwrap_or((self.digits, "")),
            None => (self.digits, ""),
        };
        if !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut groups = whole.split(|c: char| !c.is_ascii_digit());
        let mut marks = whole.chars().filter(|c| !c.is_ascii_digit());
        let mark = marks.next();
        let same = marks.all(|c| Some(c) == mark);
        let is_group = mark.is_none_or(|c| {
            Some(c) != decimal
                && matches!(
                    c,
                    '.' | ',' | ' ' | '\'' | '\u{2019}' | '\u{a0}' | '\u{202f}'
                )
        });
        let first = groups.next().map_or(0, str::len);
        let mut count = 0;
        let whole_groups = groups.all(|group| {
            count += 1;
            group.len() == 3
        });
        let leading = count == 0 || (1..=3).contains(&first);
        (same && is_group && whole_groups && leading).then_some((whole, fraction, count))
    }

    fn says(&self) -> Says {
        use Decimal::{Comma, Point};
        let read = |decimal: Decimal| self.parts(Some(decimal.mark()));
        match (read(Point), read(Comma)) {
            (Some(_), None) => Says::This(Point),
            (None, Some(_)) => Says::This(Comma),
            (Some((_, point, _)), Some((_, comma, _))) if point.is_empty() && comma.is_empty() => {
                Says::Nothing
            }
            // `0.500` has no group: a number has no zero first.
            (Some((whole, fraction, _)), Some(_)) if whole == "0" && !fraction.is_empty() => {
                Says::This(Point)
            }
            (Some(_), Some((whole, fraction, _))) if whole == "0" && !fraction.is_empty() => {
                Says::This(Comma)
            }
            (Some(_), Some(_)) => Says::Either,
            (None, None) => Says::Nothing,
        }
    }

    /// The number as a program writes it, `-1234.56`; `None` when its marks are not those of
    /// `decimal`.
    fn plain(&self, decimal: Decimal) -> Option<String> {
        let (whole, fraction, _) = self.parts(Some(decimal.mark()))?;
        let mut plain = String::with_capacity(self.digits.len() + 1);
        plain.push_str(if self.negative { "-" } else { "" });
        plain.extend(whole.chars().filter(char::is_ascii_digit));
        if !fraction.is_empty() {
            plain.push('.');
            plain.push_str(fraction);
        }
        Some(plain)
    }
}

/// A number whose marks do not say what they are, and what it is with each of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unclear {
    /// As it is written.
    pub value: String,
    /// What it is with a decimal comma, and with a decimal point.
    pub read_as: [(Decimal, String); 2],
}

impl Unclear {
    /// What the number `text` may be; `None` when it is none.
    #[must_use]
    pub fn of(text: &[u8]) -> Option<Self> {
        Written::of(text).map(|number| number.unclear())
    }
}

impl Numbers {
    /// The form of the column that starts with `values`, where the caller `asked` for a mark or
    /// not. One number that says the mark says it for the column; where two
    /// say both, it is of no form, and a row with a decimal comma is invalid.
    ///
    /// # Errors
    ///
    /// The first number, when some have a mark and none says what it is.
    pub(super) fn settle<'a>(
        values: impl Iterator<Item = &'a [u8]> + Clone,
        asked: Option<Decimal>,
    ) -> Result<Self, Unclear> {
        let written = values.clone().filter_map(Written::of);
        let currency = written.clone().find_map(|w| w.currency).map(str::to_owned);
        // `1.5e-7` has a point and no groups.
        let exponent = |b: &[u8]| b.contains(&b'.') && float(b).is_ok() && b.contains(&b'e');
        let (mut point, mut comma, mut either) = (values.clone().any(exponent), false, None);
        for number in written {
            match number.says() {
                Says::This(Decimal::Point) => point = true,
                Says::This(Decimal::Comma) => comma = true,
                Says::Either => {
                    either.get_or_insert(number);
                }
                Says::Nothing => {}
            }
        }
        let decimal = asked.or(match (point, comma) {
            (true, false) => Some(Decimal::Point),
            (false, true) => Some(Decimal::Comma),
            _ => None,
        });
        if let (None, Some(number)) = (decimal, &either) {
            return Err(number.unclear());
        }
        let mut numbers = Self {
            decimal,
            currency,
            example: None,
        };
        numbers.example = values.into_iter().find_map(|value| {
            let written = Written::of(value)?;
            let plain = written.plain(decimal.unwrap_or(Decimal::Point))?;
            let text = String::from_utf8_lossy(value);
            (float(value) != float(plain.as_bytes())).then(|| (text.into_owned(), plain))
        });
        Ok(numbers)
    }

    /// The number that the text `b` is in this form, as a program writes it.
    ///
    /// # Errors
    ///
    /// [`ProblemKind::Empty`]; [`ProblemKind::NotANumber`], also for one in another currency or
    /// with the marks of another form; [`ProblemKind::Unclear`] when the form is not known and
    /// this number does not say it.
    pub(super) fn plain<'a>(&self, b: &'a [u8]) -> Result<Cow<'a, [u8]>, ProblemKind> {
        let decimal = self.decimal.unwrap_or(Decimal::Point);
        // Without a mark of the other form, what a program writes is the number: `1e-5`, `inf`.
        let as_it_is = |b: &'a [u8]| {
            let is_plain = decimal == Decimal::Point || !b.contains(&b'.');
            (is_plain && float(b).is_ok()).then_some(Cow::Borrowed(b))
        };
        let unmarked = !b.contains(&b'.') && !b.contains(&b',');
        if let Some(plain) = as_it_is(b).filter(|_| self.decimal.is_some() || unmarked) {
            return Ok(plain);
        }
        if b.is_empty() {
            return Err(ProblemKind::Empty);
        }
        let Some(written) = Written::of(b) else {
            return as_it_is(b).ok_or(ProblemKind::NotANumber);
        };
        if written
            .currency
            .is_some_and(|c| self.currency.as_deref() != Some(c))
        {
            return Err(ProblemKind::NotANumber);
        }
        if self.decimal.is_none() && written.says() == Says::Either {
            return Err(ProblemKind::Unclear);
        }
        let plain = written
            .plain(decimal)
            .map(|plain| Cow::Owned(plain.into_bytes()));
        plain.or_else(|| as_it_is(b)).ok_or(ProblemKind::NotANumber)
    }

    /// Whether the marks in the text `b` are those of one number. `192.168.100.100` is an address.
    pub(super) fn is_one(b: &[u8]) -> bool {
        let is_address = || std::str::from_utf8(b).is_ok_and(|b| b.parse::<Ipv4Addr>().is_ok());
        Written::of(b).is_some_and(|number| number.says() != Says::Nothing) && !is_address()
    }

    /// Whether the text `b` is a whole number with a currency apart from it, `EUR 5` or `$5`:
    /// `SOX2` has the form of a name, and so has `CSE 101`, whose letters are the code of no
    /// currency. A column that is asked for as the weight has the numbers beside any code.
    pub(super) fn is_amount(b: &[u8]) -> bool {
        let is_code = |sign: &str| sign.bytes().all(|b| b.is_ascii_uppercase());
        let currency = Written::of(b).and_then(|number| number.currency);
        currency.is_some_and(|sign| !is_code(sign) || ISO_4217.split(' ').any(|code| code == sign))
            && !b.iter().all(u8::is_ascii_alphanumeric)
    }
}

impl Written<'_> {
    fn unclear(&self) -> Unclear {
        let read = |decimal| {
            let plain = self.plain(decimal).unwrap_or_default();
            let value = float(plain.as_bytes()).unwrap_or(f64::NAN);
            (decimal, value.to_string())
        };
        Unclear {
            value: self.digits.to_owned(),
            read_as: [read(Decimal::Comma), read(Decimal::Point)],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(values: &[&str], asked: Option<Decimal>) -> Result<Numbers, Unclear> {
        Numbers::settle(values.iter().map(|v| v.as_bytes()), asked)
    }

    fn read(numbers: &Numbers, value: &str) -> Result<f64, ProblemKind> {
        float(&numbers.plain(value.as_bytes())?)
    }

    /// The numbers of programs in several countries: one that says its marks says them for the
    /// column.
    #[test]
    fn a_number_that_says_its_marks_says_them_for_its_column() {
        for (values, expected) in [
            (&["1.234,56", "1.500", "7"][..], &[1234.56, 1500.0, 7.0][..]),
            (&["1,234.56", "1,500", "1.500"], &[1234.56, 1500.0, 1.5]),
            (&["12,5", "1.500"], &[12.5, 1500.0]),
            (&["1.500", "12.5"], &[1.5, 12.5]),
            (&["0.500", "1.500"], &[0.5, 1.5]),
            (&["0,500", "1.500"], &[0.5, 1500.0]),
            (&["1.234.567", "1.500"], &[1_234_567.0, 1500.0]),
            (
                &["1 234,50", "1\u{a0}500", "2\u{202f}000,00"],
                &[1234.5, 1500.0, 2000.0],
            ),
            (&["1'234.50", "1\u{2019}500.00"], &[1234.5, 1500.0]),
            (
                &["1.234,56 \u{20ac}", "-3,00 \u{20ac}", "0"],
                &[1234.56, -3.0, 0.0],
            ),
            (&["$1,234.56", "-$2.50", "$-3"], &[1234.56, -2.5, -3.0]),
            (&["CHF 1'000.50", "CHF 2"], &[1000.5, 2.0]),
            (&["1.234,56-", "7,00-"], &[-1234.56, -7.0]),
            (&["1.5e-7", "2.25"], &[1.5e-7, 2.25]),
            (&["1e3", "inf", "+2"], &[1000.0, f64::INFINITY, 2.0]),
            (&[".5", "2."], &[0.5, 2.0]),
        ] {
            let numbers = settle(values, None).unwrap_or_else(|e| panic!("{values:?}: {e:?}"));
            for (value, expected) in values.iter().zip(expected) {
                assert_eq!(
                    read(&numbers, value),
                    Ok(*expected),
                    "{value} of {values:?}"
                );
            }
        }
    }

    /// Where every mark may be of thousands or of decimals, the column is refused, with both
    /// readings; the caller says it, and it is read.
    #[test]
    fn a_column_whose_marks_say_nothing_is_not_read() {
        for (values, comma, point) in [
            (&["7", "1.500"][..], 1500.0, 1.5),
            (&["12,345", "1,500"], 12.345, 12_345.0),
            (&["1.500 \u{20ac}"], 1500.0, 1.5),
            // One form says the point and another the comma.
            (&["1.234,56", "1.500", "12.5"], 1500.0, 1.5),
        ] {
            let unclear = settle(values, None).unwrap_err();
            let read_as = [(Decimal::Comma, comma), (Decimal::Point, point)];
            assert_eq!(
                unclear.read_as,
                read_as.map(|(d, v)| (d, v.to_string())),
                "{values:?}"
            );
            for (decimal, expected) in read_as {
                let numbers = settle(values, Some(decimal)).unwrap();
                let value = values.iter().find(|v| v.contains(&unclear.value)).unwrap();
                assert_eq!(
                    read(&numbers, value),
                    Ok(expected),
                    "{value} with {decimal:?}"
                );
            }
        }
    }

    /// A later number that the form of the first ones does not fit is no number: never another
    /// one.
    #[test]
    fn a_number_of_another_form_is_refused() {
        for (first, later, kind) in [
            ("7", "1.500", ProblemKind::Unclear),
            ("7", "1,500", ProblemKind::Unclear),
            ("7", "12,5", ProblemKind::NotANumber),
            ("1.234,56", "12.5", ProblemKind::NotANumber),
            ("1.234,56", "1.5e-7", ProblemKind::NotANumber),
            ("12.5", "12,5", ProblemKind::NotANumber),
            ("12.5", "1,23,456", ProblemKind::NotANumber),
            ("12.5", "1,234'567", ProblemKind::NotANumber),
            ("12,5 \u{20ac}", "12,5 $", ProblemKind::NotANumber),
            ("12,5", "12,5 $", ProblemKind::NotANumber),
            ("12.5", "12.5 km", ProblemKind::NotANumber),
            ("12.5", "", ProblemKind::Empty),
            ("12.5", "n/a", ProblemKind::NotANumber),
            ("12.5", "--3", ProblemKind::NotANumber),
        ] {
            let numbers = settle(&[first], None).unwrap();
            assert_eq!(read(&numbers, later), Err(kind), "{later} after {first}");
        }
        assert_eq!(read(&settle(&["7"], None).unwrap(), "12.5"), Ok(12.5));
    }
}
