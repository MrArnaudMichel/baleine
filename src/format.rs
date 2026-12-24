//! Formatting helpers: sizes, relative dates, ids, and a small ANSI SGR parser
//! used to colourise container logs.

use gettextrs::gettext;

/// Human readable size, using decimal units like the Docker CLI ("12.3 MB").
pub fn bytes(n: i64) -> String {
    let n = n.max(0) as f64;
    const UNITS: [&str; 6] = ["B", "kB", "MB", "GB", "TB", "PB"];
    let mut v = n;
    let mut i = 0;
    while v >= 1000.0 && i < UNITS.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{} {}", v as i64, UNITS[i])
    } else if v >= 100.0 {
        format!("{:.0} {}", v, UNITS[i])
    } else {
        format!("{:.1} {}", v, UNITS[i])
    }
}

/// Binary size ("1.5 GiB"), used for memory figures.
pub fn bytes_bin(n: u64) -> String {
    let mut v = n as f64;
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{} {}", n, UNITS[0])
    } else {
        format!("{:.1} {}", v, UNITS[i])
    }
}

pub fn short_id(id: &str) -> String {
    let id = id.strip_prefix("sha256:").unwrap_or(id);
    id.chars().take(12).collect()
}

fn plural(n: i64, one: &str, many: &str) -> String {
    let fmt = if n == 1 { gettext(one) } else { gettext(many) };
    fmt.replace("{}", &n.to_string())
}

/// "3 minutes ago" from a unix timestamp (seconds).
pub fn ago(ts: i64) -> String {
    if ts <= 0 {
        return gettext("unknown");
    }
    let now = now();
    let d = (now - ts).max(0);
    if d < 60 {
        gettext("just now")
    } else if d < 3600 {
        plural(d / 60, "{} minute ago", "{} minutes ago")
    } else if d < 86400 {
        plural(d / 3600, "{} hour ago", "{} hours ago")
    } else if d < 86400 * 30 {
        plural(d / 86400, "{} day ago", "{} days ago")
    } else if d < 86400 * 365 {
        plural(d / (86400 * 30), "{} month ago", "{} months ago")
    } else {
        plural(d / (86400 * 365), "{} year ago", "{} years ago")
    }
}

/// The current unix time, in seconds.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Parse an RFC 3339 date as returned by the engine into a unix timestamp
/// (0 if it cannot be parsed, or for the engine's "zero" date).
pub fn parse_date(s: &str) -> i64 {
    gtk::glib::DateTime::from_iso8601(s, None)
        .map(|d| d.to_unix().max(0))
        .unwrap_or(0)
}

/// Format a unix timestamp in local time with a strftime-like pattern.
pub fn local_time(ts: i64, pattern: &str) -> String {
    gtk::glib::DateTime::from_unix_local(ts)
        .ok()
        .and_then(|d| d.format(pattern).ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| String::from("—"))
}

pub fn datetime(ts: i64) -> String {
    local_time(ts, "%Y-%m-%d %H:%M:%S")
}

pub fn duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60)
    }
}

pub fn percent(v: f64) -> String {
    format!("{v:.2}%")
}

/// Escape text for Pango markup.
pub fn esc(s: &str) -> String {
    gtk::glib::markup_escape_text(s).to_string()
}

pub mod ansi {
    /// Style of a run of text, as set by SGR escape sequences.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct Style {
        /// 0..=15 for the 16 standard colours.
        pub fg: Option<u8>,
        pub bold: bool,
        pub dim: bool,
        pub italic: bool,
        pub underline: bool,
    }

    /// Split `input` into styled runs, starting from `state` (which is updated so
    /// styles carry over between chunks). Non-SGR escape sequences are dropped.
    pub fn parse(input: &str, state: &mut Style) -> Vec<(String, Style)> {
        let mut out: Vec<(String, Style)> = Vec::new();
        let mut cur = String::new();
        let mut chars = input.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\u{1b}' {
                match chars.peek() {
                    Some('[') => {
                        chars.next();
                        let mut params = String::new();
                        let mut final_char = None;
                        for c in chars.by_ref() {
                            if ('\u{40}'..='\u{7e}').contains(&c) {
                                final_char = Some(c);
                                break;
                            }
                            params.push(c);
                        }
                        if final_char == Some('m') {
                            if !cur.is_empty() {
                                out.push((std::mem::take(&mut cur), *state));
                            }
                            apply_sgr(&params, state);
                        }
                    }
                    Some(']') => {
                        // OSC: skip until BEL or ESC \
                        chars.next();
                        while let Some(c) = chars.next() {
                            if c == '\u{7}' {
                                break;
                            }
                            if c == '\u{1b}' {
                                chars.next();
                                break;
                            }
                        }
                    }
                    Some(_) => {
                        chars.next();
                    }
                    None => {}
                }
            } else if c == '\r' {
                // Carriage returns without newline (progress bars): drop.
                if chars.peek() != Some(&'\n') {
                    continue;
                }
            } else if c == '\u{8}' {
                cur.pop();
            } else if c.is_control() && c != '\n' && c != '\t' {
                continue;
            } else {
                cur.push(c);
            }
        }
        if !cur.is_empty() {
            out.push((cur, *state));
        }
        out
    }

    fn apply_sgr(params: &str, st: &mut Style) {
        let codes: Vec<u32> = if params.is_empty() {
            vec![0]
        } else {
            params.split(';').map(|p| p.parse().unwrap_or(0)).collect()
        };
        let mut i = 0;
        while i < codes.len() {
            match codes[i] {
                0 => *st = Style::default(),
                1 => st.bold = true,
                2 => st.dim = true,
                3 => st.italic = true,
                4 => st.underline = true,
                22 => {
                    st.bold = false;
                    st.dim = false
                }
                23 => st.italic = false,
                24 => st.underline = false,
                30..=37 => st.fg = Some((codes[i] - 30) as u8),
                39 => st.fg = None,
                90..=97 => st.fg = Some((codes[i] - 90 + 8) as u8),
                38 => {
                    // 38;5;n or 38;2;r;g;b — approximate to the 16 colours.
                    if codes.get(i + 1) == Some(&5) {
                        if let Some(n) = codes.get(i + 2) {
                            st.fg = Some(if *n < 16 { *n as u8 } else { 6 });
                        }
                        i += 2;
                    } else if codes.get(i + 1) == Some(&2) {
                        st.fg = Some(6);
                        i += 4;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    /// Remove every escape sequence.
    pub fn strip(input: &str) -> String {
        let mut st = Style::default();
        parse(input, &mut st).into_iter().map(|(s, _)| s).collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn parses_colours_and_resets() {
            let mut st = Style::default();
            let runs = parse("a\u{1b}[31mred\u{1b}[0mb", &mut st);
            assert_eq!(runs.len(), 3);
            assert_eq!(runs[1].0, "red");
            assert_eq!(runs[1].1.fg, Some(1));
            assert_eq!(runs[2].1, Style::default());
        }

        #[test]
        fn strips_cursor_sequences() {
            assert_eq!(
                strip("\u{1b}[2K\u{1b}[1Ghello\r\n"),
                "hello\r\n".replace('\r', "")
            );
        }

        #[test]
        fn style_carries_over_chunks() {
            let mut st = Style::default();
            parse("\u{1b}[1;32m", &mut st);
            let runs = parse("ok", &mut st);
            assert_eq!(runs[0].1.fg, Some(2));
            assert!(runs[0].1.bold);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(999), "999 B");
        assert_eq!(bytes(1500), "1.5 kB");
        assert_eq!(bytes(123_456_789), "123 MB");
        assert_eq!(bytes_bin(1024 * 1024 * 3 / 2), "1.5 MiB");
    }

    #[test]
    fn ids() {
        assert_eq!(short_id("sha256:0123456789abcdef0123"), "0123456789ab");
    }
}

#[cfg(test)]
mod date_tests {
    use super::*;

    #[test]
    fn parses_engine_dates() {
        assert_eq!(parse_date("2024-01-02T03:04:05Z"), 1704164645);
        // Docker and Podman send nanoseconds and offsets.
        assert_eq!(parse_date("2024-01-02T03:04:05.123456789Z"), 1704164645);
        assert_eq!(parse_date("2024-01-02T05:04:05.5+02:00"), 1704164645);
        assert_eq!(parse_date("0001-01-01T00:00:00Z"), 0);
        assert_eq!(parse_date("garbage"), 0);
    }
}
