//! 把插件提供的展示文本净化为可安全放进标题/菜单/日志的一行（纯逻辑，可无头测）。
//!
//! 去掉终端转义与不可见方向控制，折叠空白；按 UTF-8 字节预算截断且不切码点。

fn is_invisible_directional(c: char) -> bool {
    matches!(c as u32,
        0x00AD | 0x061C | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E |
        0x2060..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB | 0xE0001 | 0xE0020..=0xE007F)
}

/// 单行展示净化：只保留可打印内容，空白（含换行）折叠成一个空格并去掉首尾。
pub fn single_line_display(input: &str, max_bytes: usize) -> String {
    let mut cleaned = String::new();
    let mut chars = input.chars().peekable();
    let mut need_space = false;
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                // ESC [ ... final / ESC ] ... BEL or ST / 两字节 ESC 序列：整段丢掉，别留下 `[31m`。
                match chars.peek().copied() {
                    Some('[') => {
                        let _ = chars.next();
                        for x in chars.by_ref() {
                            if ('\u{40}'..='\u{7e}').contains(&x) {
                                break;
                            }
                        }
                    }
                    Some(']') => {
                        let _ = chars.next();
                        let mut prev_esc = false;
                        for x in chars.by_ref() {
                            if x == '\u{07}' || (prev_esc && x == '\\') {
                                break;
                            }
                            prev_esc = x == '\u{1b}';
                        }
                    }
                    Some(x) if ('\u{40}'..='\u{5f}').contains(&x) => {
                        let _ = chars.next();
                    }
                    _ => {}
                }
            }
            c if c.is_whitespace() => need_space = true,
            c if c.is_control() || is_invisible_directional(c) => {}
            c => {
                if need_space && !cleaned.is_empty() {
                    cleaned.push(' ');
                }
                need_space = false;
                cleaned.push(c);
            }
        }
    }
    let trimmed = cleaned.trim_end();
    if trimmed.len() <= max_bytes {
        return trimmed.to_string();
    }
    let mut used = 0usize;
    let mut out = String::new();
    for c in trimmed.chars() {
        if used + c.len_utf8() > max_bytes {
            break;
        }
        out.push(c);
        used += c.len_utf8();
    }
    out.trim_end().to_string()
}

/// 单行展示的紧凑版本：菜单名通常只留一小段；调用方若需要更短可直接传自己的预算。
pub const DISPLAY_NAME_MAX_BYTES: usize = 96;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_terminal_escapes_and_folds_whitespace() {
        let raw = "\u{1b}[31m红\u{1b}[0m\n\t插件\u{1b}]8;;https://example.invalid\u{07}正常";
        assert_eq!(single_line_display(raw, 96), "红 插件正常");
    }

    #[test]
    fn strips_bidi_and_zero_width_without_hurting_cjk() {
        let raw = "安全\u{202e}插件\u{200b}名\u{feff}称";
        assert_eq!(single_line_display(raw, 96), "安全插件名称");
    }

    #[test]
    fn strips_extended_invisible_and_directional_controls() {
        let raw = "安\u{00ad}全\u{061c}插\u{180e}件\u{200c}\u{200d}\u{2065}名\u{fff9}称\u{e0001}\u{e0020}";
        assert_eq!(single_line_display(raw, 96), "安全插件名称");
    }

    #[test]
    fn truncates_on_utf8_boundary() {
        let raw = "中文名abc";
        let got = single_line_display(raw, 6);
        assert_eq!(got, "中文");
        assert!(got.len() <= 6);
        let z = single_line_display(raw, 0);
        assert!(z.is_empty());
    }
}
