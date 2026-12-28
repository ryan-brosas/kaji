use std::io::{self, BufRead, Read};

/// Maximum record size in bytes, including the line ending.
pub const MAX_BYTES: usize = 65_536;

/// A complete payload with its LF or CRLF line ending removed.
pub struct Frame(pub(super) Vec<u8>);

/// Read one frame, returning `None` only at a clean EOF.
///
/// A truncated frame returns `UnexpectedEof`; a record without LF within the
/// limit returns `InvalidData`. Callers must close the input after an error.
pub fn read_frame(input: &mut impl BufRead) -> io::Result<Option<Frame>> {
    let mut bytes = Vec::new();
    let count = input.take(MAX_BYTES as u64).read_until(b'\n', &mut bytes)?;

    if count == 0 {
        return Ok(None);
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
        return Ok(Some(Frame(bytes)));
    }
    if count == MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    Err(io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "truncated frame",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn reads_multiple_frames_at_every_byte_split() {
        let wire = "a€𐍈\r\né界\n".as_bytes();
        for split in 0..=wire.len() {
            let mut input = Cursor::new(&wire[..split]).chain(Cursor::new(&wire[split..]));
            assert_eq!(
                read_frame(&mut input).unwrap().unwrap().0,
                "a€𐍈".as_bytes(),
                "split {split}"
            );
            assert_eq!(
                read_frame(&mut input).unwrap().unwrap().0,
                "é界".as_bytes(),
                "split {split}"
            );
            assert!(read_frame(&mut input).unwrap().is_none(), "split {split}");
        }
    }

    #[test]
    fn removes_only_the_cr_in_a_crlf_delimiter() {
        let mut input = &b"one\r\r\ntwo\r\n"[..];
        assert_eq!(read_frame(&mut input).unwrap().unwrap().0, b"one\r");
        assert_eq!(read_frame(&mut input).unwrap().unwrap().0, b"two");
    }

    #[test]
    fn returns_empty_frames_for_lf_and_crlf() {
        let mut input = &b"\n\r\n"[..];
        assert_eq!(read_frame(&mut input).unwrap().unwrap().0, b"");
        assert_eq!(read_frame(&mut input).unwrap().unwrap().0, b"");
        assert!(read_frame(&mut input).unwrap().is_none());
    }

    #[test]
    fn returns_invalid_utf8_as_a_complete_frame() {
        let mut input = &b"\xff\xc3\n"[..];
        assert_eq!(read_frame(&mut input).unwrap().unwrap().0, b"\xff\xc3");
    }

    #[test]
    fn accepts_the_maximum_record_size_including_delimiter() {
        for delimiter in [&b"\n"[..], &b"\r\n"[..]] {
            let mut wire = vec![b'x'; MAX_BYTES - delimiter.len()];
            wire.extend_from_slice(delimiter);
            wire.extend_from_slice(b"next\n");
            let mut input = Cursor::new(wire);

            assert_eq!(
                read_frame(&mut input).unwrap().unwrap().0,
                vec![b'x'; MAX_BYTES - delimiter.len()]
            );
            assert_eq!(read_frame(&mut input).unwrap().unwrap().0, b"next");
        }
    }

    #[test]
    fn rejects_oversize_without_consuming_beyond_the_limit() {
        let mut wire = vec![b'x'; MAX_BYTES * 2];
        wire.push(b'\n');
        let mut input = Cursor::new(wire);

        assert_eq!(
            read_frame(&mut input).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(input.position(), MAX_BYTES as u64);
    }

    #[test]
    fn rejects_a_full_unterminated_record_even_at_eof() {
        let wire = vec![b'x'; MAX_BYTES];
        assert_eq!(
            read_frame(&mut &wire[..]).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn reports_truncated_eof() {
        for wire in [&b"x"[..], &b"x\r"[..], &b"\xe2\x82"[..]] {
            assert_eq!(
                read_frame(&mut &*wire).err().unwrap().kind(),
                io::ErrorKind::UnexpectedEof
            );
        }
    }
}
