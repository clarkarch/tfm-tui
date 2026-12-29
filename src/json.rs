//! A tiny JSON reader and writer shared by the session and undo journal files.
//!
//! The project ships no JSON dependency: both files are small, trusted-shape
//! documents. This module parses the full JSON grammar into a plain value and
//! renders it back deterministically, so each document owner stays about its
//! data, not about text. Non-finite numbers are refused instead of rendering
//! invalid JSON, and decimal numbers keep their fractional form on render.

/// The deepest array or object nesting the reader accepts.
///
/// The session document is at most three levels deep; the limit only exists so
/// a corrupt or hostile file cannot overflow the stack through recursion.
const MAX_DEPTH: usize = 64;

/// One parsed JSON value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Json {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number, kept as `f64`; the documents only store integers.
    Number(f64),
    /// An exact count the writer produced, so it round-trips without an `f64`.
    Integer(usize),
    /// A string.
    String(String),
    /// An array.
    Array(Vec<Json>),
    /// An object, in document order.
    Object(Vec<(String, Json)>),
}

impl Json {
    /// Parse one complete JSON document.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        // A UTF-8 BOM is legal at the start of a text file but not a JSON
        // value, so it is skipped instead of failing the whole document.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut parser = Parser { text: text.as_bytes(), pos: 0, depth: 0 };
        let value = parser.value()?;
        parser.whitespace();
        if parser.pos == parser.text.len() { Some(value) } else { None }
    }

    /// One object member.
    pub(crate) fn get(&self, key: &str) -> Option<&Self> {
        match self {
            Self::Object(members) => members.iter().find(|(name, _)| name == key).map(|(_, value)| value),
            _ => None,
        }
    }

    /// The array items.
    pub(crate) fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    /// The string contents.
    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    /// The number as a truncated integer within `usize`.
    #[allow(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "JSON numbers are range-checked before the cast to u64"
    )]
    pub(crate) fn as_usize(&self) -> Option<usize> {
        match self {
            Self::Integer(value) => Some(*value),
            Self::Number(number)
                if number.is_finite()
                    && *number >= 0.0
                    && number.fract() == 0.0
                    && *number < 18_446_744_073_709_551_616.0 =>
            {
                usize::try_from(number.trunc() as u64).ok()
            }
            _ => None,
        }
    }

    /// The number as an unsigned 64-bit integer.
    #[allow(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "JSON integers are range-checked before the cast to u64"
    )]
    pub(crate) fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Integer(value) => u64::try_from(*value).ok(),
            Self::Number(number)
                if number.is_finite()
                    && *number >= 0.0
                    && number.fract() == 0.0
                    && *number < 18_446_744_073_709_551_616.0 =>
            {
                Some(number.trunc() as u64)
            }
            _ => None,
        }
    }

    /// The number as a signed 64-bit integer.
    #[allow(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "JSON integers are range-checked before the cast to i64"
    )]
    pub(crate) fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(value) => i64::try_from(*value).ok(),
            Self::Number(number)
                if number.is_finite()
                    && number.fract() == 0.0
                    && *number >= -9_223_372_036_854_775_808.0
                    && *number < 9_223_372_036_854_775_808.0 =>
            {
                Some(number.trunc() as i64)
            }
            _ => None,
        }
    }

    /// The boolean contents.
    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// Render one value as compact JSON.
    pub(crate) fn render(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(true) => out.push_str("true"),
            Self::Bool(false) => out.push_str("false"),
            Self::Number(number) => {
                // Debug keeps the fractional form (`3.0`, not `3`) so a
                // rendered number parses back as the same Number variant.
                let _ = std::fmt::Write::write_fmt(out, format_args!("{number:?}"));
            }
            Self::Integer(value) => out.push_str(&value.to_string()),
            Self::String(text) => write_string(text, out),
            Self::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Self::Object(members) => {
                out.push('{');
                for (index, (key, value)) in members.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    write_string(key, out);
                    out.push(':');
                    value.write(out);
                }
                out.push('}');
            }
        }
    }
}

fn write_string(text: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if control < ' ' => {
                let value = u32::from(control);
                let high = usize::try_from((value >> 4) & 0xf).unwrap_or(0);
                let low = usize::try_from(value & 0xf).unwrap_or(0);
                out.push_str("\\u00");
                out.push(char::from(HEX.get(high).copied().unwrap_or(b'0')));
                out.push(char::from(HEX.get(low).copied().unwrap_or(b'0')));
            }
            other => out.push(other),
        }
    }
    out.push('"');
}

/// A recursive-descent cursor over the document bytes.
struct Parser<'a> {
    text: &'a [u8],
    pos: usize,
    depth: usize,
}

impl Parser<'_> {
    fn enter(&mut self) -> Option<()> {
        if self.depth >= MAX_DEPTH {
            return None;
        }
        self.depth = self.depth.saturating_add(1);
        Some(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn peek(&self) -> Option<u8> {
        self.text.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.pos = self.pos.saturating_add(1);
        Some(byte)
    }

    fn whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos = self.pos.saturating_add(1);
        }
    }

    fn expect(&mut self, byte: u8) -> Option<()> {
        if self.peek() == Some(byte) {
            self.pos = self.pos.saturating_add(1);
            Some(())
        } else {
            None
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Option<Json> {
        for byte in word.bytes() {
            if self.bump() != Some(byte) {
                return None;
            }
        }
        Some(value)
    }

    fn value(&mut self) -> Option<Json> {
        self.whitespace();
        match self.peek()? {
            b'n' => self.literal("null", Json::Null),
            b't' => self.literal("true", Json::Bool(true)),
            b'f' => self.literal("false", Json::Bool(false)),
            b'"' => self.string().map(Json::String),
            b'[' => self.array(),
            b'{' => self.object(),
            _ => self.number(),
        }
    }

    fn array(&mut self) -> Option<Json> {
        self.expect(b'[')?;
        self.enter()?;
        let mut items = Vec::new();
        self.whitespace();
        if self.peek() == Some(b']') {
            self.pos = self.pos.saturating_add(1);
            self.leave();
            return Some(Json::Array(items));
        }
        loop {
            items.push(self.value()?);
            self.whitespace();
            match self.bump()? {
                b',' => {}
                b']' => {
                    self.leave();
                    return Some(Json::Array(items));
                }
                _ => return None,
            }
        }
    }

    fn object(&mut self) -> Option<Json> {
        self.expect(b'{')?;
        self.enter()?;
        let mut members = Vec::new();
        self.whitespace();
        if self.peek() == Some(b'}') {
            self.pos = self.pos.saturating_add(1);
            self.leave();
            return Some(Json::Object(members));
        }
        loop {
            self.whitespace();
            let key = self.string()?;
            self.whitespace();
            self.expect(b':')?;
            let value = self.value()?;
            members.push((key, value));
            self.whitespace();
            match self.bump()? {
                b',' => {}
                b'}' => {
                    self.leave();
                    return Some(Json::Object(members));
                }
                _ => return None,
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        self.expect(b'"')?;
        let mut bytes = Vec::new();
        loop {
            let byte = self.bump()?;
            match byte {
                b'"' => return String::from_utf8(bytes).ok(),
                b'\\' => match self.bump()? {
                    b'"' => bytes.push(b'"'),
                    b'\\' => bytes.push(b'\\'),
                    b'/' => bytes.push(b'/'),
                    b'b' => bytes.push(0x08),
                    b'f' => bytes.push(0x0c),
                    b'n' => bytes.push(b'\n'),
                    b'r' => bytes.push(b'\r'),
                    b't' => bytes.push(b'\t'),
                    b'u' => {
                        let character = self.unicode_escape()?;
                        let mut buffer = [0_u8; 4];
                        bytes.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
                    }
                    _ => return None,
                },
                // A raw control byte is not legal JSON text; it must be escaped.
                control if control < 0x20 => return None,
                other => bytes.push(other),
            }
        }
    }

    fn unicode_escape(&mut self) -> Option<char> {
        let high = self.hex4()?;
        if (0xD800..0xDC00).contains(&high) {
            if self.bump()? != b'\\' || self.bump()? != b'u' {
                return None;
            }
            let low = self.hex4()?;
            if !(0xDC00..0xE000).contains(&low) {
                return None;
            }
            let code = 0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00);
            char::from_u32(code)
        } else {
            char::from_u32(high)
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..4 {
            let digit = self.bump()?;
            let digit = char::from(digit).to_digit(16)?;
            value = value.checked_mul(16)?.checked_add(digit)?;
        }
        Some(value)
    }

    fn number(&mut self) -> Option<Json> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos = self.pos.saturating_add(1);
        }
        // The integer part is `0` or a nonzero digit followed by any digits.
        match self.peek()? {
            b'0' => self.pos = self.pos.saturating_add(1),
            b'1'..=b'9' => {
                self.digits();
            }
            _ => return None,
        }
        let mut integer = true;
        if self.peek() == Some(b'.') {
            integer = false;
            self.pos = self.pos.saturating_add(1);
            if !self.digits() {
                return None;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            integer = false;
            self.pos = self.pos.saturating_add(1);
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos = self.pos.saturating_add(1);
            }
            if !self.digits() {
                return None;
            }
        }
        let text = std::str::from_utf8(self.text.get(start..self.pos)?).ok()?;
        if integer && let Ok(value) = text.parse::<usize>() {
            // The writer emits counts as integers, and f64 would round a
            // count above 2^53, losing its last digit on a round trip.
            return Some(Json::Integer(value));
        }
        text.parse::<f64>().ok().filter(|number| number.is_finite()).map(Json::Number)
    }

    /// Consume one or more decimal digits, reporting whether any were present.
    fn digits(&mut self) -> bool {
        let start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos = self.pos.saturating_add(1);
        }
        self.pos > start
    }
}

#[cfg(test)]
mod tests {
    use super::Json;

    #[test]
    fn parses_objects_arrays_strings_and_numbers() {
        let value = Json::parse(r#"{"version":3,"panes":[{"activeTab":1,"tabs":[]}],"split":false,"name":"a\"b"}"#)
            .expect("valid json");
        assert_eq!(value.get("version").and_then(Json::as_usize), Some(3));
        assert_eq!(value.get("split").and_then(Json::as_bool), Some(false));
        assert_eq!(value.get("name").and_then(Json::as_str), Some("a\"b"));
        assert_eq!(value.get("panes").and_then(Json::as_array).map(<[Json]>::len), Some(1));
    }

    #[test]
    fn parses_escapes_and_multibyte_text() {
        let value = Json::parse(r#"{"p":"/tmp/\u00e9/日本","q":"a\nb"}"#).expect("valid json");
        assert_eq!(value.get("p").and_then(Json::as_str), Some("/tmp/é/日本"));
        assert_eq!(value.get("q").and_then(Json::as_str), Some("a\nb"));
    }

    #[test]
    fn a_raw_control_byte_in_a_string_is_refused() {
        assert!(Json::parse("{\"a\":\"line\nbreak\"}").is_none(), "a raw newline is not JSON text");
        assert_eq!(
            Json::parse("{\"a\":\"line\\nbreak\"}").and_then(|value| value.get("a").cloned()),
            Some(Json::String("line\nbreak".to_owned())),
            "the escaped form is the legal one"
        );
    }

    #[test]
    fn a_fractional_number_is_not_an_index() {
        assert_eq!(Json::parse("3.5").and_then(|value| value.as_usize()), None);
        assert_eq!(Json::parse("3.0").and_then(|value| value.as_usize()), Some(3));
    }

    #[test]
    fn rejects_broken_documents() {
        assert!(Json::parse("{").is_none());
        assert!(Json::parse("{\"a\":}").is_none());
        assert!(Json::parse("{\"a\":1} trailing").is_none());
        assert!(Json::parse("[1,2").is_none());
    }

    #[test]
    fn a_deeply_nested_document_is_refused_instead_of_overflowing_the_stack() {
        let deep = format!("{}{}", "[".repeat(500), "]".repeat(500));
        assert!(Json::parse(&deep).is_none());
        let deep_objects = format!("{}{}", "{\"a\":".repeat(500), "1".to_owned() + &"}".repeat(500));
        assert!(Json::parse(&deep_objects).is_none());
    }

    #[test]
    fn accepts_the_json_number_grammar() {
        for text in ["0", "-0", "1", "-12", "0.5", "-0.5", "1e3", "1E+3", "1e-3", "10"] {
            assert!(Json::parse(text).is_some(), "{text} is a JSON number");
        }
    }

    #[test]
    fn rejects_non_json_number_spellings() {
        for text in ["+1", "01", "1.", ".5", "-.5", "1e", "1e+", "--1", "1..2", "-"] {
            assert!(Json::parse(text).is_none(), "{text} is not a JSON number");
        }
    }

    #[test]
    fn out_of_range_and_overflowing_numbers_stay_representable() {
        assert_eq!(Json::parse("1e999"), None, "a non-finite exponent is refused instead of rendering inf");
        assert_eq!(Json::parse("3.0").map(|value| value.render()), Some("3.0".to_owned()));
        let rendered = Json::parse("3.0").expect("a decimal number parses").render();
        assert_eq!(Json::parse(&rendered), Some(Json::Number(3.0)));
        let huge = Json::parse("1e20").expect("1e20 parses");
        assert_eq!(huge.as_usize(), None, "1e20 exceeds usize instead of clamping to u64::MAX");
        assert_eq!(
            Json::parse("18446744073709551615").and_then(|value| value.as_usize()),
            usize::try_from(u64::MAX).ok()
        );
    }

    #[test]
    fn a_large_integer_keeps_every_digit_through_render_and_parse() {
        // 2^53 + 1 is not representable in f64, so only the integer path keeps it.
        let count = usize::try_from(9_007_199_254_740_993u64).expect("a 64-bit target");
        let value = Json::Integer(count);
        assert_eq!(Json::parse(&value.render()), Some(Json::Integer(count)));
    }

    #[test]
    fn round_trips_through_render() {
        let text = r#"{"a":[1,2,3],"b":{"c":"x"},"d":null,"e":true}"#;
        let value = Json::parse(text).expect("valid json");
        let rendered = value.render();
        assert_eq!(Json::parse(&rendered), Some(value));
    }

    #[test]
    fn renders_strings_escaped() {
        let value = Json::Object(vec![
            ("path".to_owned(), Json::String("/tmp/a\"b\\c".to_owned())),
            ("line".to_owned(), Json::String("one\ntwo".to_owned())),
        ]);
        assert_eq!(value.render(), r#"{"path":"/tmp/a\"b\\c","line":"one\ntwo"}"#);
    }

    #[test]
    fn signed_and_unsigned_integer_readers_check_the_range() {
        assert_eq!(Json::parse("42").and_then(|value| value.as_u64()), Some(42));
        assert_eq!(Json::parse("-1").and_then(|value| value.as_i64()), Some(-1));
        assert_eq!(Json::parse("-1").and_then(|value| value.as_u64()), None);
        assert_eq!(Json::parse("18446744073709551615").and_then(|value| value.as_u64()), Some(u64::MAX));
        assert_eq!(Json::parse("1e20").and_then(|value| value.as_u64()), None);
        assert_eq!(Json::parse("9223372036854775808").and_then(|value| value.as_i64()), None);
        assert_eq!(Json::parse("1.5").and_then(|value| value.as_u64()), None);
    }
}
