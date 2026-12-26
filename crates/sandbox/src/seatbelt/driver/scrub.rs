//! Exact byte filtering for the two short-lived proxy credential forms. The
//! ordinary text redactor cannot be used on arbitrary binary child output.
use crate::{Streams, network::Proxy};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::{self, Write};

pub(super) struct Scrub<'a> {
    stdout: Filter<'a>,
    stderr: Filter<'a>,
}

impl<'a> Scrub<'a> {
    pub(super) fn new(proxy: Option<&Proxy>, streams: Streams<'a>) -> Self {
        let token = proxy.map(Proxy::token);
        Self {
            stdout: Filter::new(streams.stdout, token),
            stderr: Filter::new(streams.stderr, token),
        }
    }

    pub(super) fn streams(&mut self) -> Streams<'_> {
        Streams {
            stdout: &mut self.stdout,
            stderr: &mut self.stderr,
        }
    }

    pub(super) fn finish(&mut self) -> io::Result<()> {
        self.stdout.finish().and(self.stderr.finish())
    }
}

struct Filter<'a> {
    sink: &'a mut (dyn Write + Send),
    patterns: Option<[Vec<u8>; 2]>,
    pending: Vec<u8>,
}

impl<'a> Filter<'a> {
    fn new(sink: &'a mut (dyn Write + Send), credential: Option<&str>) -> Self {
        Self {
            sink,
            patterns: credential.map(|s| {
                [
                    s.as_bytes().to_vec(),
                    STANDARD.encode(format!("otto:{s}")).into_bytes(),
                ]
            }),
            pending: Vec::new(),
        }
    }

    fn finish(&mut self) -> io::Result<()> {
        self.sink.write_all(&self.pending)?;
        self.pending.clear();
        Ok(())
    }
}

impl Write for Filter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(patterns) = &self.patterns else {
            return self.sink.write(bytes);
        };
        self.pending.extend_from_slice(bytes);
        let mut start = 0;
        let mut i = 0;
        while i < self.pending.len() {
            let rest = &self.pending[i..];
            if let Some(found) = patterns.iter().find(|pattern| rest.starts_with(pattern)) {
                self.sink.write_all(&self.pending[start..i])?;
                self.sink.write_all(b"[redacted]")?;
                i += found.len();
                start = i;
            } else if patterns.iter().any(|pattern| pattern.starts_with(rest)) {
                break;
            } else {
                i += 1;
            }
        }
        self.sink.write_all(&self.pending[start..i])?;
        self.pending.drain(..i);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.sink.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_binary_and_hides_both_forms_across_flushes() {
        let mut out = Vec::new();
        let mut filter = Filter::new(&mut out, Some("synthetic"));
        let basic = STANDARD.encode("otto:synthetic");
        for byte in format!("synthetic|{basic}|syn").bytes() {
            filter.write_all(&[byte]).unwrap();
            filter.flush().unwrap();
        }
        filter.write_all(&[255]).unwrap();
        filter.finish().unwrap();
        assert_eq!(out, b"[redacted]|[redacted]|syn\xff");
    }
}
