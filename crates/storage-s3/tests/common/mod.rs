use imgproxy_env::Env;

/// Keys of the test, and nothing from the files of the machine.
pub fn env(pairs: &[(&str, &str)]) -> Env {
    let mut env = Env::from_pairs([
        ("AWS_CONFIG_FILE", "/nonexistent/config"),
        ("AWS_SHARED_CREDENTIALS_FILE", "/nonexistent/credentials"),
        ("AWS_ACCESS_KEY_ID", "TEST"),
        ("AWS_SECRET_ACCESS_KEY", "TEST"),
    ]);
    for (name, value) in pairs {
        env.insert(*name, *value);
    }
    env
}

pub fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}
