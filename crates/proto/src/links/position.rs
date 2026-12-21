
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub line: u32,
    pub column: Option<u32>,
    pub end_line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Split {
    Plain(String),
    At(String, Position),
    Invalid,
}

pub fn split(target: &str) -> Split {
    let (path, pos) = match fragment(target) {
        Frag::Invalid => return Split::Invalid,
        Frag::Plain(p) => (p, None),
        Frag::At(p, pos) => (p, Some(pos)),
    };
    match suffix(&path) {
        Frag::Invalid => Split::Invalid,
        Frag::Plain(p) => match pos {
            Some(pos) => Split::At(p, pos),
            None => Split::Plain(p),
        },
        Frag::At(p, pos2) => Split::At(p, pos.unwrap_or(pos2)),
    }
}

enum Frag {
    Plain(String),
    At(String, Position),
    Invalid,
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn line_column(s: &str) -> Option<(u32, Option<u32>)> {
    if let Some((l, c)) = s.split_once('C') {
        if digits(l) && digits(c) {
            return Some((l.parse().ok()?, Some(c.parse().ok()?)));
        }
        return None;
    }
    if digits(s) {
        return Some((s.parse().ok()?, None));
    }
    None
}

fn fragment(target: &str) -> Frag {
    let Some((path, frag)) = target.rsplit_once('#') else {
        return Frag::Plain(target.to_string());
    };
    if frag.is_empty() {
        return Frag::Plain(path.to_string());
    }
    if frag.contains('/') {
        return Frag::Plain(target.to_string());
    }
    let Some(rest) = frag.strip_prefix('L') else {
        return Frag::Plain(path.to_string());
    };
    let (start, finish) = match rest.split_once('-') {
        Some((a, b)) => (a, Some(b)),
        None => (rest, None),
    };
    let Some((line, column)) = line_column(start) else {
        return Frag::Plain(path.to_string());
    };
    if line == 0 || column == Some(0) {
        return Frag::Invalid;
    }
    let mut end_line = None;
    if let Some(finish) = finish {
        let f = finish.strip_prefix('L').unwrap_or(finish);
        let Some((e, ec)) = line_column(f) else {
            return Frag::Plain(path.to_string());
        };
        if e < line || ec == Some(0) {
            return Frag::Invalid;
        }
        if e > line {
            end_line = Some(e);
        }
    }
    Frag::At(path.to_string(), Position { line, column, end_line })
}

fn suffix(target: &str) -> Frag {
    let Some(idx) = target.rfind(':') else {
        return Frag::Plain(target.to_string());
    };
    let before = &target[..idx];
    let last = &target[idx + 1..];
    if let Some((a, b)) = last.split_once('-') {
        if !digits(a) || !digits(b) {
            return Frag::Plain(target.to_string());
        }
        let (Some(start), Some(finish)) = (a.parse::<u32>().ok(), b.parse::<u32>().ok()) else {
            return Frag::Plain(target.to_string());
        };
        if start == 0 || finish < start {
            return Frag::Invalid;
        }
        return Frag::At(
            before.to_string(),
            Position { line: start, column: None, end_line: (finish > start).then_some(finish) },
        );
    }
    if digits(last) {
        let Some(n) = last.parse::<u32>().ok() else {
            return Frag::Plain(target.to_string());
        };
        if n == 0 {
            return Frag::Invalid;
        }
        if let Some(idx2) = before.rfind(':') {
            let mid = &before[idx2 + 1..];
            if digits(mid) {
                let Some(line) = mid.parse::<u32>().ok() else {
                    return Frag::Plain(target.to_string());
                };
                if line == 0 {
                    return Frag::Invalid;
                }
                return Frag::At(
                    before[..idx2].to_string(),
                    Position { line, column: Some(n), end_line: None },
                );
            }
        }
        return Frag::At(before.to_string(), Position { line: n, column: None, end_line: None });
    }
    Frag::Plain(target.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(line: u32, column: Option<u32>, end_line: Option<u32>) -> Position {
        Position { line, column, end_line }
    }

    #[test]
    fn colon_forms() {
        assert_eq!(split("a.rs:12"), Split::At("a.rs".into(), pos(12, None, None)));
        assert_eq!(split("a.rs:12:5"), Split::At("a.rs".into(), pos(12, Some(5), None)));
        assert_eq!(split("a.rs:12-20"), Split::At("a.rs".into(), pos(12, None, Some(20))));
        assert_eq!(split("a.rs:12-12"), Split::At("a.rs".into(), pos(12, None, None)));
    }

    #[test]
    fn fragment_forms() {
        assert_eq!(split("a.rs#L12"), Split::At("a.rs".into(), pos(12, None, None)));
        assert_eq!(split("a.rs#L12C5"), Split::At("a.rs".into(), pos(12, Some(5), None)));
        assert_eq!(split("a.rs#L12-L20"), Split::At("a.rs".into(), pos(12, None, Some(20))));
        assert_eq!(split("a.rs#L12-L12"), Split::At("a.rs".into(), pos(12, None, None)));
        assert_eq!(split("a.rs#L12C5-L20"), Split::At("a.rs".into(), pos(12, Some(5), Some(20))));
    }

    #[test]
    fn overflowing_numbers_are_not_positions() {
        assert_eq!(split("a.rs:99999999999"), Split::Plain("a.rs:99999999999".into()));
        assert_eq!(split("a.rs:5:99999999999"), Split::Plain("a.rs:5:99999999999".into()));
        assert_eq!(split("a.rs:1-99999999999"), Split::Plain("a.rs:1-99999999999".into()));
        assert_eq!(split("a.rs:99999999999:5"), Split::Plain("a.rs:99999999999:5".into()));
        assert_eq!(split("log:20261130123456"), Split::Plain("log:20261130123456".into()));
    }

    #[test]
    fn line_zero_and_backwards_range_are_not_links() {
        for t in ["a.rs:0", "a.rs:12:0", "a.rs:0:5", "a.rs:0-5", "a.rs:20-12", "a.rs#L0", "a.rs#L0C5", "a.rs#L12C0", "a.rs#L20-L12"] {
            assert_eq!(split(t), Split::Invalid, "{t}");
        }
    }

    #[test]
    fn non_positions_stay_or_drop() {
        assert_eq!(split("a.rs#heading"), Split::Plain("a.rs".into()));
        assert_eq!(split("a.rs#"), Split::Plain("a.rs".into()));
        assert_eq!(split("a.rs#/x"), Split::Plain("a.rs#/x".into()));
        assert_eq!(split("a.rs:abc"), Split::Plain("a.rs:abc".into()));
        assert_eq!(split("a.rs:1x-2"), Split::Plain("a.rs:1x-2".into()));
        assert_eq!(split("src/a.rs"), Split::Plain("src/a.rs".into()));
        assert_eq!(split("a.rs:7#L12"), Split::At("a.rs".into(), pos(12, None, None)));
    }
}
