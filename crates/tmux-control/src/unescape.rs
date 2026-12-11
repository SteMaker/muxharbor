//! Decoding of `%output` payloads.
//!
//! tmux escapes bytes below 0x20 and the backslash itself as `\ooo` (three octal
//! digits). Everything else is passed through verbatim, which may include
//! arbitrary non-UTF-8 bytes, so we operate on bytes.

pub fn unescape_output(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let b = input[i];
        if b == b'\\' && i + 4 <= input.len() && is_octal_triplet(&input[i + 1..i + 4]) {
            let v = (input[i + 1] - b'0') as u32 * 64
                + (input[i + 2] - b'0') as u32 * 8
                + (input[i + 3] - b'0') as u32;
            out.push(v as u8);
            i += 4;
        } else {
            out.push(b);
            i += 1;
        }
    }
    out
}

fn is_octal_triplet(s: &[u8]) -> bool {
    s.len() == 3 && s.iter().all(|c| (b'0'..=b'7').contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_control_chars_and_backslash() {
        assert_eq!(unescape_output(br"a\015\012b"), b"a\r\nb");
        assert_eq!(unescape_output(br"\134"), b"\\");
        assert_eq!(unescape_output(br"\033[1m"), b"\x1b[1m");
    }

    #[test]
    fn passes_through_other_bytes() {
        assert_eq!(unescape_output("ä€".as_bytes()), "ä€".as_bytes());
        assert_eq!(unescape_output(br"\9"), br"\9");
        assert_eq!(unescape_output(br"trailing\01"), br"trailing\01");
    }
}
