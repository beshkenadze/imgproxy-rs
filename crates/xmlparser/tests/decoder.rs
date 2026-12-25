use std::io::{self, Read};

use imgproxy_base::errctx::Error;
use imgproxy_xmlparser::{Decoder, SyntaxError, Token};

/// Returns the data, then the error.
struct FailingReader<'a>(&'a [u8], io::ErrorKind);

impl Read for FailingReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buf)? {
            0 => Err(io::Error::new(self.1, "reader failed")),
            n => Ok(n),
        }
    }
}

#[test]
fn finds_the_root_without_reading_the_rest() {
    let r = FailingReader(b"<?xml version='1.0'?><s:svg a='b'>", io::ErrorKind::Other);
    let mut dec = Decoder::new(r);

    assert!(matches!(dec.token().unwrap(), Some(Token::ProcInst(_))));
    let Some(Token::StartElement(start)) = dec.token().unwrap() else {
        panic!("expected a start element");
    };
    assert_eq!(start.name.space(), b"s");
    assert_eq!(start.name.local(), b"svg");
    assert_eq!(start.attrs.get("a"), Some(&b"b"[..]));
}

#[test]
fn passes_reader_errors_through() {
    // The first input is shorter than a BOM, the others fail inside of a
    // token and of a text.
    for input in ["<a", "<a b='1234567", "some text"] {
        let r = FailingReader(input.as_bytes(), io::ErrorKind::UnexpectedEof);
        let mut dec = Decoder::new(r);

        for _ in 0..2 {
            let err = dec.token().unwrap_err();
            let io_err = err.downcast_ref::<io::Error>().expect("an I/O error");
            assert_eq!(io_err.kind(), io::ErrorKind::UnexpectedEof);
            assert_eq!(err.to_string(), "reader failed");
        }
    }
}

#[test]
fn reader_error_keeps_its_context_on_every_call() {
    struct TooBig;

    impl Read for TooBig {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(Error::text("too big")
                .with_status_code(413)
                .with_public_message("Too big")
                .with_should_report(false)
                .into())
        }
    }

    let mut dec = Decoder::new(TooBig);

    for _ in 0..3 {
        let err = dec.token().unwrap_err();
        assert_eq!(err.to_string(), "too big");
        assert_eq!(err.status_code(), 413);
        assert_eq!(err.public_message(), "Too big");
        assert!(!err.should_report());
    }
}

#[test]
fn end_and_errors_are_sticky() {
    let mut dec = Decoder::new(&b"text"[..]);
    assert!(matches!(dec.token(), Ok(Some(Token::Text(_)))));
    assert!(matches!(dec.token(), Ok(None)));
    assert!(matches!(dec.token(), Ok(None)));

    let mut dec = Decoder::new(&b"< a><b>"[..]);
    for _ in 0..2 {
        assert!(dec.token().unwrap_err().is::<SyntaxError>());
    }
}

#[test]
fn unsupported_encoding_fails_after_the_declaration() {
    let mut dec = Decoder::new(&b"<?xml encoding='nope'?><a/>"[..]);

    let Some(Token::ProcInst(inst)) = dec.token().unwrap() else {
        panic!("expected a processing instruction");
    };
    assert_eq!(inst.inst, b" encoding='nope'");
    assert!(!dec.token().unwrap_err().is::<SyntaxError>());
}

#[test]
fn flushes_the_rest_of_the_input() {
    let rest = "<b/>".repeat(5_000);
    let input = format!("<?xml encoding='latin1'?>{rest}");
    let mut dec = Decoder::new(input.as_bytes());
    dec.token().unwrap();

    let mut out = Vec::new();
    dec.flush_to(&mut out).unwrap();

    assert_eq!(out, rest.as_bytes());
}
