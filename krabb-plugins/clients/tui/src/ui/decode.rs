//! Decodes the engine's output stream, which arrives in reads that may end inside a character.

/// Text decoded from a byte stream, holding back a character a read cut short until the rest of
/// it arrives: decoded alone, each half would show as a replacement mark.
#[derive(Default)]
pub(super) struct Decoder {
    pending: Vec<u8>,
}

impl Decoder {
    pub(super) fn text(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);

        let whole = self.pending.len() - unfinished(&self.pending);
        let text = String::from_utf8_lossy(&self.pending[..whole]).into_owned();

        self.pending.drain(..whole);

        text
    }
}

/// How many bytes at the end of BYTES begin a character without finishing it.
fn unfinished(bytes: &[u8]) -> usize {
    for back in 1..=bytes.len().min(3) {
        let byte = bytes[bytes.len() - back];

        if byte & 0xc0 == 0x80 {
            continue;
        }

        let needed = match byte {
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => 1,
        };

        return if needed > back { back } else { 0 };
    }

    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_split_across_reads_arrives_whole() {
        let text = "a界é🦀";

        for cut in 0..=text.len() {
            let mut decoder = Decoder::default();
            let (first, second) = text.as_bytes().split_at(cut);

            assert_eq!(decoder.text(first) + &decoder.text(second), text, "cut at {cut}");
        }
    }

    #[test]
    fn bytes_that_are_no_text_still_show() {
        let mut decoder = Decoder::default();

        assert_eq!(decoder.text(b"a\xffb"), "a\u{fffd}b");
        assert_eq!(decoder.text(b"\x80\x80\x80\x80"), "\u{fffd}".repeat(4));
    }
}
