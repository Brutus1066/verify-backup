//! `--exclude` patterns. `*` and `?` stay within one name, `**` crosses folders.
//! A pattern without a slash matches a name anywhere, as in `.gitignore`.

use std::path::{Component, Path};

#[derive(Clone, Debug, Default)]
pub struct Excludes(Vec<Vec<String>>);

impl Excludes {
    pub fn new(patterns: &[String]) -> Result<Self, String> {
        let parse = |pattern: &String| {
            let text = pattern.replace('\\', "/");
            let parts: Vec<String> = text
                .trim_start_matches("./")
                .split('/')
                .filter(|part| !part.is_empty())
                .map(fold)
                .collect();
            if parts.is_empty() || parts.iter().any(|p| p == "..") || parts == ["**"] {
                return Err(format!("{pattern:?} is no pattern --exclude can use"));
            }
            let is_name = !text.trim_end_matches('/').contains('/');
            let anywhere = is_name.then(|| "**".to_string());
            Ok(anywhere.into_iter().chain(parts).collect())
        };
        patterns
            .iter()
            .map(parse)
            .collect::<Result<_, _>>()
            .map(Self)
    }

    /// For the path itself. What is in an excluded folder is never listed.
    pub fn matches(&self, path: &Path) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let names: Vec<String> = path
            .components()
            .filter_map(|part| match part {
                Component::Normal(name) => Some(fold(&name.to_string_lossy())),
                _ => None,
            })
            .collect();
        self.0.iter().any(|pattern| path_matches(pattern, &names))
    }

    /// For a path, or any folder it is in.
    pub fn covers(&self, path: &Path) -> bool {
        path.ancestors()
            .filter(|part| !part.as_os_str().is_empty())
            .any(|part| self.matches(part))
    }
}

/// Windows ignores case in names.
fn fold(name: &str) -> String {
    if cfg!(windows) {
        name.to_lowercase()
    } else {
        name.into()
    }
}

fn path_matches(pattern: &[String], names: &[String]) -> bool {
    match pattern.split_first() {
        None => names.is_empty(),
        Some((first, rest)) if first == "**" => {
            (0..=names.len()).any(|skip| path_matches(rest, &names[skip..]))
        }
        Some((first, rest)) => names
            .split_first()
            .is_some_and(|(name, names)| name_matches(first, name) && path_matches(rest, names)),
    }
}

fn name_matches(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    let (mut p, mut n) = (0, 0);
    // Where to go on when the last `*` has to take one more character.
    let mut retry = None;
    while n < name.len() {
        if pattern.get(p) == Some(&'*') {
            retry = Some((p + 1, n));
            p += 1;
        } else if pattern.get(p).is_some_and(|&c| c == '?' || c == name[n]) {
            p += 1;
            n += 1;
        } else if let Some((after, from)) = retry {
            retry = Some((after, from + 1));
            p = after;
            n = from + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        let covers = |pattern: &str, path: &str| {
            let excludes = Excludes::new(&[pattern.to_string()]).unwrap();
            excludes.covers(Path::new(path))
        };
        for (pattern, path) in [
            ("*.tmp", "a/b.tmp"),
            ("node_modules", "x/node_modules/y/z.js"),
            ("node_modules/", "node_modules/z.js"),
            ("a/*.txt", "a/b.txt"),
            ("/a", "a/b"),
            ("a/**/c", "a/x/y/c"),
            ("a/**/c", "a/c"),
            ("a\\b", "a/b/c"),
            ("?b*d*", "abcde"),
        ] {
            assert!(covers(pattern, path), "{pattern} {path}");
        }
        for (pattern, path) in [
            ("*.tmp", "a/b.tmpl"),
            ("a/*.txt", "a/x/b.txt"),
            ("a/*.txt", "x/a/b.txt"),
            ("b", "abc"),
            ("?", ""),
        ] {
            assert!(!covers(pattern, path), "{pattern} {path}");
        }
        for pattern in ["", "/", "**", "../a"] {
            assert!(Excludes::new(&[pattern.to_string()]).is_err(), "{pattern}");
        }
    }
}
