#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UrlOption {
    pub name: String,
    /// Never empty.
    pub args: Vec<String>,
}

/// Parses the leading path parts that have arguments. Returns the options and
/// the rest of the parts.
pub(crate) fn parse_url_options<'a, 'b>(
    parts: &'a [&'b str],
    arguments_separator: &str,
) -> (Vec<UrlOption>, &'a [&'b str]) {
    let parsed: Vec<UrlOption> = parts
        .iter()
        .map_while(|part| {
            let (name, args) = part.split_once(arguments_separator)?;
            Some(UrlOption {
                name: name.to_owned(),
                args: args.split(arguments_separator).map(str::to_owned).collect(),
            })
        })
        .collect();

    let rest = &parts[parsed.len()..];
    (parsed, rest)
}
