//! A small reader for Valve's text KeyValues format (`libraryfolders.vdf`,
//! `appmanifest_*.acf`). Only what SaveSync needs: strings and nested objects.

use anyhow::{bail, Result};

#[derive(Debug, Clone, PartialEq)]
pub enum Vdf {
    Str(String),
    Obj(Vec<(String, Vdf)>),
}

impl Vdf {
    /// First value under `key` (keys are matched without regard to case, like Steam does).
    pub fn get(&self, key: &str) -> Option<&Vdf> {
        match self {
            Vdf::Obj(items) => items
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v),
            Vdf::Str(_) => None,
        }
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Vdf::Str(s) => Some(s),
            Vdf::Obj(_) => None,
        }
    }

    pub fn entries(&self) -> &[(String, Vdf)] {
        match self {
            Vdf::Obj(items) => items,
            Vdf::Str(_) => &[],
        }
    }
}

#[derive(Debug, PartialEq)]
enum Tok {
    Str(String),
    Open,
    Close,
}

fn tokenize(text: &str) -> Result<Vec<Tok>> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        match c {
            c if c.is_whitespace() => {
                chars.next();
            }
            '/' => {
                chars.next();
                if chars.peek() == Some(&'/') {
                    while let Some(c) = chars.next() {
                        if c == '\n' {
                            break;
                        }
                    }
                } else {
                    out.push(Tok::Str("/".into()));
                }
            }
            '{' => {
                chars.next();
                out.push(Tok::Open);
            }
            '}' => {
                chars.next();
                out.push(Tok::Close);
            }
            '[' => {
                // Platform conditions like [$WIN32]: ignore them.
                for c in chars.by_ref() {
                    if c == ']' {
                        break;
                    }
                }
            }
            '"' => {
                chars.next();
                let mut s = String::new();
                loop {
                    match chars.next() {
                        None => bail!("unterminated string in VDF"),
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some(other) => s.push(other),
                            None => bail!("unterminated string in VDF"),
                        },
                        Some(c) => s.push(c),
                    }
                }
                out.push(Tok::Str(s));
            }
            _ => {
                let mut s = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || c == '{' || c == '}' || c == '"' {
                        break;
                    }
                    s.push(c);
                    chars.next();
                }
                out.push(Tok::Str(s));
            }
        }
    }
    Ok(out)
}

/// Parses a whole file into an object of its top-level keys.
pub fn parse(text: &str) -> Result<Vdf> {
    let toks = tokenize(text)?;
    let mut pos = 0;
    let items = parse_items(&toks, &mut pos, true)?;
    Ok(Vdf::Obj(items))
}

fn parse_items(toks: &[Tok], pos: &mut usize, top: bool) -> Result<Vec<(String, Vdf)>> {
    let mut items = Vec::new();
    loop {
        match toks.get(*pos) {
            None if top => return Ok(items),
            None => bail!("missing '}}' in VDF"),
            Some(Tok::Close) if !top => {
                *pos += 1;
                return Ok(items);
            }
            Some(Tok::Close) | Some(Tok::Open) => bail!("unexpected brace in VDF"),
            Some(Tok::Str(key)) => {
                *pos += 1;
                match toks.get(*pos) {
                    Some(Tok::Str(v)) => {
                        *pos += 1;
                        items.push((key.clone(), Vdf::Str(v.clone())));
                    }
                    Some(Tok::Open) => {
                        *pos += 1;
                        let inner = parse_items(toks, pos, false)?;
                        items.push((key.clone(), Vdf::Obj(inner)));
                    }
                    _ => bail!("key '{key}' has no value in VDF"),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_libraryfolders() {
        let text = r#"
"libraryfolders"
{
	"0"
	{
		"path"		"/home/me/.local/share/Steam"
		"apps" { "2379780" "123" }
	}
	// a comment
	"1"
	{
		"path"		"/mnt/games/SteamLibrary"
	}
}"#;
        let v = parse(text).unwrap();
        let lf = v.get("LibraryFolders").unwrap();
        let paths: Vec<_> = lf.entries().iter().filter_map(|(_, e)| e.str("path")).collect();
        assert_eq!(paths, ["/home/me/.local/share/Steam", "/mnt/games/SteamLibrary"]);
    }

    #[test]
    fn handles_escapes_and_bad_input() {
        let v = parse(r#""a" { "b" "C:\\Games\\x" }"#).unwrap();
        assert_eq!(v.get("a").unwrap().str("b"), Some(r"C:\Games\x"));
        assert!(parse(r#""a" { "b" "c" "#).is_err());
    }
}
