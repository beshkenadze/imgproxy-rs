const SPECIAL_CONTAINERS: [&str; 3] = ["$root", "$web", "$logs"];

/// Go trims the spaces only here, so a name with spaces around it is valid and
/// is not equal to the one in the lists.
pub(crate) fn is_valid_container_name(name: &str) -> bool {
    let name = name.trim();

    if SPECIAL_CONTAINERS.contains(&name) {
        return true;
    }

    (3..=63).contains(&name.len())
        && name
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_container_names() {
        let (a63, a64) = ("a".repeat(63), "a".repeat(64));

        for (name, valid) in [
            ("test-container", true),
            ("abc", true),
            ("a1-b2", true),
            (&a63, true),
            ("$root", true),
            ("$web", true),
            ("$logs", true),
            ("", false),
            ("ab", false),
            (&a64, false),
            ("denied?", false),
            ("denied#", false),
            ("denied/", false),
            ("denied%3F", false),
            ("a/../b", false),
            ("..", false),
            ("Denied", false),
            ("-abc", false),
            ("abc-", false),
            ("a--b", false),
            ("a.b", false),
            ("$other", false),
        ] {
            assert_eq!(is_valid_container_name(name), valid, "{name}");
        }
    }
}
