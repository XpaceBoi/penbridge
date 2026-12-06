//! Parses `cosmic-randr list` output to determine Wayland output geometry for tablet mapping.

use std::process::Command;

use crate::input::tablet::OutputGeometry;

#[derive(Debug, Clone, PartialEq)]
pub struct DisplayOutput {
    pub name: String,
    pub enabled: bool,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

pub fn query_outputs() -> Vec<DisplayOutput> {
    let Ok(out) = Command::new("cosmic-randr").arg("list").output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_cosmic_randr_list(&text)
}

/// Computes `OutputGeometry` for `preferred_name` (or the first enabled output).
pub fn resolve_geometry(outputs: &[DisplayOutput], preferred_name: Option<&str>) -> OutputGeometry {
    let enabled: Vec<&DisplayOutput> = outputs.iter().filter(|o| o.enabled && o.width > 0.0 && o.height > 0.0).collect();
    if enabled.is_empty() {
        return OutputGeometry::default();
    }

    let min_x = enabled.iter().map(|o| o.x).fold(f32::INFINITY, f32::min);
    let min_y = enabled.iter().map(|o| o.y).fold(f32::INFINITY, f32::min);
    let max_x = enabled
        .iter()
        .map(|o| o.x + o.width)
        .fold(f32::NEG_INFINITY, f32::max);
    let max_y = enabled
        .iter()
        .map(|o| o.y + o.height)
        .fold(f32::NEG_INFINITY, f32::max);

    let target = preferred_name
        .and_then(|name| enabled.iter().copied().find(|o| o.name == name))
        .unwrap_or(enabled[0]);

    OutputGeometry {
        total_width: (max_x - min_x).max(1.0),
        total_height: (max_y - min_y).max(1.0),
        output_x: target.x - min_x,
        output_y: target.y - min_y,
        output_width: target.width,
        output_height: target.height,
    }
}

/// Parses `cosmic-randr list` text output.
pub fn parse_cosmic_randr_list(text: &str) -> Vec<DisplayOutput> {
    let mut outputs = Vec::new();
    let mut current: Option<DisplayOutput> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim_end();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        // Top-level head header (no leading indentation): e.g. "eDP-1 (enabled)" or "Virtual-1 (enabled)"
        if !line.starts_with(' ') && !line.starts_with('\t') {
            if let Some(prev) = current.take() {
                outputs.push(prev);
            }
            let name = trimmed.split_whitespace().next().unwrap_or("").to_string();
            let enabled = trimmed.contains("(enabled)") || !trimmed.contains("(disabled)");
            if !name.is_empty() {
                current = Some(DisplayOutput {
                    name,
                    enabled,
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: 0.0,
                });
            }
            continue;
        }

        let Some(ref mut out) = current else {
            continue;
        };

        if let Some(rest) = trimmed.strip_prefix("Enabled:") {
            out.enabled = rest.trim().eq_ignore_ascii_case("yes")
                || rest.trim().eq_ignore_ascii_case("true");
        } else if let Some(rest) = trimmed.strip_prefix("Position:") {
            // Format: "1920,0" or "1920, 0"
            let parts: Vec<&str> = rest.split(',').collect();
            if parts.len() == 2 {
                if let (Ok(x), Ok(y)) = (parts[0].trim().parse::<f32>(), parts[1].trim().parse::<f32>()) {
                    out.x = x;
                    out.y = y;
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix("Mode:") {
            // Format: "1920x1080 @ 60.00 Hz (current)" or "2048x1536@60Hz"
            if let Some((w, h)) = parse_res_token(rest) {
                out.width = w;
                out.height = h;
            }
        } else if trimmed.contains("(current)") {
            if let Some((w, h)) = parse_res_token(trimmed) {
                out.width = w;
                out.height = h;
            }
        }
    }

    if let Some(last) = current {
        outputs.push(last);
    }
    outputs
}

fn parse_res_token(s: &str) -> Option<(f32, f32)> {
    let token = s.split_whitespace().next()?;
    let dims = token.split('@').next()?;
    let (w_str, h_str) = dims.split_once('x')?;
    let w = w_str.trim().parse::<f32>().ok()?;
    let h = h_str.trim().parse::<f32>().ok()?;
    Some((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cosmic_randr_dual_monitor_and_resolves_virtual() {
        let sample = r#"
eDP-1 (enabled)
  Position: 0,0
  Mode: 1920x1080 @ 144.00 Hz (current)
Virtual-1 (enabled)
  Position: 1920,0
  Mode: 2048x1536 @ 60.00 Hz (current)
"#;
        let outputs = parse_cosmic_randr_list(sample);
        assert_eq!(outputs.len(), 2);
        let geo = resolve_geometry(&outputs, Some("Virtual-1"));
        assert_eq!(geo.total_width, 3968.0);
        assert_eq!(geo.total_height, 1536.0);
        assert_eq!(geo.output_x, 1920.0);
        assert_eq!(geo.output_width, 2048.0);
        assert_eq!(geo.output_height, 1536.0);
    }
}
