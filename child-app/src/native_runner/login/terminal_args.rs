use std::{io, mem::size_of};

pub(super) fn attribute_words(bytes: usize) -> usize {
    bytes.div_ceil(size_of::<usize>())
}

pub(super) fn quote_arg(arg: &str) -> String {
    let mut quoted = String::from("\"");
    let mut slashes = 0;
    for ch in arg.chars() {
        if ch == '\\' {
            slashes += 1;
            continue;
        }
        let count = if ch == '"' { 2 * slashes + 1 } else { slashes };
        quoted.extend(std::iter::repeat_n('\\', count));
        quoted.push(ch);
        slashes = 0;
    }
    quoted.extend(std::iter::repeat_n('\\', 2 * slashes));
    quoted.push('"');
    quoted
}

pub(super) fn terminal_code(code: &str) -> io::Result<Vec<u8>> {
    let mut code = kotoyose_runtime::login::validate_login_code(code)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?
        .into_bytes();
    // ConPTY には Enter を 1 回だけ入力する。
    code.push(b'\r');
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribute_storage_rounds_up_to_aligned_words() {
        let word = size_of::<usize>();
        assert_eq!(attribute_words(0), 0);
        assert_eq!(attribute_words(word), 1);
        assert_eq!(attribute_words(word + 1), 2);
    }

    #[test]
    fn quotes_empty_spaces_embedded_quotes_and_trailing_slashes() {
        assert_eq!(quote_arg(""), r#""""#);
        assert_eq!(
            quote_arg(r"C:\Program Files\agy.exe"),
            r#""C:\Program Files\agy.exe""#
        );
        assert_eq!(quote_arg(r#"a\"b"#), r#""a\\\"b""#);
        assert_eq!(quote_arg(r"a\"), r#""a\\""#);
    }

    #[test]
    fn code_sends_one_enter_and_rejects_line_breaks() {
        assert_eq!(terminal_code("abc").unwrap(), b"abc\r");
        assert!(terminal_code("a\rb").is_err());
        assert!(terminal_code("a\nb").is_err());
    }
}
