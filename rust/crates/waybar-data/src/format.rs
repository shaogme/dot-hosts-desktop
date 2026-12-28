use crate::model::ModuleState;

pub(super) struct Formatter;

impl Formatter {
    pub(super) fn state(
        text: String,
        tooltip: String,
        class: &str,
        percentage: Option<f64>,
    ) -> ModuleState {
        ModuleState::new(
            text,
            Some(tooltip),
            Some(class.to_owned()),
            None,
            percentage,
        )
    }

    pub(super) fn plain_state(text: &str, tooltip: &str, class: &str) -> ModuleState {
        Self::state(
            Self::escape_pango(text),
            Self::escape_pango(tooltip),
            class,
            None,
        )
    }

    pub(super) fn unavailable(message: &str) -> ModuleState {
        Self::state(
            "--".to_owned(),
            format!("Data source unavailable: {}", Self::escape_pango(message)),
            "unavailable",
            None,
        )
    }

    pub(super) fn escape_pango(value: &str) -> String {
        let mut escaped = String::with_capacity(value.len());
        for character in value.chars() {
            match character {
                '&' => escaped.push_str("&amp;"),
                '<' => escaped.push_str("&lt;"),
                '>' => escaped.push_str("&gt;"),
                '\'' => escaped.push_str("&apos;"),
                '"' => escaped.push_str("&quot;"),
                _ => escaped.push(character),
            }
        }
        escaped
    }

    pub(super) fn usage_icon(percentage: f64) -> &'static str {
        match percentage as u8 {
            0..=12 => "󰪞 ",
            13..=25 => "󰪟 ",
            26..=37 => "󰪠 ",
            38..=50 => "󰪡 ",
            51..=62 => "󰪢 ",
            63..=75 => "󰪣 ",
            76..=87 => "󰪤 ",
            _ => "󰪥 ",
        }
    }

    pub(super) fn format_bytes(bytes: f64) -> String {
        let units = ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"];
        let mut amount = bytes;
        let mut unit = 0;
        while amount >= 1024.0 && unit < units.len() - 1 {
            amount /= 1024.0;
            unit += 1;
        }
        format!("{amount:>5.1} {}", units[unit])
    }

    pub(super) fn format_duration(seconds: u64) -> String {
        let hours = seconds / 3600;
        let minutes = seconds % 3600 / 60;
        if hours > 0 {
            format!("{hours}h {minutes}m")
        } else {
            format!("{minutes}m")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Formatter;

    #[test]
    fn pango_text_escapes_markup_delimiters() {
        assert_eq!(
            Formatter::escape_pango("<ssid & 'name'>"),
            "&lt;ssid &amp; &apos;name&apos;&gt;"
        );
    }
}
