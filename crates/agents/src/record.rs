//! A session may contain a very large bookkeeping record. Look for the
//! markers for this particular reader before allocating a large buffer.
//! No length limit on a message, even if its marker is near the end.
use memchr::memmem::Finder;
use std::io::{self, BufRead, Read, Seek, SeekFrom};

const CHUNK: usize = 128 << 10;

/// Read at most one line up to the snapshot boundary. Return the number
/// of bytes consumed even when a long unrelated record leaves `line` empty.
/// The caller still checks its markers for short records.
pub fn record_line(
    file: &mut (impl BufRead + Seek),
    left: u64,
    line: &mut Vec<u8>,
    markers: &[Finder<'_>],
) -> io::Result<u64> {
    line.clear();
    let mut read = 0;
    loop {
        let amount = (left - read).min(CHUNK as u64);
        let n = file.by_ref().take(amount).read_until(b'\n', line)? as u64;
        let first = read == 0;
        read += n;
        let complete = n < amount || read == left || line.ends_with(b"\n");
        if first && complete {
            return Ok(read);
        }
        if markers.iter().any(|m| m.find(line).is_some()) {
            if !first {
                // A rare late marker. Reread only this line. Never cross
                // the observed file size if the agent is writing to it.
                let back = i64::try_from(read).map_err(io::Error::other)?;
                file.seek(SeekFrom::Current(-back))?;
                line.clear();
                read = 0;
            }
            read += file.by_ref().take(left - read).read_until(b'\n', line)? as u64;
            return Ok(read);
        }
        if complete {
            line.clear();
            return Ok(read);
        }
        // A marker can straddle two chunks.
        let overlap = markers
            .iter()
            .map(|m| m.needle().len())
            .max()
            .unwrap_or(0)
            .saturating_sub(1);
        let start = line.len().saturating_sub(overlap);
        line.drain(..start);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Cursor};

    #[test]
    fn a_late_or_split_marker_keeps_the_whole_record_and_only_that_record() {
        let key = b"message";
        let markers = [Finder::new(key)];
        for at in [
            0,
            CHUNK - 1,
            CHUNK,
            CHUNK * 2 - 3,
            CHUNK * 3,
            CHUNK * 3 + 27,
        ] {
            let mut first = vec![b'a'; at];
            first.extend_from_slice(key);
            first.extend_from_slice(b" is here\n");
            let mut data = first.clone();
            data.extend_from_slice(b"another\npartial suffix");
            let mut input = BufReader::with_capacity(705, Cursor::new(data));
            let mut line = Vec::new();
            assert_eq!(
                record_line(&mut input, u64::MAX, &mut line, &markers).unwrap(),
                first.len() as u64
            );
            assert_eq!(line, first);
            assert_eq!(record_line(&mut input, 8, &mut line, &markers).unwrap(), 8);
            assert_eq!(line, b"another\n");
            assert_eq!(record_line(&mut input, 4, &mut line, &markers).unwrap(), 4);
            assert_eq!(line, b"part");
        }
    }

    #[test]
    fn bookkeeping_uses_bounded_space_and_a_snapshot_can_end_inside_a_line() {
        let markers = [Finder::new(b"answer")];
        let mut data = vec![b'x'; CHUNK * 40];
        data.extend_from_slice(b"\nanswer\n");
        let mut file = Cursor::new(data);
        let mut line = Vec::new();
        let size = (CHUNK * 40 + 1) as u64;
        assert_eq!(
            record_line(&mut file, u64::MAX, &mut line, &markers).unwrap(),
            size
        );
        assert!(line.is_empty() && line.capacity() <= CHUNK * 2);
        assert_eq!(record_line(&mut file, 0, &mut line, &markers).unwrap(), 0);
        assert_eq!(
            record_line(&mut file, u64::MAX, &mut line, &markers).unwrap(),
            7
        );
        assert_eq!(line, b"answer\n");
        file.set_position(0);
        assert_eq!(
            record_line(&mut file, size - 1, &mut line, &markers).unwrap(),
            size - 1
        );
        assert!(line.is_empty());
    }
}
