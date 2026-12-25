use imgproxy_env::{Env, load};

fn env_with_file(content: &str) -> (tempfile::NamedTempFile, Env) {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), content).unwrap();
    let env = Env::from_pairs([
        (
            "IMGPROXY_ENV_LOCAL_FILE_PATH",
            file.path().to_str().unwrap(),
        ),
        ("IMGPROXY_KEY", "from process"),
        ("OTHER", "kept"),
    ]);
    (file, env)
}

#[test]
fn local_file_overrides_the_environment() {
    let (_file, mut env) = env_with_file("IMGPROXY_KEY=file\nIMGPROXY_SALT=$OTHER-salt\n");
    load(&mut env).unwrap();

    assert_eq!(env.get("IMGPROXY_KEY"), Some("file"));
    assert_eq!(env.get("IMGPROXY_SALT"), Some("kept-salt"));
    assert_eq!(env.get("OTHER"), Some("kept"));
}

#[test]
fn nothing_to_load() {
    load(&mut Env::default()).unwrap();

    let (_file, mut env) = env_with_file("");
    load(&mut env).unwrap();
    assert_eq!(env.get("IMGPROXY_KEY"), Some("from process"));
}

#[test]
fn missing_file_is_ignored() {
    let mut env = Env::from_pairs([("IMGPROXY_ENV_LOCAL_FILE_PATH", "/nonexistent")]);
    load(&mut env).unwrap();
}

#[test]
fn invalid_files() {
    for (content, want) in [
        (
            "nonsense",
            "can't parse config from local file: Can't separate key from value",
        ),
        (
            "=x",
            "can't set  env variable from local file: setenv: invalid argument",
        ),
    ] {
        let (_file, mut env) = env_with_file(content);
        assert_eq!(load(&mut env).unwrap_err().to_string(), want);
    }
}
