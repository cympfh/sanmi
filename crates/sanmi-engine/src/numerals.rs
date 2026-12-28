//! Arabic-digit runs to Japanese and Chinese numerals.
//!
//! A run is a non-empty sequence of ASCII digits (`0-9`). Decimal points and
//! commas are left as typed (except a full-width form of a pure digit run).
//! Numbers longer than the highest unit (Japanese 京 = 10^16, twenty digits;
//! Chinese 兆 = 10^12, sixteen digits), and numbers with a leading zero other
//! than `0` itself, have no positional or formal form: only digit-by-digit
//! and full-width remain.
//!
//! Candidate order always starts with the typed digits:
//!
//! - Japanese (Ctrl+J): `123`, `百二十三`, `一二三`, `１２３`, `壱百弐拾参`
//! - Chinese (Ctrl+K): `123`, `一百二十三`, `一二三`, `壹佰贰拾叁`
//!
//! ## Japanese daiji
//!
//! 壱, 弐, 参 and 拾 replace 一, 二, 三 and 十. 四 through 九, and the larger
//! units 百, 千, 万, 億, 兆, 京, stay in their common forms (as in 壱百弐拾参).
//! 零 is used for zero. 壱 is omitted only before 拾 (10 → 拾, 100 → 壱百,
//! 1000 → 壱千, 10000 → 壱万), unlike the positional form, which also omits
//! 一 before 百 and a leading 千.
//!
//! ## Chinese units and 两
//!
//! Units are 万, 亿 and 兆 (10^12). 两 is used for 2 before 百, 千, 万, 亿 or
//! 兆 (`2000` → 两千, `20000` → 两万), but not for 2 itself or before 十
//! (`2` → 二, `12` → 十二). Internal zeros use a single 零 (`1005` → 一千零五).
//! The financial form uses 壹贰叁肆伍陆柒捌玖拾佰仟 and never 两.

const JA_DIGITS: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
const ZH_DIGITS: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
const JA_DIGIT_BY_DIGIT: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
const ZH_FIN_DIGITS: [char; 10] = ['零', '壹', '贰', '叁', '肆', '伍', '陆', '柒', '捌', '玖'];

/// Japanese large units, lowest first. 京 is 10^16; twenty digits is the max.
const JA_LARGE: [&str; 5] = ["", "万", "億", "兆", "京"];
/// Chinese large units, lowest first. 兆 is 10^12; sixteen digits is the max.
const ZH_LARGE: [&str; 4] = ["", "万", "亿", "兆"];

/// True when `s` is a non-empty run of ASCII digits.
pub fn is_digit_run(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// True when `c` is an ASCII digit or a full-width digit (`０`–`９`).
pub fn is_digit_char(c: char) -> bool {
    c.is_ascii_digit() || ('０'..='９').contains(&c)
}

/// True when `s` is a numeric surface: one or more digits, optionally mixed
/// with `.` / `,` (ASCII or full-width) as in `3.14` or `1,000`. A lone
/// `.` or `,` is punctuation, not a number. Used so digit unknown nodes
/// are not evidence against Japanese in smart conversion.
pub fn is_numeric_surface(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut saw_digit = false;
    for c in s.chars() {
        if is_digit_char(c) {
            saw_digit = true;
        } else if !matches!(c, '.' | ',' | '．' | '，') {
            return false;
        }
    }
    saw_digit
}

/// Japanese candidates for a digit run, typed digits first.
pub fn ja_candidates(digits: &str) -> Vec<String> {
    if !is_digit_run(digits) {
        return Vec::new();
    }
    let mut out = vec![digits.to_string()];
    let push = |s: String, out: &mut Vec<String>| {
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    };
    if let Some(s) = ja_positional(digits) {
        push(s, &mut out);
    }
    push(digit_by_digit(digits, &JA_DIGIT_BY_DIGIT), &mut out);
    push(fullwidth(digits), &mut out);
    if let Some(s) = ja_daiji(digits) {
        push(s, &mut out);
    }
    out
}

/// Chinese candidates for a digit run, typed digits first.
pub fn zh_candidates(digits: &str) -> Vec<String> {
    if !is_digit_run(digits) {
        return Vec::new();
    }
    let mut out = vec![digits.to_string()];
    let push = |s: String, out: &mut Vec<String>| {
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    };
    if let Some(s) = zh_positional(digits) {
        push(s, &mut out);
    }
    push(digit_by_digit(digits, &ZH_DIGITS), &mut out);
    if let Some(s) = zh_financial(digits) {
        push(s, &mut out);
    }
    out
}

/// Puts numeral forms after the typed digits in an existing candidate list.
pub fn merge_ja(typed: &str, existing: Vec<String>) -> Vec<String> {
    merge(ja_candidates(typed), existing)
}

/// Puts Chinese numeral forms after the typed digits in an existing list.
pub fn merge_zh(typed: &str, existing: Vec<String>) -> Vec<String> {
    merge(zh_candidates(typed), existing)
}

fn merge(lead: Vec<String>, existing: Vec<String>) -> Vec<String> {
    if lead.is_empty() {
        return existing;
    }
    let mut out = lead;
    for s in existing {
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// Splits `start..end` so each maximal ASCII-digit run is its own span,
/// and each run of non-digits stays one span.
pub fn split_digit_runs(
    start: usize,
    end: usize,
    is_digit: impl Fn(usize) -> bool,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = start;
    while i < end {
        let d = is_digit(i);
        let mut j = i + 1;
        while j < end && is_digit(j) == d {
            j += 1;
        }
        out.push((i, j));
        i = j;
    }
    out
}

fn groups(digits: &str, max_digits: usize) -> Option<Vec<u16>> {
    if digits.is_empty() || digits.len() > max_digits {
        return None;
    }
    if !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if digits.starts_with('0') && digits != "0" {
        return None;
    }
    let mut vals = Vec::new();
    let b = digits.as_bytes();
    let mut i = b.len();
    while i > 0 {
        let start = i.saturating_sub(4);
        let mut n = 0u16;
        for &c in &b[start..i] {
            n = n * 10 + (c - b'0') as u16;
        }
        vals.push(n);
        i = start;
    }
    Some(vals)
}

fn ja_positional(digits: &str) -> Option<String> {
    ja_formal(digits, false)
}

fn ja_daiji(digits: &str) -> Option<String> {
    ja_formal(digits, true)
}

fn ja_formal(digits: &str, daiji: bool) -> Option<String> {
    let groups = groups(digits, 20)?;
    if digits == "0" {
        return Some("零".to_string());
    }
    let map_char = |c: char| -> char {
        if !daiji {
            return c;
        }
        match c {
            '一' => '壱',
            '二' => '弐',
            '三' => '参',
            '十' => '拾',
            _ => c,
        }
    };
    let mut out = String::new();
    let mut leading = true;
    for i in (0..groups.len()).rev() {
        let n = groups[i];
        if n == 0 {
            continue;
        }
        let large = !JA_LARGE[i].is_empty();
        out.push_str(&ja_group(n, &mut leading, large, map_char));
        for c in JA_LARGE[i].chars() {
            out.push(map_char(c));
        }
        leading = false;
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn ja_group(
    n: u16,
    leading: &mut bool,
    large_unit: bool,
    map_char: impl Fn(char) -> char,
) -> String {
    let d = [n / 1000, (n / 100) % 10, (n / 10) % 10, n % 10];
    let units = ['千', '百', '十', '\0'];
    let mut s = String::new();
    for i in 0..4 {
        if d[i] == 0 {
            continue;
        }
        let unit = units[i];
        if d[i] == 1 && unit == '十' {
            // Always 十, never 一十 (positional and daiji).
        } else if d[i] == 1 && unit == '百' {
            // Positional: never 一百 (百, 千百, 一万百). Daiji keeps 壱百.
            if map_char('一') != '一' {
                s.push(map_char('一'));
            }
        } else if d[i] == 1 && unit == '千' {
            // Positional: 千, but 一千万 / 一万一千. Daiji always 壱千.
            let daiji = map_char('一') != '一';
            let omit = !daiji && *leading && !large_unit;
            if !omit {
                s.push(map_char('一'));
            }
        } else {
            s.push(map_char(JA_DIGITS[d[i] as usize]));
        }
        if unit != '\0' {
            s.push(map_char(unit));
        }
        *leading = false;
    }
    s
}

fn zh_positional(digits: &str) -> Option<String> {
    zh_formal(digits, false)
}

fn zh_financial(digits: &str) -> Option<String> {
    zh_formal(digits, true)
}

fn zh_formal(digits: &str, financial: bool) -> Option<String> {
    let groups = groups(digits, 16)?;
    if digits == "0" {
        return Some("零".to_string());
    }
    let mut out = String::new();
    for i in (0..groups.len()).rev() {
        let n = groups[i];
        if n == 0 {
            continue;
        }
        if !out.is_empty() && (gap_before(&groups, i) || n < 1000) {
            out.push('零');
        }
        let mut g = zh_group(n, financial, out.is_empty());
        let unit = ZH_LARGE[i];
        if !financial && g == "二" && !unit.is_empty() {
            g = "两".to_string();
        }
        out.push_str(&g);
        out.push_str(unit);
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// True when a higher group was written and at least one zero group sits
/// between it and `i`.
fn gap_before(groups: &[u16], i: usize) -> bool {
    groups
        .iter()
        .enumerate()
        .any(|(j, &n)| j > i && n != 0 && (i + 1..j).any(|k| groups[k] == 0))
}

fn zh_group(n: u16, financial: bool, leading: bool) -> String {
    let digits = if financial {
        &ZH_FIN_DIGITS
    } else {
        &ZH_DIGITS
    };
    let d = [n / 1000, (n / 100) % 10, (n / 10) % 10, n % 10];
    let units = if financial {
        ['仟', '佰', '拾', '\0']
    } else {
        ['千', '百', '十', '\0']
    };
    let mut s = String::new();
    let mut pending_zero = false;
    for i in 0..4 {
        if d[i] == 0 {
            if !s.is_empty() {
                pending_zero = true;
            }
            continue;
        }
        if pending_zero {
            s.push('零');
            pending_zero = false;
        }
        let unit = units[i];
        if !financial && d[i] == 2 && (unit == '千' || unit == '百') {
            s.push('两');
        } else if d[i] == 1 && (unit == '十' || unit == '拾') && s.is_empty() && leading {
            // Omit 一/壹 only when 十/拾 starts the whole reading (10 → 十, 十万;
            // 110 → 一百一十, 10010 → 一万零一十).
        } else {
            s.push(digits[d[i] as usize]);
        }
        if unit != '\0' {
            s.push(unit);
        }
    }
    s
}

fn digit_by_digit(digits: &str, table: &[char; 10]) -> String {
    digits.bytes().map(|b| table[(b - b'0') as usize]).collect()
}

fn fullwidth(digits: &str) -> String {
    digits
        .chars()
        .map(|c| char::from_u32(c as u32 + 0xFEE0).unwrap())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_digits() {
        assert!(ja_candidates("").is_empty());
        assert!(ja_candidates("12.3").is_empty());
        assert!(ja_candidates("1,234").is_empty());
        assert!(zh_candidates("12a").is_empty());
        assert!(!is_digit_run(""));
        assert!(is_digit_run("0"));
        assert!(is_digit_run("123"));
    }

    #[test]
    fn numeric_surface_covers_digits_and_decimal_runs() {
        assert!(is_numeric_surface("2"));
        assert!(is_numeric_surface("100"));
        assert!(is_numeric_surface("３"));
        assert!(is_numeric_surface("１００"));
        assert!(is_numeric_surface("3.14"));
        assert!(is_numeric_surface("1,000"));
        assert!(is_numeric_surface("３．１４"));
        assert!(!is_numeric_surface(""));
        assert!(!is_numeric_surface("."));
        assert!(!is_numeric_surface(","));
        assert!(!is_numeric_surface("2bai"));
        assert!(!is_numeric_surface("en"));
        assert!(!is_numeric_surface("月"));
    }

    #[test]
    fn ja_order_and_examples() {
        assert_eq!(
            ja_candidates("123"),
            ["123", "百二十三", "一二三", "１２３", "壱百弐拾参"]
        );
        assert_eq!(ja_positional("12345").unwrap(), "一万二千三百四十五");
        assert_eq!(ja_daiji("12345").unwrap(), "壱万弐千参百四拾五");
        assert_eq!(ja_positional("0").unwrap(), "零");
        assert_eq!(ja_candidates("0"), ["0", "零", "〇", "０"]);
        assert_eq!(ja_positional("10").unwrap(), "十");
        assert_eq!(ja_daiji("10").unwrap(), "拾");
        assert_eq!(ja_positional("1000").unwrap(), "千");
        assert_eq!(ja_daiji("100").unwrap(), "壱百");
        assert_eq!(ja_daiji("1000").unwrap(), "壱千");
        assert_eq!(ja_positional("10000").unwrap(), "一万");
        assert_eq!(ja_daiji("10000").unwrap(), "壱万");
    }

    #[test]
    fn ja_positional_edge_cases() {
        let cases = [
            ("1", "一"),
            ("2", "二"),
            ("11", "十一"),
            ("20", "二十"),
            ("21", "二十一"),
            ("100", "百"),
            ("101", "百一"),
            ("110", "百十"),
            ("111", "百十一"),
            ("1001", "千一"),
            ("1010", "千十"),
            ("1100", "千百"),
            ("2100", "二千百"),
            ("1005", "千五"),
            ("1500", "千五百"),
            ("2345", "二千三百四十五"),
            ("10001", "一万一"),
            ("10010", "一万十"),
            ("10100", "一万百"),
            ("11000", "一万一千"),
            ("20000", "二万"),
            ("10005", "一万五"),
            ("10500", "一万五百"),
            ("100000", "十万"),
            ("1000000", "百万"),
            ("10000000", "一千万"),
            ("100000000", "一億"),
            ("1000000000", "十億"),
            ("1000000000000", "一兆"),
            ("10000000000000000", "一京"),
        ];
        for (n, want) in cases {
            assert_eq!(ja_positional(n).as_deref(), Some(want), "{n}");
        }
        assert!(ja_positional("100000000000000000000").is_none()); // 21 digits
        assert!(ja_positional("007").is_none());
        assert_eq!(digit_by_digit("007", &JA_DIGIT_BY_DIGIT), "〇〇七");
        assert_eq!(ja_candidates("007"), ["007", "〇〇七", "００７"]);
    }

    #[test]
    fn zh_order_and_examples() {
        assert_eq!(
            zh_candidates("123"),
            ["123", "一百二十三", "一二三", "壹佰贰拾叁"]
        );
        assert_eq!(zh_positional("0").unwrap(), "零");
        assert_eq!(zh_candidates("0"), ["0", "零"]);
        assert_eq!(zh_positional("1005").unwrap(), "一千零五");
        assert_eq!(zh_positional("2000").unwrap(), "两千");
        assert_eq!(zh_positional("20000").unwrap(), "两万");
        assert_eq!(zh_positional("2").unwrap(), "二");
        assert_eq!(zh_positional("12").unwrap(), "十二");
        assert_eq!(zh_positional("200").unwrap(), "两百");
        assert_eq!(zh_financial("123").unwrap(), "壹佰贰拾叁");
    }

    #[test]
    fn zh_positional_edge_cases() {
        let cases = [
            ("1", "一"),
            ("10", "十"),
            ("11", "十一"),
            ("20", "二十"),
            ("22", "二十二"),
            ("100", "一百"),
            ("101", "一百零一"),
            ("110", "一百一十"),
            ("1000", "一千"),
            ("1001", "一千零一"),
            ("1010", "一千零一十"),
            ("1100", "一千一百"),
            ("1050", "一千零五十"),
            ("1500", "一千五百"),
            ("10000", "一万"),
            ("10001", "一万零一"),
            ("10010", "一万零一十"),
            ("10100", "一万零一百"),
            ("11000", "一万一千"),
            ("20001", "两万零一"),
            ("120000", "十二万"),
            ("100000", "十万"),
            ("1000000", "一百万"),
            ("10000000", "一千万"),
            ("100000000", "一亿"),
            ("200000000", "两亿"),
            ("100010000", "一亿零一万"),
            ("100000001", "一亿零一"),
            ("1010000000", "十亿一千万"),
            ("1000000000000", "一兆"),
            ("2000000000000", "两兆"),
        ];
        for (n, want) in cases {
            assert_eq!(zh_positional(n).as_deref(), Some(want), "{n}");
        }
        assert!(zh_positional("10000000000000000").is_none()); // 17 digits
        assert_eq!(zh_financial("110").unwrap(), "壹佰壹拾");
        assert_eq!(zh_financial("10").unwrap(), "拾");
        assert_eq!(zh_financial("1000").unwrap(), "壹仟");
        assert_eq!(zh_financial("1005").unwrap(), "壹仟零伍");
        assert_eq!(zh_financial("2000").unwrap(), "贰仟");
        assert_eq!(zh_financial("20000").unwrap(), "贰万");
        assert_eq!(zh_candidates("007"), ["007", "零零七"]);
    }

    #[test]
    fn split_keeps_digit_runs_apart() {
        let digits = [false, false, true, true, true, false];
        assert_eq!(
            split_digit_runs(0, 6, |i| digits[i]),
            [(0, 2), (2, 5), (5, 6)]
        );
        assert_eq!(split_digit_runs(0, 3, |_| true), [(0, 3)]);
        assert_eq!(split_digit_runs(0, 3, |_| false), [(0, 3)]);
        assert!(split_digit_runs(2, 2, |_| true).is_empty());
    }

    #[test]
    fn merge_puts_numerals_after_raw() {
        let m = merge_ja("123", vec!["123".into(), "other".into()]);
        assert_eq!(m[0], "123");
        assert_eq!(m[1], "百二十三");
        assert!(m.contains(&"other".to_string()));
        assert_eq!(merge_ja("abc", vec!["abc".into()]), ["abc"]);
    }
}
