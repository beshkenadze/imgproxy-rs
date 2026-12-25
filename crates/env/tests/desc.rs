use imgproxy_env::{self as env, Env, JoinError};

const TEST_INT: env::Int = env::int("TEST_INT");

#[test]
fn variable_read_correctly() {
    let mut result = 0;
    TEST_INT
        .parse(&Env::from_pairs([("TEST_INT", "42")]), &mut result)
        .unwrap();
    assert_eq!(result, 42);
}

#[test]
fn missing_empty_and_blank_variables_keep_the_value() {
    for vars in [
        Env::default(),
        Env::from_pairs([("TEST_INT", "")]),
        Env::from_pairs([("TEST_INT", " \t")]),
    ] {
        let mut result = 123;
        TEST_INT.parse(&vars, &mut result).unwrap();
        assert_eq!(result, 123);
    }
}

#[test]
fn parse_failure() {
    let mut result = 123;
    let err = TEST_INT
        .parse(
            &Env::from_pairs([("TEST_INT", "not_a_number")]),
            &mut result,
        )
        .unwrap_err();

    assert_eq!(
        err.to_string(),
        "invalid TEST_INT value (format: int): parse error: \
         strconv.Atoi: parsing \"not_a_number\": invalid syntax, \
         see https://docs.imgproxy.net/configuration/options#TEST_INT"
    );
    assert_eq!(result, 123);
}

#[test]
fn custom_format_and_docs_url() {
    static DESC: env::Int = env::int("TEST_INT")
        .with_format("custom integer format")
        .with_docs_url("https://custom.docs.url");

    assert_eq!(
        DESC.error_empty().to_string(),
        "invalid TEST_INT value (format: custom integer format): cannot be empty, \
         see https://custom.docs.url"
    );
}

#[test]
fn error_texts() {
    for (err, want) in [
        (TEST_INT.error_parse("boom"), "failed to parse: boom"),
        (TEST_INT.error_empty(), "cannot be empty"),
        (TEST_INT.error_range(), "out of range"),
        (
            TEST_INT.error_zero_or_negative(),
            "cannot be zero or negative",
        ),
        (TEST_INT.error_negative(), "cannot be negative"),
        (TEST_INT.errorf(format_args!("bad {}", 1)), "bad 1"),
    ] {
        assert_eq!(
            err.to_string(),
            format!(
                "invalid TEST_INT value (format: int): {want}, \
                 see https://docs.imgproxy.net/configuration/options#TEST_INT"
            )
        );
    }
}

#[test]
fn zero_value_descriptor_parses_to_nothing() {
    let mut result = "kept".to_owned();
    env::String::none()
        .parse(&Env::from_pairs([("", "x")]), &mut result)
        .unwrap();
    assert_eq!(result, "kept");
}

#[test]
fn join_reports_every_error() {
    assert!(env::join([Ok(()), Ok(())]).is_ok());

    let (a, b) = (TEST_INT.error_empty(), TEST_INT.error_range());
    let want = format!("{a}\n{b}");
    let err = env::join([Err(a), Ok(()), Err(b)]).unwrap_err();

    assert_eq!(err.to_string(), want);
    assert_eq!(err.downcast_ref::<JoinError>().unwrap().errors().len(), 2);
}
