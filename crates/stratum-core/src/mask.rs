//! WinRAR-style file masks.

/// Case-insensitive wildcard match of a file *name* (not path) against one mask:
/// `*` = any run of characters, `?` = exactly one character. `*.*` matches every name,
/// including names without a dot (WinRAR / DOS behaviour).
pub fn matches(name: &str, mask: &str) -> bool {
    if mask == "*" || mask == "*.*" {
        return true;
    }
    let n: Vec<char> = name.chars().flat_map(|c| c.to_lowercase()).collect();
    let m: Vec<char> = mask.chars().flat_map(|c| c.to_lowercase()).collect();
    wildcard_match(&n, &m)
}

fn wildcard_match(text: &[char], pat: &[char]) -> bool {
    let (mut ti, mut pi) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None::<usize>, 0usize);

    while ti < text.len() {
        if pi < pat.len() && (pat[pi] == '?' || pat[pi] == text[ti]) {
            ti += 1;
            pi += 1;
        } else if pi < pat.len() && pat[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

/// Splits a user-typed list ("*.txt;*.doc  readme.*") on ';', ',' and whitespace,
/// dropping empty parts.
pub fn parse_list(text: &str) -> Vec<String> {
    text.split(|c: char| c == ';' || c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

/// True when `name` matches any of `masks`.
pub fn matches_any(name: &str, masks: &[String]) -> bool {
    masks.iter().any(|m| matches(name, m))
}
