//! Light markers in the script of a scene: a line `//## Name (info)##` starts a new part of the scene with light of
//! its own. The same rule as the script view of the web UI (`lib/script.ts`).

/// A marker; `info` is the text in brackets, empty if there is none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    pub name: String,
    pub info: String,
}

/// The text between `//` + `##` and the closing `##` of a marker line, if the line is one.
fn marker_text(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("//")?.trim_start().strip_prefix("##")?;
    let inner = rest.trim_end().strip_suffix("##")?;
    Some(inner.trim())
}

/// The markers of the script in their order (names may repeat).
pub fn parse_markers(script: &str) -> Vec<Marker> {
    let mut result = Vec::new();
    for line in script.split('\n') {
        let Some(text) = marker_text(line) else { continue };
        if text.is_empty() {
            continue;
        }
        // "Name (info)": the name is everything before the first "(", the info up to the last ")"
        let with_info = text.strip_suffix(')').and_then(|t| t.split_once('(')).and_then(|(name, info)| {
            let name = name.trim();
            (!name.is_empty()).then(|| Marker { name: name.to_string(), info: info.trim().to_string() })
        });
        result.push(with_info.unwrap_or_else(|| Marker { name: text.to_string(), info: String::new() }));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_markers_with_and_without_info() {
        let script = "Hello.\n//## Storm (thunder from the left)##\nText\n  // ## Calm ##  \n//####\n// no marker";
        let markers = parse_markers(script);
        assert_eq!(
            markers,
            vec![
                Marker { name: "Storm".into(), info: "thunder from the left".into() },
                Marker { name: "Calm".into(), info: String::new() },
            ]
        );
    }

    #[test]
    fn brackets_alone_are_the_name() {
        assert_eq!(parse_markers("//## (only info)##")[0].name, "(only info)");
    }
}
