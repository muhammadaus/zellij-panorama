use std::collections::BTreeMap;
use std::collections::HashMap;
use unicode_width::UnicodeWidthStr;
use zellij_tile::prelude::*;

const MAX_LINES: usize = 2000;

#[derive(Default)]
struct State {
    master_pane_id: Option<PaneId>,
    /// Full history: lines_above_viewport + viewport
    lines: Vec<String>,
    own_plugin_id: Option<u32>,
}

register_plugin!(State);

impl ZellijPlugin for State {
    fn load(&mut self, _configuration: BTreeMap<String, String>) {
        request_permission(&[
            PermissionType::ReadApplicationState,
            PermissionType::ChangeApplicationState,
            PermissionType::WriteToStdin,
            PermissionType::ReadPaneContents,
        ]);
        subscribe(&[
            EventType::PaneRenderReport,
            EventType::PermissionRequestResult,
            EventType::Key,
            EventType::PaneUpdate,
        ]);
    }

    fn update(&mut self, event: Event) -> bool {
        match event {
            Event::PermissionRequestResult(PermissionStatus::Granted) => {
                let plugin_ids = get_plugin_ids();
                self.own_plugin_id = Some(plugin_ids.plugin_id);
                rename_plugin_pane(plugin_ids.plugin_id, "panorama");
                false
            },
            Event::PaneUpdate(manifest) => {
                if self.master_pane_id.is_none() {
                    for (_tab, panes) in &manifest.panes {
                        for pane in panes {
                            if !pane.is_plugin && !pane.is_suppressed {
                                self.master_pane_id = Some(PaneId::Terminal(pane.id));
                                return true;
                            }
                        }
                    }
                }
                false
            },
            Event::PaneRenderReport(report) => self.handle_render_report(report),
            Event::Key(key) => {
                self.forward_key(key);
                false
            },
            _ => false,
        }
    }

    fn render(&mut self, rows: usize, cols: usize) {
        if self.master_pane_id.is_none() {
            println!("Waiting for terminal pane...");
            return;
        }

        let line_count = self.lines.len();
        if line_count == 0 {
            for _ in 0..rows {
                println!();
            }
            return;
        }

        // Bottom-align: show the most recent lines that fit
        let start = line_count.saturating_sub(rows);
        let visible = &self.lines[start..];

        let padding = rows.saturating_sub(visible.len());
        for _ in 0..padding {
            println!();
        }

        for (i, line) in visible.iter().enumerate() {
            let truncated = truncate_to_width(line, cols);
            if i < visible.len() - 1 {
                println!("{}", truncated);
            } else {
                print!("{}", truncated);
            }
        }
    }
}

impl State {
    fn handle_render_report(&mut self, report: HashMap<PaneId, PaneContents>) -> bool {
        // Discover terminal from render report if not yet found
        if self.master_pane_id.is_none() {
            for pane_id in report.keys() {
                if let PaneId::Terminal(id) = pane_id {
                    self.master_pane_id = Some(PaneId::Terminal(*id));
                    break;
                }
            }
        }

        let master_id = match self.master_pane_id {
            Some(id) => id,
            None => return false,
        };

        if !report.contains_key(&master_id) {
            return false;
        }

        match get_pane_scrollback(master_id, true) {
            Ok(contents) => {
                // Combine scrollback + viewport for the full picture
                let mut new_lines = contents.lines_above_viewport;
                new_lines.extend(contents.viewport);

                // Trim to max
                let len = new_lines.len();
                if len > MAX_LINES {
                    new_lines = new_lines[len - MAX_LINES..].to_vec();
                }

                let changed = new_lines != self.lines;
                self.lines = new_lines;
                changed
            },
            Err(_) => false,
        }
    }

    fn forward_key(&self, key: KeyWithModifier) {
        let master_id = match self.master_pane_id {
            Some(id) => id,
            None => return,
        };

        let has_ctrl = key.key_modifiers.contains(&KeyModifier::Ctrl);
        let has_alt = key.key_modifiers.contains(&KeyModifier::Alt);

        match key.bare_key {
            BareKey::Char(c) => {
                if has_ctrl {
                    let ctrl_byte = (c.to_ascii_lowercase() as u8).wrapping_sub(b'a').wrapping_add(1);
                    if ctrl_byte >= 1 && ctrl_byte <= 26 {
                        write_to_pane_id(vec![ctrl_byte], master_id);
                    }
                } else if has_alt {
                    let mut bytes = vec![0x1b];
                    let mut buf = [0u8; 4];
                    bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                    write_to_pane_id(bytes, master_id);
                } else {
                    let mut buf = [0u8; 4];
                    let s = c.encode_utf8(&mut buf);
                    write_chars_to_pane_id(s, master_id);
                }
            },
            BareKey::Enter => write_to_pane_id(vec![b'\r'], master_id),
            BareKey::Tab => write_to_pane_id(vec![b'\t'], master_id),
            BareKey::Backspace => write_to_pane_id(vec![0x7f], master_id),
            BareKey::Esc => write_to_pane_id(vec![0x1b], master_id),
            BareKey::Up => write_to_pane_id(b"\x1b[A".to_vec(), master_id),
            BareKey::Down => write_to_pane_id(b"\x1b[B".to_vec(), master_id),
            BareKey::Right => write_to_pane_id(b"\x1b[C".to_vec(), master_id),
            BareKey::Left => write_to_pane_id(b"\x1b[D".to_vec(), master_id),
            BareKey::Home => write_to_pane_id(b"\x1b[H".to_vec(), master_id),
            BareKey::End => write_to_pane_id(b"\x1b[F".to_vec(), master_id),
            BareKey::PageUp => write_to_pane_id(b"\x1b[5~".to_vec(), master_id),
            BareKey::PageDown => write_to_pane_id(b"\x1b[6~".to_vec(), master_id),
            BareKey::Insert => write_to_pane_id(b"\x1b[2~".to_vec(), master_id),
            BareKey::Delete => write_to_pane_id(b"\x1b[3~".to_vec(), master_id),
            BareKey::F(n) => {
                let seq = match n {
                    1 => "\x1bOP",
                    2 => "\x1bOQ",
                    3 => "\x1bOR",
                    4 => "\x1bOS",
                    5 => "\x1b[15~",
                    6 => "\x1b[17~",
                    7 => "\x1b[18~",
                    8 => "\x1b[19~",
                    9 => "\x1b[20~",
                    10 => "\x1b[21~",
                    11 => "\x1b[23~",
                    12 => "\x1b[24~",
                    _ => return,
                };
                write_to_pane_id(seq.as_bytes().to_vec(), master_id);
            },
            _ => {},
        }
    }
}

/// Truncate a string to fit within `max_width` display columns.
fn truncate_to_width(s: &str, max_width: usize) -> &str {
    if UnicodeWidthStr::width(s) <= max_width {
        return s;
    }
    let mut end = 0;
    let mut width = 0;
    for (i, c) in s.char_indices() {
        let w = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if width + w > max_width {
            break;
        }
        width += w;
        end = i + c.len_utf8();
    }
    &s[..end]
}
